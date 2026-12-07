//! The person's todo list: what agents of any session need them to do, one
//! list for the whole machine. Agents add and edit todos (the `user-todos`
//! skill); the Herdr sidebar shows them in order and lets the person close
//! them, which tells the agent that asked.

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime};

use anyhow::{Result, bail};
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone};
use serde::{Deserialize, Serialize};

use crate::cli::{current_session_name, parse_args};
use crate::config;
use crate::notify;
use crate::session;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Open,
    Done,
    WontDo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Todo {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
    /// 0 (drop everything) to 3 (whenever).
    pub priority: u8,
    /// Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    /// An agent's override of the computed order: ranked todos come first,
    /// lowest rank first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank: Option<i64>,
    /// The `cm__…` name of the session that asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<String>,
    pub created_at: i64,
    pub status: Status,
    /// The person's notes, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_at: Option<i64>,
}

/// An open todo as the list shows it: in place, with what still blocks it.
#[derive(Debug, Serialize)]
pub struct Listed<'a> {
    #[serde(flatten)]
    pub todo: &'a Todo,
    pub blocked_by: Vec<String>,
    /// `<project>/<task>/<session>` of the session that asked.
    pub created_by_ref: Option<String>,
}

pub fn path() -> PathBuf {
    config::base_dir().join("user-todos.json")
}

fn load(path: &Path) -> Vec<Todo> {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save(path: &Path, todos: &[Todo]) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_string_pretty(todos)?)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Held while a command reads, changes and writes the list: many agents
/// write to it at once.
struct Lock(PathBuf);

impl Lock {
    fn take(list: &Path) -> Result<Lock> {
        let path = list.with_extension("lock");
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        for _ in 0..100 {
            if OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .is_ok()
            {
                return Ok(Lock(path));
            }
            let stale = fs::metadata(&path)
                .and_then(|m| m.modified())
                .is_ok_and(|at| {
                    SystemTime::now().duration_since(at).unwrap_or_default()
                        > Duration::from_secs(10)
                });
            if stale {
                let _ = fs::remove_file(&path);
            } else {
                thread::sleep(Duration::from_millis(50));
            }
        }
        bail!("the todo list stays locked ({} exists)", path.display())
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn parse_priority(text: &str) -> Result<u8> {
    let digits = text.trim().trim_start_matches(['p', 'P']);
    match digits.parse::<u8>() {
        Ok(p) if p <= 3 => Ok(p),
        _ => bail!("priority is p0 (most important) to p3, not '{text}'"),
    }
}

/// `2026-12-08` (the end of that day), `2026-12-08 14:00`, RFC 3339, or from
/// now: `+30m`, `+2h`, `+1d`.
pub fn parse_due(text: &str, now: DateTime<Local>) -> Result<i64> {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix('+') {
        let (amount, unit) = rest.split_at(rest.len().saturating_sub(1));
        let amount: i64 = amount.parse().map_err(|_| bad_due(text))?;
        let seconds = match unit {
            "m" => 60,
            "h" => 3600,
            "d" => 86400,
            _ => return Err(bad_due(text)),
        };
        return Ok(now.timestamp() + amount * seconds);
    }
    if let Ok(at) = DateTime::parse_from_rfc3339(text) {
        return Ok(at.timestamp());
    }
    let local = |naive: NaiveDateTime| {
        Local
            .from_local_datetime(&naive)
            .earliest()
            .map(|at| at.timestamp())
            .ok_or_else(|| bad_due(text))
    };
    for format in ["%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(text, format) {
            return local(naive);
        }
    }
    if let Ok(day) = NaiveDate::parse_from_str(text, "%Y-%m-%d") {
        return local(day.and_hms_opt(23, 59, 0).expect("a valid time"));
    }
    Err(bad_due(text))
}

fn bad_due(text: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "can't read the due time '{text}': give 2026-12-08, '2026-12-08 14:00', RFC 3339 or +30m/+2h/+1d"
    )
}

/// The open todos in the order to do them: ranked ones first, then overdue,
/// due within a day, by priority, oldest first; never before a todo they
/// depend on, and those still waiting on another at the end.
pub fn ordered<'a>(todos: &'a [Todo], now: i64, refs: &HashMap<String, String>) -> Vec<Listed<'a>> {
    let open: Vec<&Todo> = todos.iter().filter(|t| t.status == Status::Open).collect();
    let open_ids: HashSet<&str> = open.iter().map(|t| t.id.as_str()).collect();
    let open_deps = |t: &Todo| -> Vec<String> {
        t.depends_on
            .iter()
            .filter(|d| open_ids.contains(d.as_str()) && **d != t.id)
            .cloned()
            .collect()
    };
    let urgency = |t: &Todo| match t.due {
        Some(due) if due <= now => 0,
        Some(due) if due - now <= 86400 => 1,
        _ => 2,
    };
    let mut pending: Vec<&Todo> = open.clone();
    pending.sort_by_key(|t| {
        (
            t.rank.is_none(),
            t.rank,
            urgency(t),
            t.priority,
            t.due.unwrap_or(i64::MAX),
            t.created_at,
        )
    });
    let (mut ready, mut blocked): (Vec<&Todo>, Vec<&Todo>) =
        pending.into_iter().partition(|t| open_deps(t).is_empty());
    let mut placed: HashSet<&str> = ready.iter().map(|t| t.id.as_str()).collect();
    // Blocked ones after what they wait on, in their order otherwise; a cycle
    // goes last as it is.
    while !blocked.is_empty() {
        let next = blocked
            .iter()
            .position(|t| open_deps(t).iter().all(|d| placed.contains(d.as_str())))
            .unwrap_or(0);
        let todo = blocked.remove(next);
        placed.insert(&todo.id);
        ready.push(todo);
    }
    ready
        .into_iter()
        .map(|todo| Listed {
            todo,
            blocked_by: open_deps(todo),
            created_by_ref: todo
                .created_by
                .as_ref()
                .map(|cm| refs.get(cm).cloned().unwrap_or_else(|| cm.clone())),
        })
        .collect()
}

fn session_refs() -> HashMap<String, String> {
    config::load_sessions()
        .into_iter()
        .map(|(cm, r)| {
            let reference = format!("{}/{}/{}", r.project_name, r.task_name, r.session_name);
            (cm, reference)
        })
        .collect()
}

fn describe(listed: &[Listed], now: i64) -> String {
    if listed.is_empty() {
        return "The person's todo list is empty.".to_string();
    }
    let lines: Vec<String> = listed
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let t = l.todo;
            let mut facts = vec![format!("p{}", t.priority)];
            if let Some(due) = t.due {
                let at = Local
                    .timestamp_opt(due, 0)
                    .single()
                    .map(|at| at.format("%Y-%m-%d %H:%M").to_string());
                let overdue = if due <= now { ", overdue" } else { "" };
                facts.push(format!("due {}{overdue}", at.unwrap_or_default()));
            }
            if let Some(rank) = t.rank {
                facts.push(format!("rank {rank}"));
            }
            if !l.blocked_by.is_empty() {
                facts.push(format!("waiting on {}", l.blocked_by.join(", ")));
            }
            if let Some(by) = &l.created_by_ref {
                facts.push(format!("from {by}"));
            }
            let mut line = format!(
                "{}. [id {}] {} ({})",
                i + 1,
                t.id,
                t.title,
                facts.join(", ")
            );
            if let Some(details) = &t.details {
                line.push_str(&format!("\n   {}", details.replace('\n', "\n   ")));
            }
            for note in &t.notes {
                line.push_str(&format!("\n   the person noted: {note}"));
            }
            line
        })
        .collect();
    format!(
        "The person's todos, in the order to do them:\n{}",
        lines.join("\n")
    )
}

fn new_id(todos: &[Todo]) -> String {
    loop {
        let id = uuid::Uuid::new_v4().simple().to_string()[..6].to_string();
        if !todos.iter().any(|t| t.id == id) {
            return id;
        }
    }
}

fn find<'a>(todos: &'a mut [Todo], id: &str) -> Result<&'a mut Todo> {
    todos
        .iter_mut()
        .find(|t| t.id == id)
        .ok_or_else(|| anyhow::anyhow!("no todo has the id {id} (see `showrunner user-todo list`)"))
}

/// Gone for good, from the todos that depended on it too; nobody is told.
fn delete(todos: &mut Vec<Todo>, id: &str) {
    todos.retain(|t| t.id != id);
    for todo in todos.iter_mut() {
        todo.depends_on.retain(|d| d != id);
    }
}

fn parse_deps(text: &str, todos: &[Todo], own: Option<&str>) -> Result<Vec<String>> {
    let deps: Vec<String> = text
        .split([',', ' '])
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(str::to_string)
        .collect();
    for dep in &deps {
        if Some(dep.as_str()) == own {
            bail!("a todo can't depend on itself");
        }
        if !todos.iter().any(|t| &t.id == dep) {
            bail!("no todo has the id {dep} (see `showrunner user-todo list`)");
        }
    }
    Ok(deps)
}

/// Tell the session that asked what the person did, unless it did it itself
/// or no longer runs.
fn tell_creator(todo: &Todo, what: &str) {
    let Some(creator) = &todo.created_by else {
        return;
    };
    if current_session_name().as_ref() == Some(creator) {
        return;
    }
    let message = format!(
        "[user-todo {}] The person {what} your todo \"{}\".{} (`showrunner user-todo show {}`)",
        todo.id,
        todo.title,
        todo.notes
            .last()
            .filter(|_| what != "reopened")
            .map(|n| format!(" Their note: {n}"))
            .unwrap_or_default(),
        todo.id,
    );
    if session::send_text(creator, &message, true).is_err() {
        eprintln!("{creator} isn't running: it wasn't told");
    }
}

const USAGE: &str = "usage: user-todo list [--json] [--all] | show <id> [--json]
  | add <title> [--details <text>] [--priority p0..p3] [--due <when>] [--depends-on <ids>] [--rank <n>]
  | update <id> [--title <t>] [--details <text>] [--priority p0..p3] [--due <when>|--no-due]
               [--depends-on <ids>] [--rank <n>|--no-rank]
  | done|wontdo <id> [--note <text>] | note <id> <text> | reopen <id> | delete <id>";

pub fn cmd_user_todo(args: &[String]) -> Result<()> {
    let Some(sub) = args.first().map(String::as_str) else {
        bail!("{USAGE}");
    };
    if sub == "help" {
        println!("{USAGE}");
        return Ok(());
    }
    let (positional, flags) = parse_args(
        &args[1..],
        &[
            "details",
            "priority",
            "due",
            "depends-on",
            "rank",
            "title",
            "note",
        ],
        &["json", "all", "no-due", "no-rank"],
    )?;
    let list = path();
    let now_local = Local::now();
    let now = now_local.timestamp();

    if sub == "list" {
        let todos = load(&list);
        if flags.contains_key("all") {
            println!("{}", serde_json::to_string(&todos)?);
            return Ok(());
        }
        let listed = ordered(&todos, now, &session_refs());
        if flags.contains_key("json") {
            println!("{}", serde_json::to_string(&listed)?);
        } else {
            println!("{}", describe(&listed, now));
        }
        return Ok(());
    }

    let _lock = Lock::take(&list)?;
    let mut todos = load(&list);
    let one_id = || match positional.as_slice() {
        [id] => Ok(id.clone()),
        _ => Err(anyhow::anyhow!("{USAGE}")),
    };
    let note = flags
        .get("note")
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty());

    match sub {
        "show" => {
            let todo = find(&mut todos, &one_id()?)?;
            println!("{}", serde_json::to_string_pretty(todo)?);
        }
        "add" => {
            let title = positional.join(" ").trim().to_string();
            if title.is_empty() {
                bail!("a todo needs a title");
            }
            let todo = Todo {
                id: new_id(&todos),
                title,
                details: flags.get("details").map(|d| d.trim().to_string()),
                priority: flags
                    .get("priority")
                    .map(|p| parse_priority(p))
                    .transpose()?
                    .unwrap_or(2),
                due: flags
                    .get("due")
                    .map(|d| parse_due(d, now_local))
                    .transpose()?,
                depends_on: flags
                    .get("depends-on")
                    .map(|d| parse_deps(d, &todos, None))
                    .transpose()?
                    .unwrap_or_default(),
                rank: flags.get("rank").map(|r| r.parse()).transpose()?,
                created_by: current_session_name(),
                created_at: now,
                status: Status::Open,
                notes: Vec::new(),
                closed_at: None,
            };
            if todo.priority == 0 || todo.due.is_some_and(|d| d <= now) {
                notify::post("Showrunner", "A todo for you", &todo.title);
            }
            println!("Added [id {}] {}.", todo.id, todo.title);
            todos.push(todo);
        }
        "update" => {
            let id = one_id()?;
            let deps = flags
                .get("depends-on")
                .map(|d| parse_deps(d, &todos, Some(&id)))
                .transpose()?;
            let todo = find(&mut todos, &id)?;
            if let Some(title) = flags
                .get("title")
                .map(|t| t.trim())
                .filter(|t| !t.is_empty())
            {
                todo.title = title.to_string();
            }
            if let Some(details) = flags.get("details") {
                todo.details = Some(details.trim().to_string()).filter(|d| !d.is_empty());
            }
            if let Some(p) = flags.get("priority") {
                todo.priority = parse_priority(p)?;
            }
            if let Some(due) = flags.get("due") {
                todo.due = Some(parse_due(due, now_local)?);
            }
            if flags.contains_key("no-due") {
                todo.due = None;
            }
            if let Some(deps) = deps {
                todo.depends_on = deps;
            }
            if let Some(rank) = flags.get("rank") {
                todo.rank = Some(rank.parse()?);
            }
            if flags.contains_key("no-rank") {
                todo.rank = None;
            }
            println!("Updated [id {}].", todo.id);
        }
        "done" | "wontdo" => {
            let todo = find(&mut todos, &one_id()?)?;
            if todo.status != Status::Open {
                bail!("[id {}] is already closed", todo.id);
            }
            todo.status = if sub == "done" {
                Status::Done
            } else {
                Status::WontDo
            };
            todo.closed_at = Some(now);
            todo.notes.extend(note);
            tell_creator(
                todo,
                if sub == "done" {
                    "marked as done"
                } else {
                    "won't do"
                },
            );
            println!("Closed [id {}].", todo.id);
        }
        "note" => {
            let [id, text @ ..] = positional.as_slice() else {
                bail!("{USAGE}");
            };
            let text = text.join(" ").trim().to_string();
            if text.is_empty() {
                bail!("a note needs some text");
            }
            let todo = find(&mut todos, id)?;
            todo.notes.push(text);
            tell_creator(todo, "added a note to");
        }
        "reopen" => {
            let todo = find(&mut todos, &one_id()?)?;
            todo.status = Status::Open;
            todo.closed_at = None;
            tell_creator(todo, "reopened");
        }
        "delete" => {
            let id = one_id()?;
            find(&mut todos, &id)?;
            delete(&mut todos, &id);
            println!("Deleted [id {id}].");
        }
        _ => bail!("{USAGE}"),
    }
    save(&list, &todos)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn todo(id: &str, priority: u8) -> Todo {
        Todo {
            id: id.into(),
            title: id.into(),
            details: None,
            priority,
            due: None,
            depends_on: vec![],
            rank: None,
            created_by: None,
            created_at: 0,
            status: Status::Open,
            notes: vec![],
            closed_at: None,
        }
    }

    fn ids(todos: &[Todo], now: i64) -> Vec<String> {
        ordered(todos, now, &HashMap::new())
            .iter()
            .map(|l| l.todo.id.clone())
            .collect()
    }

    #[test]
    fn orders_by_rank_then_due_then_priority() {
        let mut later = todo("later", 0);
        later.due = Some(10 * 86400);
        let mut overdue = todo("overdue", 3);
        overdue.due = Some(50);
        let mut ranked = todo("ranked", 3);
        ranked.rank = Some(1);
        let mut done = todo("done", 0);
        done.status = Status::Done;
        let todos = vec![todo("p2", 2), later, overdue, ranked, done, todo("p1", 1)];
        assert_eq!(ids(&todos, 100), ["ranked", "overdue", "later", "p1", "p2"]);
    }

    #[test]
    fn blocked_todos_go_last_after_what_they_wait_on() {
        let mut a = todo("a", 0);
        a.depends_on = vec!["b".into()];
        let mut b = todo("b", 1);
        b.depends_on = vec!["c".into()];
        let mut closed = todo("closed", 3);
        closed.status = Status::Done;
        let mut d = todo("d", 0);
        d.depends_on = vec!["closed".into()];
        let todos = vec![a, b, todo("c", 3), d];
        assert_eq!(ids(&todos, 0), ["d", "c", "b", "a"]);
        let listed = ordered(&todos, 0, &HashMap::new());
        assert_eq!(listed[3].blocked_by, ["b"]);
        assert!(listed[0].blocked_by.is_empty());
    }

    #[test]
    fn deleting_drops_the_todo_and_what_waited_on_it_is_free() {
        let mut a = todo("a", 0);
        a.depends_on = vec!["b".into()];
        let mut todos = vec![a, todo("b", 1)];
        delete(&mut todos, "b");
        assert_eq!(todos.len(), 1);
        assert!(todos[0].depends_on.is_empty());
    }

    #[test]
    fn a_dependency_cycle_still_lists_every_todo() {
        let mut a = todo("a", 0);
        a.depends_on = vec!["b".into()];
        let mut b = todo("b", 0);
        b.depends_on = vec!["a".into()];
        assert_eq!(ids(&[a, b], 0).len(), 2);
    }

    #[test]
    fn reads_priorities_and_due_times() {
        assert_eq!(parse_priority("p0").unwrap(), 0);
        assert_eq!(parse_priority("3").unwrap(), 3);
        assert!(parse_priority("p4").is_err());
        let now = Local.with_ymd_and_hms(2026, 12, 7, 10, 0, 0).unwrap();
        assert_eq!(parse_due("+2h", now).unwrap(), now.timestamp() + 7200);
        assert_eq!(
            parse_due("2026-12-08", now).unwrap(),
            Local
                .with_ymd_and_hms(2026, 12, 8, 23, 59, 0)
                .unwrap()
                .timestamp()
        );
        assert_eq!(
            parse_due("2026-12-08 14:00", now).unwrap(),
            Local
                .with_ymd_and_hms(2026, 12, 8, 14, 0, 0)
                .unwrap()
                .timestamp()
        );
        assert!(parse_due("tomorrow", now).is_err());
    }
}
