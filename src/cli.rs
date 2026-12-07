//! Non-TUI entry points: the commands an agent running inside a
//! session uses to view and manage other tasks and sessions, and to ask another
//! session a question.

use std::collections::HashMap;
use std::io::Write as _;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Result, bail};
use serde_json::{Value, json};

use crate::agent::AgentKind;
use crate::cli_actions;
use crate::config::{self, Config};
use crate::ops;
use crate::remote;
use crate::session::{self, LiveSession, SessionStatus, TurnEnd};

const HELP: &str = "\
showrunner — TUI for managing coding agent sessions

Usage:
  showrunner                                    launch the TUI
  showrunner link                               keep the remote linked back to
                                                    this machine (the TUI does this)

Managing tasks and sessions (usable from inside a session):
  showrunner list [--json] [--project <name>] [--stats]
  showrunner task create <project> <name> [--branch <b>] [--base <b>]
                                           [--group <g>] [--prompt <text>]
                                           [--agent claude|codex|pi]
                                           [--linear <url|id>]
                                           [--pr <url|number>]  (on that PR's branch,
                                            linking the Linear issue it names)
  showrunner task set-base <project> <task> <branch>   ('main' resets)
  showrunner task set-group <project> <task> [<group>]  (omit to ungroup)
  showrunner task set-linear <project> <task> [<url|id>] (omit to unlink;
                                                    ids need linear_workspace)
  showrunner task delete <project> <task> --yes
  showrunner session create <project> <task> [--prompt <text>] [--no-worktree]
                                              [--agent claude|codex|pi]
  showrunner session kill <session> --yes
  showrunner session move <session> --to <host|local> [--note <text>] [--no-handoff]
  showrunner session remote-control <session> [on|off]   (omit to toggle; Claude only)
  showrunner session info [<session>]           JSON: the session's task, PR, diff and
                                                    sibling sessions (default: this one)
  showrunner session ticket [<session> | <url>] JSON: the task's Linear ticket, live
  showrunner session pr [<session>]             JSON: the task's PR with checks and
                                                    unresolved review threads, live
  showrunner session activity [<session>] [--output <shell>]
                                                JSON: what its Claude is doing (tool calls,
                                                    subagents, tasks, shells), from its
                                                    conversation; --output: a shell's output
  showrunner session set-conversation <session> <id>
                                                record the Claude conversation it resumes

What the TUI's menus do:
  showrunner project add <path> [--name <n>] | delete <project> --yes
  showrunner project move <project> up|down | set-run <project> [<command>]
  showrunner project set-group <project> [<group>]  (omit to ungroup)
  showrunner project rename-group <group> <new> | ungroup <group>
  showrunner project move-group <group> up|down
  showrunner project branches <project> | checkout <project> <branch> | fetch <project>
  showrunner task archive|unarchive|update|push|checkout <project> <task>
  showrunner task move <project> <task> up|down
  showrunner task pr <project> <task> [--create]   open its PR (--create: push, draft one)
  showrunner task from-ticket <project> <ticket> [--agent <id>]
  showrunner group rename <project> <group> <new> | ungroup <project> <group>
  showrunner group move <project> <group> up|down [--archived]
  showrunner session adhoc <project> <name> [--agent <id>]
  showrunner session merge <session> [--message <m>] | update <session>
  showrunner session resume <session>           start a recorded session that isn't running
  showrunner session restart <session|coordinator>
                                                end its agent and resume the conversation in a
                                                    new terminal (applies agent config changes)
  showrunner run <project | project/task | session> [--command <cmd>] [--kill]
  showrunner review <project/task | session> [--tool hunk|difit]
                                                review here, then send the comments
  showrunner ideas list|add|start|done|edit|remove|sent [...] [--for <session>] [--json]
                                                the task's idea queue (default: this session's)
  showrunner user-todo list|show|add|update|done|wontdo|note|reopen [...] [--json]
                                                the person's todo list, across all sessions
                                                    (`user-todo help` for its flags)
  showrunner herdr install [--home <dir>] [--bin <path>] [--no-keys]
                                                the Herdr app's Showrunner layout

Routines (commands, or prompts each started in a new adhoc session, on a schedule):
  showrunner routine list [--json]
  showrunner routine add <name> <schedule> (--command <cmd> | --project <p> --prompt <text>
                                            [--agent <id>])
                                                schedule: `every 5m` (m, h or d),
                                                    `daily 09:00`, `weekdays 09:00`,
                                                    `weekends 10:00`, `mon,thu 09:00`
  showrunner routine edit <name> [--name <n>] [--schedule <s>] [--command <cmd>]
                                 [--project <p>] [--prompt <text>] [--agent <id>]
  showrunner routine pause|resume|run <name> | delete <name> --yes
  showrunner routine output <name>              a command routine's output, in its own terminal
  showrunner routine start                      start the scheduler's terminal unless it runs
                                                    (`routine scheduler` is what it runs)

Housekeeping:
  showrunner restore [--no-coordinator]         recreate saved sessions that
                                                    are no longer running (reboot),
                                                    the coordinator and the routine
                                                    scheduler
  showrunner coordinator                        start the coordinator (one agent
                                                    above all projects) unless it runs
  showrunner migrate                            move idle sessions still running
                                                    in tmux (older versions) into hc

Talking to another session:
  showrunner ask <session> <question> [--timeout <secs>]
  showrunner send <session> <text> [--no-submit]
  showrunner output <session> [--lines <n>]
  showrunner attach <session>                   take over its terminal (ctrl+\\ detaches)

<session> is a ref from `list` — `<project>/<task>/<session>`, `<project>/<task>`
for that task's main session, or a raw `cm__…` session name. These four also
take `coordinator`.

With a [remote] configured, prefix a project or session ref with `<name>:` to
run the command on that host (`showrunner ask ec2:myapp/fix-auth <question>`).
`list` shows the remote's sessions too; `list ec2:` shows only those. While the
TUI (or `link`) runs here, sessions on the remote address this machine the same
way, as `<local_name>:` (default: this hostname).
";

/// Handle non-TUI CLI invocations. Returns `Some(result)` when an argument was
/// recognized (the process should exit), or `None` to fall through to the TUI.
pub fn dispatch(args: &[String]) -> Option<Result<()>> {
    if let Some(result) = dispatch_remote(args) {
        return Some(result);
    }
    let rest = args.get(1..).unwrap_or_default();
    match args.first().map(String::as_str) {
        Some("link") => Some(cmd_link(rest)),
        Some("list") => Some(cmd_list(rest)),
        Some("task") => Some(cmd_task(rest)),
        Some("session") => Some(cmd_session(rest)),
        Some("ask") => Some(cmd_ask(rest)),
        Some("send") => Some(cmd_send(rest)),
        Some("output") => Some(cmd_output(rest)),
        Some("attach") => Some(cmd_attach(rest)),
        Some("restore") => Some(cmd_restore(rest)),
        Some("coordinator") => Some(cmd_coordinator(rest)),
        Some("migrate") => Some(cmd_migrate(rest)),
        Some("project") => Some(cli_actions::cmd_project(rest)),
        Some("group") => Some(cli_actions::cmd_group(rest)),
        Some("run") => Some(cli_actions::cmd_run(rest)),
        Some("review") => Some(cli_actions::cmd_review(rest)),
        Some("herdr") => Some(cli_actions::cmd_herdr(rest)),
        Some("ideas") => Some(cli_actions::cmd_ideas(rest)),
        Some("routine") => Some(crate::routines::cmd_routine(rest)),
        Some("user-todo") => Some(crate::user_todos::cmd_user_todo(rest)),
        Some("--help" | "-h" | "help") => {
            print!("{HELP}");
            Some(Ok(()))
        }
        Some("--version" | "-V" | "version") => {
            println!("showrunner {}", env!("CARGO_PKG_VERSION"));
            Some(Ok(()))
        }
        _ => None,
    }
}

/// A command with any arg addressed to the remote (`<name>:...`) runs there as
/// a whole, prefixes stripped, and this process exits with its status.
fn dispatch_remote(args: &[String]) -> Option<Result<()>> {
    // `session move` orchestrates both machines itself.
    if args.len() >= 2 && args[0] == "session" && args[1] == "move" {
        return None;
    }
    let cfg = Config::load().ok()?;
    let (host, mut host_args) = remote::hosts(&cfg).into_iter().find_map(|host| {
        let stripped = remote::strip_prefixes(host.name(), args)?;
        Some((host, stripped))
    })?;
    if host_args.is_empty() {
        return None;
    }
    if host_args[0] == "list" {
        host_args.push(format!("--ref-prefix={}:", host.name()));
    }
    Some(host.run(&host_args).map(|status| {
        if !status.success() {
            std::process::exit(status.code().unwrap_or(1));
        }
    }))
}

fn cmd_migrate(args: &[String]) -> Result<()> {
    if let Some(extra) = args.first() {
        bail!("unexpected argument '{extra}' (usage: migrate)");
    }
    let report = crate::migrate::migrate(&Config::load()?)?;
    for reference in &report.migrated {
        println!("moved to hc: {reference}");
    }
    for (reference, why) in &report.skipped {
        println!("left in tmux: {reference} — {why}");
    }
    for failure in &report.failures {
        eprintln!("could not move {failure}");
    }
    if report.migrated.is_empty() && report.skipped.is_empty() && report.failures.is_empty() {
        println!("no tmux sessions to move");
    }
    Ok(())
}

fn cmd_restore(args: &[String]) -> Result<()> {
    let coordinator = match args {
        [] => true,
        [flag] if flag == "--no-coordinator" => false,
        _ => bail!("usage: restore [--no-coordinator]"),
    };
    let cfg = Config::load()?;
    let report = ops::restore_sessions(&cfg, coordinator);
    for reference in &report.restored {
        println!("restored {reference}");
    }
    for failure in &report.failures {
        eprintln!("could not restore {failure}");
    }
    if report.restored.is_empty() && report.failures.is_empty() {
        println!("nothing to restore");
    }
    Ok(())
}

fn cmd_coordinator(args: &[String]) -> Result<()> {
    if let Some(extra) = args.first() {
        bail!("unexpected argument '{extra}' (usage: coordinator)");
    }
    if session::ensure_coordinator()? {
        println!("started the coordinator");
    } else {
        println!("the coordinator is running");
    }
    Ok(())
}

fn cmd_link(args: &[String]) -> Result<()> {
    if let Some(extra) = args.first() {
        bail!("unexpected argument '{extra}' (usage: link)");
    }
    let remote = Config::load()?
        .remote
        .ok_or_else(|| anyhow::anyhow!("no [remote] configured"))?;
    let _link = remote::Link::start(&remote)?;
    eprintln!(
        "linking to {} ({}); sessions there reach this machine as `{}:` — Ctrl-C to stop",
        remote.name,
        remote.ssh,
        remote.local_name.as_deref().unwrap_or("<hostname>")
    );
    loop {
        sleep(Duration::from_secs(3600));
    }
}

/// Split args into positionals and flags. Value flags accept `--flag value` or
/// `--flag=value`; bool flags are stored as "true" when present.
pub(crate) fn parse_args(
    args: &[String],
    value_flags: &[&str],
    bool_flags: &[&str],
) -> Result<(Vec<String>, HashMap<String, String>)> {
    let mut positional = Vec::new();
    let mut flags = HashMap::new();
    let mut it = args.iter();

    while let Some(arg) = it.next() {
        let Some(name) = arg.strip_prefix("--") else {
            positional.push(arg.clone());
            continue;
        };
        let (name, inline) = match name.split_once('=') {
            Some((n, v)) => (n, Some(v.to_string())),
            None => (name, None),
        };

        if value_flags.contains(&name) {
            let value = match inline {
                Some(v) => v,
                None => it
                    .next()
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("--{name} requires a value"))?,
            };
            flags.insert(name.to_string(), value);
        } else if bool_flags.contains(&name) {
            if inline.is_some() {
                bail!("--{name} takes no value");
            }
            flags.insert(name.to_string(), "true".to_string());
        } else {
            bail!("unknown flag '--{name}'");
        }
    }

    Ok((positional, flags))
}

/// Canonical `<project>/<task>/<session>` ref for a session.
pub(crate) fn session_ref(s: &LiveSession) -> String {
    if s.name == session::COORDINATOR {
        return "coordinator".to_string();
    }
    format!("{}/{}/{}", s.project_name, s.task_name, s.session_name)
}

/// The session this process runs in, when invoked from inside one of its
/// terminals.
pub(crate) fn current_session_name() -> Option<String> {
    session::session_of_terminal(&std::env::var("HC_TERMINAL_ID").ok()?)
}

/// Like [`resolve_session`], the Coordinator included (`coordinator`): sessions
/// and scripts may tell it things, ask it and read its screen.
fn resolve_session_or_coordinator(
    reference: &str,
    sessions: &[LiveSession],
) -> Result<LiveSession> {
    if reference == session::COORDINATOR || reference.eq_ignore_ascii_case("coordinator") {
        return session::coordinator_session().ok_or_else(|| {
            anyhow::anyhow!("the Coordinator isn't running (`showrunner coordinator` starts it)")
        });
    }
    resolve_session(reference, sessions)
}

/// Resolve a session ref to a live session. Accepts a raw `cm__…` name,
/// `<project>/<task>/<session>`, or `<project>/<task>` (its main session).
pub(crate) fn resolve_session(reference: &str, sessions: &[LiveSession]) -> Result<LiveSession> {
    let reference = reference.trim().trim_matches('/');
    if reference.is_empty() {
        bail!("a session ref is required");
    }

    let found = if reference.starts_with("cm__") {
        sessions.iter().find(|s| s.name == reference)
    } else {
        let parts: Vec<&str> = reference.split('/').collect();
        let (project, task, session) = match parts.as_slice() {
            [project, task, session] => (*project, *task, *session),
            [project, task] => (*project, *task, session::MAIN_SESSION),
            _ => bail!(
                "'{reference}' is not a session ref (expected <project>/<task>[/<session>] or a cm__ name)"
            ),
        };
        sessions.iter().find(|s| {
            s.project_name == session::sanitize(project)
                && s.task_name == session::sanitize(task)
                && s.session_name == session::sanitize(session)
        })
    };

    found.cloned().ok_or_else(|| {
        anyhow::anyhow!("no live session matching '{reference}' (see `showrunner list`)")
    })
}

/// Whether a session is still working on its turn. The pane can sit unchanged
/// for seconds mid-turn, so a stable pane alone doesn't mean the agent is done:
/// Claude Code marks work in flight with a spinner line ("✽ Gallivanting…", "⎿
/// Running…") and an "esc to interrupt" hint. Notifications can render below the
/// spinner, so look at the last few transcript lines rather than just the last.
fn session_looks_busy(session_name: &str) -> bool {
    let Some(text) = session::capture_output_plain(session_name, 100) else {
        return false;
    };
    if tail(&text, 6).contains("esc to interrupt") {
        return true;
    }

    let transcript = trim_pane(&text, session::session_agent(session_name));
    transcript
        .lines()
        .rev()
        .filter(|l| !l.trim().is_empty())
        .take(5)
        .any(is_spinner_line)
}

/// A spinner line is a glyph plus a gerund — "✽ Gallivanting…", "⎿ Running…",
/// pi's "⠏ Working..." — possibly with a counter, as opposed to prose that
/// happens to end in an ellipsis.
fn is_spinner_line(line: &str) -> bool {
    let line = line.trim();
    (line.ends_with('…') || line.ends_with("...")) && line.split_whitespace().count() <= 4
}

/// Sample session statuses the way the TUI's worker does: a session counts as
/// running while its pane keeps changing, so this probes twice.
fn sample_statuses(sessions: &[LiveSession]) -> HashMap<String, SessionStatus> {
    let first: HashMap<String, Option<session::SessionProbe>> = sessions
        .iter()
        .map(|s| (s.name.clone(), session::probe_session(&s.name)))
        .collect();

    sleep(Duration::from_millis(800));

    sessions
        .iter()
        .map(|s| {
            let probe = session::probe_session(&s.name);
            let status = match (first.get(&s.name).and_then(|p| p.as_ref()), probe) {
                (_, None) => SessionStatus::Finished,
                (
                    _,
                    Some(session::SessionProbe {
                        reported: Some(status),
                        ..
                    }),
                ) => status,
                (Some(before), Some(after)) if before.content_hash != after.content_hash => {
                    SessionStatus::Running
                }
                (_, Some(after)) if after.has_permission_prompt => {
                    SessionStatus::WaitingForPermission
                }
                _ if session_looks_busy(&s.name) => SessionStatus::Running,
                _ => SessionStatus::WaitingForInput,
            };
            (s.name.clone(), status)
        })
        .collect()
}

fn cmd_list(args: &[String]) -> Result<()> {
    let (positional, flags) = parse_args(
        args,
        &["project", "ref-prefix"],
        &["json", "stats", "no-status", "local"],
    )?;
    if let Some(extra) = positional.first() {
        bail!("unexpected argument '{extra}' (usage: list [--json] [--project <name>])");
    }
    // `--stats` adds what the TUI's worker computes locally — diff churn,
    // branches, PR details — so another host can show this one at parity.
    let stats = flags.contains_key("stats");

    let cfg = Config::load()?;
    let sessions = session::list_sessions().unwrap_or_default();
    // `--no-status` is for callers that see statuses themselves (Herdr): it
    // skips sampling the screens, which takes a moment.
    let statuses = if flags.contains_key("no-status") {
        HashMap::new()
    } else {
        sample_statuses(&sessions)
    };
    let current = current_session_name();
    let project_filter = flags.get("project");
    // Set when a remote lists on behalf of the caller, so printed refs are
    // usable as-is from the caller's side.
    let ref_prefix = flags.get("ref-prefix").cloned().unwrap_or_default();
    let session_ref = |s: &LiveSession| format!("{ref_prefix}{}", session_ref(s));
    // `--project` names a local project, so a filtered list stays local.
    let host_listings: Vec<(remote::Host, Result<String>)> =
        if ref_prefix.is_empty() && project_filter.is_none() && !flags.contains_key("local") {
            remote::hosts(&cfg)
                .into_iter()
                .map(|host| {
                    let listing = list_host(&host, args);
                    (host, listing)
                })
                .collect()
        } else {
            Vec::new()
        };

    // Projects on a host (`ec2:/…`) are listed by that host, under `hosts`.
    let projects: Vec<&crate::config::Project> = cfg
        .projects_ordered()
        .into_iter()
        .filter(|p| remote::host_of_path(&p.path).is_none())
        .filter(|p| project_filter.is_none_or(|f| &p.name == f))
        .collect();
    if let Some(filter) = project_filter.filter(|_| projects.is_empty()) {
        bail!("project '{filter}' not found");
    }

    let records = config::load_sessions();
    let session_value = |s: &LiveSession| {
        let mut v = json!({
            "ref": session_ref(s),
            "cm_name": s.name,
            "name": s.session_name,
            "status": statuses.get(&s.name).map(|st| st.as_str()),
            "agent": session::session_agent(&s.name).id(),
            "current": current.as_deref() == Some(s.name.as_str()),
            "run": session::run_session_name(&s.name),
            "worktree": s.worktree_path(),
            "remote_control": records.get(&s.name).is_some_and(|r| r.remote_control),
        });
        if stats {
            v["diff"] = session::get_diff_stats(&s.name)
                .map(|d| d.to_json())
                .unwrap_or(Value::Null);
            v["branch"] = json!(session::get_session_branch(&s.name));
            v["last_active"] = json!(session::last_active(&s.name));
        }
        v
    };

    if flags.contains_key("json") {
        // Recorded sessions that aren't running (closed, or not restored yet),
        // so a frontend can offer to resume them. Those still in tmux move
        // with `migrate` instead.
        let in_tmux: std::collections::HashSet<String> =
            crate::migrate::tmux_sessions().into_iter().collect();
        let stopped = |project: &str, task: &str| -> Vec<Value> {
            let mut out: Vec<Value> = records
                .iter()
                .filter(|(name, r)| {
                    !r.archived
                        && r.belongs_to(project, task)
                        && !sessions.iter().any(|s| &s.name == *name)
                })
                .map(|(name, r)| {
                    json!({
                        "cm_name": name,
                        "name": r.session_name,
                        "agent": r.agent,
                        "in_tmux": in_tmux.contains(name.as_str()),
                    })
                })
                .collect();
            out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
            out
        };
        let projects: Vec<Value> = projects
            .iter()
            .map(|p| {
                let stacks = p.stack_positions();
                let tasks: Vec<Value> = p
                    .tasks_ordered()
                    .into_iter()
                    .map(|t| {
                        let mut v = json!({
                            "name": t.name,
                            "branch": t.branch,
                            "base_branch": t.base_branch(),
                            "archived": t.archived,
                            "group": t.group,
                            "linear": t.linear,
                            "run": session::run_session_name(&format!("{}-{}", p.name, t.name)),
                            "space": session::task_space(&p.name, &t.name),
                            "stopped": stopped(&p.name, &t.name),
                            "stack": stacks.get(&t.branch).map(|(pos, total)| {
                                json!({ "position": pos, "size": total })
                            }),
                            "sessions": session::sessions_for_task(&p.name, &t.name, &sessions)
                                .iter()
                                .map(session_value)
                                .collect::<Vec<_>>(),
                        });
                        if stats && !t.archived {
                            v["diff"] =
                                session::get_branch_diff(&p.path, &t.branch, t.base_branch())
                                    .map(|d| d.to_json())
                                    .unwrap_or(Value::Null);
                            v["pr"] = ops::cached_pr_info(
                                &p.name,
                                &p.path,
                                &t.branch,
                                Duration::from_secs(60),
                            )
                            .map(|pr| pr.to_json())
                            .unwrap_or(Value::Null);
                        }
                        v
                    })
                    .collect();
                let mut v = json!({
                    "name": p.name,
                    "path": p.path,
                    "group": p.group,
                    "run": session::run_session_name(&p.name),
                    "run_command": p.run_command,
                    "space": session::project_space(&p.name),
                    "adhoc_stopped": stopped(&p.name, session::ADHOC_MARKER),
                    "tasks": tasks,
                    "adhoc_sessions": session::adhoc_sessions_for_project(&p.name, &sessions)
                        .iter()
                        .map(session_value)
                        .collect::<Vec<_>>(),
                });
                if stats {
                    v["branch"] = json!(session::current_branch(&p.path));
                }
                v
            })
            .collect();
        let mut out = json!({
            "projects": projects,
            "data_dir": config::base_dir(),
            "machine_name": cfg.machine_name.clone().unwrap_or_else(crate::app::detect_hostname),
            // Resolved as the TUI does: empty or unknown is the default agent.
            "default_agent": AgentKind::from_id(&cfg.default_agent).unwrap_or_default().id(),
            "coordinator": {
                "cm_name": session::COORDINATOR,
                "space": session::coordinator_space(),
            },
            "routines": crate::routines::listing(&cfg),
        });
        let hosts: Vec<Value> = host_listings
            .into_iter()
            .map(|(host, listing)| {
                match listing.and_then(|text| Ok(serde_json::from_str::<Value>(&text)?)) {
                    Ok(mut host_out) => {
                        host_out["name"] = json!(host.name());
                        host_out
                    }
                    Err(e) => json!({ "name": host.name(), "error": e.to_string() }),
                }
            })
            .collect();
        if !hosts.is_empty() {
            out["hosts"] = json!(hosts);
        }
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }

    if projects.is_empty() {
        println!("no projects configured");
        return Ok(());
    }

    let print_session = |s: &LiveSession| {
        let status = statuses
            .get(&s.name)
            .map(|st| st.as_str())
            .unwrap_or("unknown");
        let agent = session::session_agent(&s.name);
        let agent = if agent == AgentKind::default() {
            String::new()
        } else {
            format!("  agent={agent}")
        };
        let you = if current.as_deref() == Some(s.name.as_str()) {
            "  (this session)"
        } else {
            ""
        };
        println!("    {:<40} {status}{agent}{you}", session_ref(s));
    };

    for project in projects {
        let group = project
            .group
            .as_deref()
            .map(|g| format!("  group={g}"))
            .unwrap_or_default();
        println!("{}  ({}){group}", project.name, project.path);
        let stacks = project.stack_positions();
        for task in project.tasks_ordered() {
            let archived = if task.archived { "  [archived]" } else { "" };
            let group = task
                .group
                .as_deref()
                .map(|g| format!("  group={g}"))
                .unwrap_or_default();
            let stack = stacks
                .get(&task.branch)
                .map(|(pos, total)| format!("  stack={pos}/{total}"))
                .unwrap_or_default();
            let linear = task
                .linear
                .as_deref()
                .map(|url| format!("  linear={url}"))
                .unwrap_or_default();
            println!(
                "  task {}  branch={} base={}{group}{stack}{linear}{archived}",
                task.name,
                task.branch,
                task.base_branch()
            );
            let task_sessions = session::sessions_for_task(&project.name, &task.name, &sessions);
            if task_sessions.is_empty() {
                println!("    (no live sessions)");
            }
            for s in &task_sessions {
                print_session(s);
            }
        }
        let adhoc = session::adhoc_sessions_for_project(&project.name, &sessions);
        if !adhoc.is_empty() {
            println!("  adhoc sessions");
            for s in &adhoc {
                print_session(s);
            }
        }
    }

    for (host, listing) in host_listings {
        println!(
            "\nhost {} ({})  — refs are prefixed `{}:`",
            host.name(),
            host.location(),
            host.name()
        );
        match listing {
            Ok(text) => print!("{text}"),
            Err(e) => println!("  unreachable: {e}"),
        }
    }

    Ok(())
}

/// The host's own `list` output for the same args, refs prefixed with its name.
fn list_host(host: &remote::Host, args: &[String]) -> Result<String> {
    let mut host_args = vec!["list".to_string()];
    host_args.extend(args.iter().cloned());
    host_args.push(format!("--ref-prefix={}:", host.name()));
    host.output(&host_args)
}

fn cmd_task(args: &[String]) -> Result<()> {
    match args.first().map(String::as_str) {
        Some("create") => cmd_task_create(&args[1..]),
        Some("set-base") => cmd_task_set_base(&args[1..]),
        Some("set-group") => cmd_task_set_group(&args[1..]),
        Some("set-linear") => cmd_task_set_linear(&args[1..]),
        Some("delete") => cmd_task_delete(&args[1..]),
        Some(other) if let Some(result) = cli_actions::task_action(other, &args[1..]) => result,
        Some(other) => {
            bail!(
                "unknown task command '{other}' (expected create, set-base, set-group, \
                 set-linear or delete)"
            )
        }
        None => bail!(
            "usage: task create <project> <name> | task set-base <project> <task> <branch> | \
             task set-group <project> <task> [<group>] | \
             task set-linear <project> <task> [<url|id>] | task delete <project> <task> --yes"
        ),
    }
}

fn cmd_task_create(args: &[String]) -> Result<()> {
    let (positional, flags) = parse_args(
        args,
        &["branch", "base", "group", "prompt", "agent", "linear", "pr"],
        &[],
    )?;
    let [project_name, task_name] = positional.as_slice() else {
        bail!(
            "usage: task create <project> <name> [--branch <b> [--base <b>] | --pr <url|number>] \
             [--group <g>] [--prompt <text>] [--agent <id>] [--linear <url|id>]"
        );
    };

    let cfg = Config::load()?;
    let project = ops::find_project(&cfg, project_name)?;
    let mut flags = flags;
    if let Some(pr) = flags.remove("pr") {
        if flags.contains_key("branch") || flags.contains_key("base") {
            bail!("--pr sets the branch and base itself; leave out --branch and --base");
        }
        let pr = ops::pr_task(&project.path, &pr)?;
        flags.insert("branch".into(), pr.branch);
        if let Some(base) = pr.base {
            flags.insert("base".into(), base);
        }
        if let Some(linear) = pr.linear.filter(|_| !flags.contains_key("linear")) {
            flags.insert("linear".into(), linear);
        }
    }
    let agent = ops::resolve_agent(&cfg, flags.get("agent").map(String::as_str))?;
    let linear = flags
        .get("linear")
        .map(|r| config::linear_ticket_url(r, cfg.linear_workspace.as_deref()))
        .transpose()?;
    let base = flags.get("base").map(String::as_str);
    let (branch, cm_name) = ops::create_task(
        &cfg,
        project,
        task_name,
        flags.get("branch").map(String::as_str),
        base,
        flags.get("group").map(String::as_str),
        flags
            .get("prompt")
            .map(String::as_str)
            .filter(|p| !p.trim().is_empty()),
        linear,
        agent,
    )?;

    let session = LiveSession::from_name(&cm_name)
        .map(|s| session_ref(&s))
        .unwrap_or(cm_name);
    match base.map(str::trim).filter(|b| !b.is_empty()) {
        Some(base) => println!("created task '{task_name}' on branch {branch} (base {base})"),
        None => println!("created task '{task_name}' on branch {branch}"),
    }
    println!("main session: {session}");
    Ok(())
}

fn cmd_task_set_base(args: &[String]) -> Result<()> {
    let (positional, _) = parse_args(args, &[], &[])?;
    let [project_name, task_name, base] = positional.as_slice() else {
        bail!("usage: task set-base <project> <task> <branch>   ('main' resets to the default)");
    };

    let cfg = Config::load()?;
    let project = ops::find_project(&cfg, project_name)?;
    let Some(task) = project.tasks.iter().find(|t| t.name == *task_name) else {
        bail!("task '{task_name}' not found in project '{project_name}'");
    };

    let base = base.trim();
    let new_base = Some(base.to_string()).filter(|b| !b.is_empty() && b != "main");
    if let Some(b) = &new_base
        && !session::branch_exists(&project.path, b)
    {
        bail!(
            "base branch '{b}' does not exist in {} (create it first, or check the name)",
            project.path
        );
    }

    session::record_base_branch(&project.path, &task.branch, new_base.as_deref());
    let label = new_base.as_deref().unwrap_or("main").to_string();
    let (project_name, task_name) = (project_name.clone(), task_name.clone());
    let task_for_msg = task_name.clone();
    Config::modify(move |c| {
        c.set_task_base_branch(&project_name, &task_name, new_base);
    })?;
    println!("base branch for '{task_for_msg}' set to {label}");
    Ok(())
}

fn cmd_task_set_group(args: &[String]) -> Result<()> {
    let (positional, _) = parse_args(args, &[], &[])?;
    let (project_name, task_name, group) = match positional.as_slice() {
        [project_name, task_name] => (project_name, task_name, None),
        [project_name, task_name, group] => (project_name, task_name, Some(group.clone())),
        _ => {
            bail!("usage: task set-group <project> <task> [<group>]   (omit the group to ungroup)")
        }
    };

    let cfg = Config::load()?;
    let project = ops::find_project(&cfg, project_name)?;
    if !project.tasks.iter().any(|t| t.name == *task_name) {
        bail!("task '{task_name}' not found in project '{project_name}'");
    }

    let group = group.as_deref().and_then(config::normalize_group);
    let (project_name, task_name) = (project_name.clone(), task_name.clone());
    let task_for_msg = task_name.clone();
    let group_for_msg = group.clone();
    Config::modify(move |c| {
        c.set_task_group(&project_name, &task_name, group);
    })?;
    match group_for_msg {
        Some(g) => println!("'{task_for_msg}' moved to group '{g}'"),
        None => println!("'{task_for_msg}' removed from its group"),
    }
    Ok(())
}

fn cmd_task_set_linear(args: &[String]) -> Result<()> {
    let (positional, _) = parse_args(args, &[], &[])?;
    let (project_name, task_name, reference) = match positional.as_slice() {
        [project_name, task_name] => (project_name, task_name, None),
        [project_name, task_name, reference] => (project_name, task_name, Some(reference)),
        _ => bail!(
            "usage: task set-linear <project> <task> [<url|id>]   (omit the ticket to unlink)"
        ),
    };

    let cfg = Config::load()?;
    let project = ops::find_project(&cfg, project_name)?;
    if !project.tasks.iter().any(|t| t.name == *task_name) {
        bail!("task '{task_name}' not found in project '{project_name}'");
    }

    let url = reference
        .map(|r| config::linear_ticket_url(r, cfg.linear_workspace.as_deref()))
        .transpose()?;
    let (project_name, task_name) = (project_name.clone(), task_name.clone());
    let task_for_msg = task_name.clone();
    let url_for_msg = url.clone();
    Config::modify(move |c| {
        c.set_task_linear(&project_name, &task_name, url);
    })?;
    match url_for_msg {
        Some(url) => println!("'{task_for_msg}' linked to {url}"),
        None => println!("'{task_for_msg}' unlinked from Linear"),
    }
    Ok(())
}

fn cmd_task_delete(args: &[String]) -> Result<()> {
    let (positional, flags) = parse_args(args, &[], &["yes"])?;
    let [project_name, task_name] = positional.as_slice() else {
        bail!("usage: task delete <project> <task> --yes");
    };
    if !flags.contains_key("yes") {
        bail!(
            "deleting a task kills its sessions and removes their worktrees and branches — \
             pass --yes to confirm"
        );
    }

    let cfg = Config::load()?;
    let project = ops::find_project(&cfg, project_name)?;
    ops::delete_task(project, task_name)?;
    println!("deleted task '{task_name}'");
    Ok(())
}

fn cmd_session(args: &[String]) -> Result<()> {
    match args.first().map(String::as_str) {
        Some("create") => cmd_session_create(&args[1..]),
        Some("kill") => cmd_session_kill(&args[1..]),
        Some("move") => cmd_session_move(&args[1..]),
        Some("export") => cmd_session_export(&args[1..]),
        Some("import") => cmd_session_import(&args[1..]),
        Some("release") => cmd_session_release(&args[1..]),
        Some("remote-control") => cmd_session_remote_control(&args[1..]),
        Some("info") => cmd_session_info(&args[1..]),
        Some("ticket") => cmd_session_ticket(&args[1..]),
        Some("pr") => cmd_session_pr(&args[1..]),
        Some("activity") => cmd_session_activity(&args[1..]),
        Some("set-conversation") => cmd_session_set_conversation(&args[1..]),
        Some(other) if let Some(result) = cli_actions::session_action(other, &args[1..]) => result,
        Some(other) => bail!(
            "unknown session command '{other}' (expected create, kill, move, remote-control, \
             info, ticket, pr or set-conversation)"
        ),
        None => bail!(
            "usage: session create <project> <task> | session kill <session> --yes | \
             session move <session> --to <host>"
        ),
    }
}

const HANDOFF_QUESTION: &str = "Your session is being moved to another machine, where a fresh \
agent continues in a new worktree on your branch. Reply with a handoff note for it: the goal, \
what is done, what is in progress, and concrete next steps. Uncommitted changes are committed and \
pushed for you — don't change anything further.";

/// Move a session to another machine: collect a handoff note, commit and push
/// its branch, recreate it on the destination, then remove it here.
fn cmd_session_move(args: &[String]) -> Result<()> {
    let (positional, flags) = parse_args(args, &["to", "note"], &["no-handoff"])?;
    let ([reference], Some(to)) = (positional.as_slice(), flags.get("to")) else {
        bail!(
            "usage: session move <session> --to <host|local> [--note <handoff text>] [--no-handoff]"
        );
    };

    let cfg = Config::load()?;
    let (source, source_ref) = remote::Target::split_ref(&cfg, reference);
    let dest = remote::Target::by_name(&cfg, to)?;
    if source.name() == dest.name() {
        bail!("session '{reference}' is already on {}", dest.name());
    }
    let arg = |items: &[&str]| -> Vec<String> { items.iter().map(|s| s.to_string()).collect() };

    // An agent moving its own session can't be asked for a note (it is busy
    // running this command) and dies with the session at the end.
    let moving_self = matches!(source, remote::Target::Local)
        && resolve_recorded_session(&source_ref)
            .ok()
            .is_some_and(|name| current_session_name().as_deref() == Some(name.as_str()));

    let note = if let Some(note) = flags.get("note") {
        Some(note.clone())
    } else if flags.contains_key("no-handoff") {
        None
    } else if moving_self {
        eprintln!("moving this session itself: pass --note to hand over context (none given)");
        None
    } else {
        eprintln!("asking {reference} for a handoff note…");
        match source.output(&arg(&[
            "ask",
            &source_ref,
            HANDOFF_QUESTION,
            "--timeout",
            "300",
        ])) {
            Ok(reply) => Some(reply),
            Err(e) => {
                eprintln!("no handoff note ({e}); moving without one");
                None
            }
        }
    };

    eprintln!("committing and pushing…");
    let export_json = source.output(&arg(&["session", "export", &source_ref]))?;
    let export: ops::SessionExport = serde_json::from_str(export_json.trim())?;

    let from = match &source {
        remote::Target::Local => cfg
            .remote
            .as_ref()
            .and_then(|r| r.local_name.clone())
            .unwrap_or_else(crate::app::detect_hostname),
        remote::Target::Host(h) => h.name().to_string(),
    };
    let prompt = handoff_prompt(&export, &from, note.as_deref());

    eprintln!("creating the session on {}…", dest.name());
    let created = dest.output(&arg(&[
        "session",
        "import",
        "--spec",
        export_json.trim(),
        "--prompt",
        &prompt,
    ]))?;

    let created_ref = created
        .trim()
        .strip_prefix("created session: ")
        .unwrap_or(created.trim());
    let dest_prefix = match &dest {
        remote::Target::Local => String::new(),
        remote::Target::Host(h) => format!("{}:", h.name()),
    };
    if moving_self {
        // Releasing kills the session we run in: report before, not after.
        println!(
            "moved {reference} → {dest_prefix}{created_ref}; this session ends now — continue there"
        );
        let _ = std::io::stdout().flush();
    }
    source.output(&arg(&["session", "release", &source_ref, "--yes"]))?;
    if !moving_self {
        println!("moved {reference} → {dest_prefix}{created_ref}");
    }
    Ok(())
}

fn handoff_prompt(export: &ops::SessionExport, from: &str, note: Option<&str>) -> String {
    let mut prompt = format!(
        "You continue the session {}/{}/{} that was moved here from {from}. Its branch \
         `{}` was committed and pushed; this worktree has it checked out.",
        export.project_name, export.task_name, export.session_name, export.branch
    );
    match note {
        Some(note) => prompt.push_str(&format!(
            "\n\nHandoff note from the previous agent:\n\n{}",
            note.trim()
        )),
        None => prompt.push_str(" No handoff note was recorded."),
    }
    prompt.push_str(
        "\n\nStart with `git log --oneline -10` and `git status` to see where things stand, then \
         continue the work.",
    );
    prompt
}

/// Resolve a session ref to the name of a *recorded* session, live or
/// not — a session whose agent died can still be moved.
pub(crate) fn resolve_recorded_session(reference: &str) -> Result<String> {
    let reference = reference.trim().trim_matches('/');
    let cm_name = if reference.starts_with("cm__") {
        reference.to_string()
    } else {
        match reference.split('/').collect::<Vec<_>>().as_slice() {
            [project, task, session] => session::build_session_name(project, task, session),
            [project, task] => session::build_session_name(project, task, session::MAIN_SESSION),
            _ => bail!("'{reference}' is not a session ref"),
        }
    };
    if !config::load_sessions().contains_key(&cm_name) {
        bail!("no session matching '{reference}' (see `showrunner list`)");
    }
    Ok(cm_name)
}

fn cmd_session_export(args: &[String]) -> Result<()> {
    let (positional, _) = parse_args(args, &[], &[])?;
    let [reference] = positional.as_slice() else {
        bail!("usage: session export <session>");
    };
    let cfg = Config::load()?;
    let cm_name = resolve_recorded_session(reference)?;
    let export = ops::export_session(&cfg, &cm_name)?;
    println!("{}", serde_json::to_string(&export)?);
    Ok(())
}

fn cmd_session_import(args: &[String]) -> Result<()> {
    let (positional, flags) = parse_args(args, &["spec", "prompt"], &[])?;
    let (None, Some(spec)) = (positional.first(), flags.get("spec")) else {
        bail!("usage: session import --spec <json> [--prompt <text>]");
    };
    let cfg = Config::load()?;
    let export: ops::SessionExport = serde_json::from_str(spec)?;
    let prompt = flags.get("prompt").cloned().unwrap_or_default();
    let cm_name = ops::import_session(&cfg, &export, &prompt)?;
    let session = LiveSession::from_name(&cm_name)
        .map(|s| session_ref(&s))
        .unwrap_or(cm_name);
    println!("created session: {session}");
    Ok(())
}

/// The PR of a session's task, fetched live, as JSON.
fn cmd_session_pr(args: &[String]) -> Result<()> {
    let (positional, _) = parse_args(args, &[], &[])?;
    let cm_name = match positional.as_slice() {
        [reference] => resolve_recorded_session(reference)?,
        [] => current_session_name()
            .ok_or_else(|| anyhow::anyhow!("not inside a showrunner session; pass <session>"))?,
        _ => bail!("usage: session pr [<session>]"),
    };
    let record = config::load_sessions()
        .remove(&cm_name)
        .ok_or_else(|| anyhow::anyhow!("no session record for {cm_name}"))?;
    if session::is_adhoc_marker(&record.task_name) {
        bail!("adhoc sessions have no PR");
    }
    let pr = ops::pr_details(&record.project_path, &record.task_branch)?;
    println!("{}", serde_json::to_string(&pr)?);
    Ok(())
}

/// What a session's Claude is doing, read from its conversation, as JSON: the
/// board Herdr's Activity panel shows.
fn cmd_session_activity(args: &[String]) -> Result<()> {
    let (positional, flags) = parse_args(args, &["output"], &[])?;
    let cm_name = match positional.as_slice() {
        [reference] if reference == session::COORDINATOR => reference.clone(),
        [reference] => resolve_recorded_session(reference)?,
        [] => current_session_name()
            .ok_or_else(|| anyhow::anyhow!("not inside a showrunner session; pass <session>"))?,
        _ => bail!("usage: session activity [<session>] [--output <shell id>]"),
    };
    let file = session::conversation_file(&cm_name)
        .ok_or_else(|| anyhow::anyhow!("no Claude conversation for this session"))?;
    if let Some(shell) = flags.get("output") {
        let output = crate::activity::shell_output(&file, shell)
            .ok_or_else(|| anyhow::anyhow!("no output for shell {shell}"))?;
        print!("{output}");
        return Ok(());
    }
    println!("{}", serde_json::to_string(&crate::activity::board(&file))?);
    Ok(())
}

/// Record the Claude conversation a session runs, so recreation resumes it
/// (the showrunner Claude mod calls this when it changes, e.g. on `/clear`).
fn cmd_session_set_conversation(args: &[String]) -> Result<()> {
    let (positional, flags) = parse_args(args, &[], &["hook"])?;
    // As a Claude hook (SessionStart): the conversation id comes on stdin, the
    // session is the one it runs in. Never fails: a hook error shows in Claude.
    if flags.contains_key("hook") {
        let mut input = String::new();
        let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut input);
        let id = serde_json::from_str::<Value>(&input)
            .ok()
            .and_then(|v| v["session_id"].as_str().map(str::to_string));
        if let (Some(cm_name), Some(id)) = (current_session_name(), id) {
            config::set_session_record_claude_session_id(&cm_name, &id);
        }
        return Ok(());
    }
    let [reference, id] = positional.as_slice() else {
        bail!("usage: session set-conversation <session> <id>");
    };
    let cm_name = resolve_recorded_session(reference)?;
    config::set_session_record_claude_session_id(&cm_name, id);
    Ok(())
}

/// The Linear ticket linked to a session's task, fetched live, as JSON.
fn cmd_session_ticket(args: &[String]) -> Result<()> {
    let (positional, _) = parse_args(args, &[], &[])?;
    // A ticket's URL works without the session (its machine may have no token).
    if let [url] = positional.as_slice()
        && let Some(id) = config::linear_ticket_id(url)
    {
        let ticket = ops::linear_ticket(id, config::linear_workspace(url))?;
        println!("{}", serde_json::to_string(&ticket)?);
        return Ok(());
    }
    let cm_name = match positional.as_slice() {
        [reference] => resolve_recorded_session(reference)?,
        [] => current_session_name()
            .ok_or_else(|| anyhow::anyhow!("not inside a showrunner session; pass <session>"))?,
        _ => bail!("usage: session ticket [<session> | <ticket url>]"),
    };
    let record = config::load_sessions()
        .remove(&cm_name)
        .ok_or_else(|| anyhow::anyhow!("no session record for {cm_name}"))?;
    let cfg = Config::load()?;
    let url = cfg
        .find_task(&record.project_name, &record.task_name)
        .and_then(|t| t.linear.clone())
        .ok_or_else(|| anyhow::anyhow!("no Linear ticket linked to this task"))?;
    let id = config::linear_ticket_id(&url)
        .ok_or_else(|| anyhow::anyhow!("'{url}' is not a Linear issue URL"))?;
    let ticket = ops::linear_ticket(id, config::linear_workspace(&url))?;
    println!("{}", serde_json::to_string(&ticket)?);
    Ok(())
}

/// One session's context as JSON, cheap enough to poll from inside it: its
/// task, branch, PR (cached), diff and siblings with their reported status.
fn cmd_session_info(args: &[String]) -> Result<()> {
    let (positional, _) = parse_args(args, &[], &[])?;
    let cm_name = match positional.as_slice() {
        [reference] => resolve_recorded_session(reference)?,
        [] => current_session_name()
            .ok_or_else(|| anyhow::anyhow!("not inside a showrunner session; pass <session>"))?,
        _ => bail!("usage: session info [<session>]"),
    };
    let record = config::load_sessions()
        .remove(&cm_name)
        .ok_or_else(|| anyhow::anyhow!("no session record for {cm_name}"))?;
    let cfg = Config::load()?;
    let sessions = session::list_sessions().unwrap_or_default();
    let is_adhoc = session::is_adhoc_marker(&record.task_name);
    let siblings = if is_adhoc {
        session::adhoc_sessions_for_project(&record.project_name, &sessions)
    } else {
        session::sessions_for_task(&record.project_name, &record.task_name, &sessions)
    };
    let task = (!is_adhoc)
        .then(|| cfg.find_task(&record.project_name, &record.task_name))
        .flatten();

    let mut out = json!({
        "project": record.project_name,
        "task": (!is_adhoc).then_some(&record.task_name),
        "session": record.session_name,
        "branch": session::get_session_branch(&cm_name),
        "session_diff": session::get_diff_stats(&cm_name).map(|d| d.to_json()),
        "siblings": siblings
            .iter()
            .filter(|s| s.name != cm_name)
            .map(|s| json!({
                "name": s.session_name,
                "agent": session::session_agent(&s.name).id(),
                "status": session::reported_status(&s.name).map(|st| st.as_str()),
            }))
            .collect::<Vec<_>>(),
    });
    if let Some(task) = task {
        out["base_branch"] = json!(task.base_branch());
        out["linear"] = json!(task.linear);
        out["linear_state"] = json!(
            task.linear
                .as_deref()
                .and_then(config::linear_ticket_id)
                .and_then(|id| ops::cached_linear_state(
                    &record.project_name,
                    &task.branch,
                    id,
                    task.linear.as_deref().and_then(config::linear_workspace),
                    Duration::from_secs(300),
                ))
        );
        out["task_diff"] = json!(
            session::get_branch_diff(&record.project_path, &task.branch, task.base_branch())
                .map(|d| d.to_json())
        );
        out["pr"] = json!(
            ops::cached_pr_info(
                &record.project_name,
                &record.project_path,
                &task.branch,
                Duration::from_secs(300),
            )
            .map(|pr| pr.to_json())
        );
    }
    println!("{}", serde_json::to_string(&out)?);
    Ok(())
}

/// Turn Remote Control on or off for a Claude session: the running agent gets
/// `/remote-control`, and the record keeps the setting for recreation.
fn cmd_session_remote_control(args: &[String]) -> Result<()> {
    let (positional, _) = parse_args(args, &[], &[])?;
    let (reference, state) = match positional.as_slice() {
        [reference] => (reference, None),
        [reference, state] => (reference, Some(state.as_str())),
        _ => bail!("usage: session remote-control <session> [on|off]"),
    };
    let cm_name = resolve_recorded_session(reference)?;
    let record = config::load_sessions()
        .remove(&cm_name)
        .ok_or_else(|| anyhow::anyhow!("no session record for {cm_name}"))?;
    if record.agent_kind() != AgentKind::Claude {
        bail!("Remote Control is only available for Claude sessions");
    }
    let on = match state {
        None => !record.remote_control,
        Some("on") => true,
        Some("off") => false,
        Some(other) => bail!("expected 'on' or 'off', got '{other}'"),
    };
    let name = session::remote_control_name(
        &record.project_name,
        &record.task_name,
        &record.session_name,
    );
    if on == record.remote_control {
        println!(
            "Remote Control already {}: {name}",
            if on { "on" } else { "off" }
        );
        return Ok(());
    }

    let live = session::list_sessions()
        .unwrap_or_default()
        .iter()
        .any(|s| s.name == cm_name);
    if live {
        if on {
            session::connect_remote_control(&cm_name, &name)?;
        } else {
            session::disconnect_remote_control(&cm_name)?;
        }
    }
    config::set_session_record_remote_control(&cm_name, on);
    println!("Remote Control {}: {name}", if on { "on" } else { "off" });
    Ok(())
}

fn cmd_session_release(args: &[String]) -> Result<()> {
    let (positional, flags) = parse_args(args, &[], &["yes"])?;
    let ([reference], true) = (positional.as_slice(), flags.contains_key("yes")) else {
        bail!("usage: session release <session> --yes");
    };
    let cm_name = resolve_recorded_session(reference)?;
    // Releasing the session we run in ends this process too — say so first.
    let from_inside = current_session_name().as_deref() == Some(cm_name.as_str());
    if from_inside {
        println!("released session: {reference} (this one — ending now)");
        let _ = std::io::stdout().flush();
    }
    ops::release_session(&cm_name, from_inside)?;
    if !from_inside {
        println!("released session: {reference}");
    }
    Ok(())
}

fn cmd_session_create(args: &[String]) -> Result<()> {
    let (positional, flags) = parse_args(args, &["prompt", "agent"], &["no-worktree"])?;
    let [project_name, task_name] = positional.as_slice() else {
        bail!(
            "usage: session create <project> <task> [--prompt <text>] [--no-worktree] [--agent <id>]"
        );
    };

    let cfg = Config::load()?;
    let project = ops::find_project(&cfg, project_name)?;
    let task = project
        .tasks
        .iter()
        .find(|t| t.name == *task_name)
        .ok_or_else(|| anyhow::anyhow!("task '{task_name}' not found"))?;

    let agent = ops::resolve_agent(&cfg, flags.get("agent").map(String::as_str))?;
    let cm_name = ops::create_session(
        &cfg,
        project,
        &task.name,
        &task.branch,
        !flags.contains_key("no-worktree"),
        flags
            .get("prompt")
            .map(String::as_str)
            .filter(|p| !p.trim().is_empty()),
        agent,
    )?;

    let session = LiveSession::from_name(&cm_name)
        .map(|s| session_ref(&s))
        .unwrap_or(cm_name);
    println!("created session: {session}");
    Ok(())
}

fn cmd_session_kill(args: &[String]) -> Result<()> {
    let (positional, flags) = parse_args(args, &[], &["yes"])?;
    let [reference] = positional.as_slice() else {
        bail!("usage: session kill <session> --yes");
    };
    if !flags.contains_key("yes") {
        bail!(
            "killing a session removes its worktree and branch, losing unmerged work — \
             pass --yes to confirm"
        );
    }

    let sessions = session::list_sessions().unwrap_or_default();
    let session = resolve_session(reference, &sessions)?;
    if current_session_name().as_deref() == Some(session.name.as_str()) {
        bail!("that is this session — ask the user to kill it instead");
    }

    ops::kill_session(&session.name)?;
    println!("killed session: {}", session_ref(&session));
    Ok(())
}

fn cmd_send(args: &[String]) -> Result<()> {
    let (positional, flags) = parse_args(args, &[], &["no-submit"])?;
    let (reference, text) = positional
        .split_first()
        .ok_or_else(|| anyhow::anyhow!("usage: send <session> <text> [--no-submit]"))?;
    let text = text.join(" ");
    if text.trim().is_empty() {
        bail!("nothing to send");
    }

    let sessions = session::list_sessions().unwrap_or_default();
    let session = resolve_session_or_coordinator(reference, &sessions)?;
    session::send_text(&session.name, &text, !flags.contains_key("no-submit"))?;
    println!("sent to {}", session_ref(&session));
    Ok(())
}

fn cmd_attach(args: &[String]) -> Result<()> {
    let [reference] = args else {
        bail!("usage: attach <session>");
    };
    let sessions = session::list_sessions().unwrap_or_default();
    session::attach_session(&resolve_session_or_coordinator(reference, &sessions)?.name)
}

fn cmd_output(args: &[String]) -> Result<()> {
    let (positional, flags) = parse_args(args, &["lines"], &[])?;
    let [reference] = positional.as_slice() else {
        bail!("usage: output <session> [--lines <n>]");
    };
    let lines: usize = match flags.get("lines") {
        Some(v) => v
            .parse()
            .map_err(|_| anyhow::anyhow!("--lines must be a number"))?,
        None => 200,
    };

    let sessions = session::list_sessions().unwrap_or_default();
    let session = resolve_session_or_coordinator(reference, &sessions)?;
    let text = session::capture_output_plain(&session.name, lines.clamp(10, 5000))
        .ok_or_else(|| anyhow::anyhow!("could not capture output for {reference}"))?;
    println!(
        "{}",
        trim_pane(&text, session::session_agent(&session.name))
    );
    Ok(())
}

/// How long a session's pane must stay unchanged, on top of showing no work in
/// flight, before its answer counts as complete.
const IDLE_POLLS: u32 = 6;
const POLL_INTERVAL: Duration = Duration::from_millis(500);
/// A session echoes a pasted message almost immediately; no change within this
/// window means it never received it.
const REACT_TIMEOUT: Duration = Duration::from_secs(20);

fn cmd_ask(args: &[String]) -> Result<()> {
    let (positional, flags) = parse_args(args, &["timeout"], &[])?;
    let (reference, question) = positional
        .split_first()
        .ok_or_else(|| anyhow::anyhow!("usage: ask <session> <question> [--timeout <secs>]"))?;
    let question = question.join(" ");
    if question.trim().is_empty() {
        bail!("a question is required");
    }
    let timeout = match flags.get("timeout") {
        Some(v) => Duration::from_secs(
            v.parse()
                .map_err(|_| anyhow::anyhow!("--timeout must be a number of seconds"))?,
        ),
        None => Duration::from_secs(300),
    };

    let sessions = session::list_sessions().unwrap_or_default();
    let session = resolve_session_or_coordinator(reference, &sessions)?;
    let name = &session.name;
    if current_session_name().as_deref() == Some(name.as_str()) {
        bail!("that ref is this session — you can't ask yourself");
    }

    let token = ask_token();
    let message = format!(
        "{question}\n\n\
         (Asked by another Showrunner session via `showrunner ask`, which is waiting for \
         your reply. Answer concisely in your response text; don't change files unless the \
         question asks you to.)\n\
         [cm-ask {token}]"
    );

    if let Some(end) = session::send_and_wait(name, &message, timeout.as_secs())? {
        return match end {
            TurnEnd::Done => {
                print_reply(name, &token);
                Ok(())
            }
            TurnEnd::NeedsUser => {
                print_reply(name, &token);
                bail!(
                    "session {} is waiting for the user (permission or question dialog) — \
                     its answer is incomplete",
                    session_ref(&session)
                )
            }
            TurnEnd::TimedOut => {
                print_reply(name, &token);
                bail!(
                    "session {} was still working after {}s — the answer above is partial \
                     (retry with --timeout, or read more with `showrunner output`)",
                    session_ref(&session),
                    timeout.as_secs()
                )
            }
            TurnEnd::NotStarted => bail!(
                "session {} did not react to the question (is its agent running there?)",
                session_ref(&session)
            ),
        };
    }

    // Agents that don't report their status: watch the screen until it settles.
    let mut last_hash = session::probe_session(name)
        .ok_or_else(|| anyhow::anyhow!("session {} is not running claude", session_ref(&session)))?
        .content_hash;
    session::send_text(name, &message, true)?;

    let start = Instant::now();
    let mut idle_polls = 0;
    let mut reacted = false;

    loop {
        sleep(POLL_INTERVAL);

        let Some(probe) = session::probe_session(name) else {
            bail!("session {} died while answering", session_ref(&session));
        };

        if probe.content_hash != last_hash {
            last_hash = probe.content_hash;
            idle_polls = 0;
            reacted = true;
        } else {
            idle_polls += 1;
        }

        if reacted && idle_polls >= IDLE_POLLS && !session_looks_busy(name) {
            print_reply(name, &token);
            if probe.has_permission_prompt {
                bail!(
                    "session {} is waiting for the user (permission or question dialog) — \
                     its answer is incomplete",
                    session_ref(&session)
                );
            }
            return Ok(());
        }

        if !reacted && start.elapsed() > REACT_TIMEOUT {
            bail!(
                "session {} did not react to the question (is claude running there?)",
                session_ref(&session)
            );
        }

        if start.elapsed() > timeout {
            print_reply(name, &token);
            bail!(
                "session {} was still working after {}s — the answer above is partial \
                 (retry with --timeout, or read more with `showrunner output`)",
                session_ref(&session),
                timeout.as_secs()
            );
        }
    }
}

/// Token appended to an asked question so the reply can be sliced out of the
/// target pane's transcript.
fn ask_token() -> String {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0);
    format!("{:x}", nanos ^ (std::process::id() as u64) << 32)
}

fn print_reply(session_name: &str, token: &str) {
    let agent = session::session_agent(session_name);
    match session::capture_output_plain(session_name, 2000) {
        Some(pane) => match extract_reply(&pane, token, agent) {
            Some(reply) => println!("{reply}"),
            None => {
                eprintln!("(could not locate the reply in the pane; showing its tail)");
                println!("{}", trim_pane(&tail(&pane, 60), agent));
            }
        },
        None => eprintln!("(could not capture the session's output)"),
    }
}

/// Everything the target printed after the echoed question, with the input box
/// and footer chrome stripped.
fn extract_reply(pane: &str, token: &str, agent: AgentKind) -> Option<String> {
    let after_marker = |idx: usize| -> Option<String> {
        let rest = pane[idx..].split_once('\n')?.1;
        let cleaned = trim_pane(rest, agent);
        (!cleaned.trim().is_empty()).then_some(cleaned)
    };

    // The token sits on the last line of the question, so the reply follows it.
    // A reply that quotes the token back would shadow it — fall back to the
    // first occurrence then.
    let last = pane.rfind(token)?;
    after_marker(last).or_else(|| after_marker(pane.find(token)?))
}

/// Drop the input area and status hints captured below the transcript,
/// plus surrounding blank lines and trailing spaces. Chrome differs per agent:
/// Claude frames its prompt in a box or between horizontal rules, codex's
/// input line starts with `›` (its ─ rules are transcript content).
fn trim_pane(text: &str, agent: AgentKind) -> String {
    let mut lines: Vec<&str> = text.lines().map(str::trim_end).collect();

    let is_chrome = |line: &&str| agent.is_prompt_chrome(line);

    if let Some(last) = lines.iter().rposition(is_chrome) {
        let mut start = last;
        while start > 0 && (is_chrome(&lines[start - 1]) || lines[start - 1].trim().is_empty()) {
            start -= 1;
        }
        lines.truncate(start);
    }

    while lines.first().is_some_and(|l| l.trim().is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn dispatch_falls_through_to_the_tui_without_arguments() {
        assert!(dispatch(&[]).is_none());
        assert!(dispatch(&args(&["nonsense"])).is_none());
    }

    #[test]
    fn parse_args_splits_positionals_flags_and_inline_values() {
        let (positional, flags) = parse_args(
            &args(&["myapp", "fix-auth", "--prompt", "do a thing", "--json"]),
            &["prompt"],
            &["json"],
        )
        .unwrap();
        assert_eq!(positional, vec!["myapp", "fix-auth"]);
        assert_eq!(flags.get("prompt").unwrap(), "do a thing");
        assert_eq!(flags.get("json").unwrap(), "true");

        let (_, flags) = parse_args(&args(&["--lines=50"]), &["lines"], &[]).unwrap();
        assert_eq!(flags.get("lines").unwrap(), "50");
    }

    #[test]
    fn parse_args_rejects_unknown_flags_and_missing_values() {
        assert!(parse_args(&args(&["--nope"]), &[], &[]).is_err());
        assert!(parse_args(&args(&["--prompt"]), &["prompt"], &[]).is_err());
        assert!(parse_args(&args(&["--json=1"]), &[], &["json"]).is_err());
    }

    fn sessions() -> Vec<LiveSession> {
        ["cm__my-app__fix-auth__main", "cm__my-app__fix-auth__2"]
            .iter()
            .map(|n| LiveSession::from_name(n).unwrap())
            .collect()
    }

    #[test]
    fn resolve_session_accepts_refs_cm_names_and_task_shorthand() {
        let sessions = sessions();
        let resolve = |r: &str| resolve_session(r, &sessions).map(|s| s.name);

        assert_eq!(
            resolve("my-app/fix-auth/2").unwrap(),
            "cm__my-app__fix-auth__2"
        );
        assert_eq!(
            resolve("my-app/fix-auth").unwrap(),
            "cm__my-app__fix-auth__main"
        );
        assert_eq!(
            resolve("cm__my-app__fix-auth__main").unwrap(),
            "cm__my-app__fix-auth__main"
        );
        // Names as written in the config resolve too — they get sanitized the
        // same way the session name was built.
        assert_eq!(
            resolve("my app/fix-auth/2").unwrap(),
            "cm__my-app__fix-auth__2"
        );

        assert!(resolve("my-app/other-task/2").is_err());
        assert!(resolve("my-app").is_err());
        assert!(resolve("").is_err());
    }

    #[test]
    fn extract_reply_takes_everything_after_the_asked_question() {
        let pane = "\
> what owns token refresh?
  [cm-ask beef]

⏺ src/auth/refresh.ts — TokenRefresher.

╭──────────────────────────────╮
│ >                            │
╰──────────────────────────────╯
  ? for shortcuts";

        assert_eq!(
            extract_reply(pane, "beef", AgentKind::Claude).unwrap(),
            "⏺ src/auth/refresh.ts — TokenRefresher."
        );
        assert!(extract_reply(pane, "cafe", AgentKind::Claude).is_none());
    }

    #[test]
    fn extract_reply_falls_back_when_the_reply_quotes_the_token() {
        let pane = "\
> question
  [cm-ask beef]

⏺ I saw the marker [cm-ask beef] in your message.

╭───────╮
│ >     │
╰───────╯";

        assert_eq!(
            extract_reply(pane, "beef", AgentKind::Claude).unwrap(),
            "⏺ I saw the marker [cm-ask beef] in your message."
        );
    }

    #[test]
    fn trim_pane_drops_a_boxed_input_area_and_surrounding_blanks() {
        let pane = "\n\nanswer   \n\n╭───╮\n│ > │\n╰───╯\n? for shortcuts\n";
        assert_eq!(trim_pane(pane, AgentKind::Claude), "answer");
    }

    #[test]
    fn trim_pane_drops_a_rule_framed_input_area_and_status_lines() {
        let pane = "\
⏺ README.md

────────────────────────────────
❯
────────────────────────────────
  Ben@host try-cli-main Fable 5
  -- INSERT -- ⏵⏵ bypass permissions on
";
        assert_eq!(trim_pane(pane, AgentKind::Claude), "⏺ README.md");
    }

    #[test]
    fn trim_pane_codex_cuts_at_input_line_but_keeps_turn_rules() {
        // Codex separates turns with long ─ rules inside the transcript; only
        // the trailing `›` input line and the status line below it are chrome.
        let pane = "\
• Ran sleep 8 && echo done-sleeping
  └ done-sleeping
────────────────────────────────────────
• It finished.
› Ask Codex to do anything
  gpt-5.6-sol default · /some/dir
";
        assert_eq!(
            trim_pane(pane, AgentKind::Codex),
            "• Ran sleep 8 && echo done-sleeping\n  └ done-sleeping\n────────────────────────────────────────\n• It finished."
        );
    }

    #[test]
    fn extract_reply_works_on_codex_panes() {
        let pane = "\
› what is 2+2?
  [cm-ask beef]
• 4
› Ask Codex to do anything
  gpt-5.6-sol default · /some/dir";
        assert_eq!(
            extract_reply(pane, "beef", AgentKind::Codex).unwrap(),
            "• 4"
        );
    }

    #[test]
    fn trim_pane_pi_cuts_input_box_and_footer() {
        // Pi frames its input box with full-width ─ rules; the cwd line and
        // stats footer render below the bottom rule (pi 0.84.2).
        let pane = "\
 what is 2+2?
 The answer is 4.

────────────────────────────────────────

────────────────────────────────────────
/some/work/dir (main)
0.0%/128k (auto)                    (openrouter) openai/gpt-4o-mini
";
        assert_eq!(
            trim_pane(pane, AgentKind::Pi),
            "what is 2+2?\n The answer is 4."
        );
    }

    #[test]
    fn extract_reply_works_on_pi_panes() {
        let pane = "\
 what is 2+2?
 [cm-ask beef]
 The answer is 4.
────────────────────────────────────────

────────────────────────────────────────
/some/work/dir (main)
0.0%/128k (auto)                    (openrouter) openai/gpt-4o-mini";
        assert_eq!(
            extract_reply(pane, "beef", AgentKind::Pi).unwrap(),
            " The answer is 4."
        );
    }

    #[test]
    fn spinner_lines_match_claude_and_pi_styles() {
        assert!(is_spinner_line("✽ Gallivanting…"));
        assert!(is_spinner_line("⠏ Working..."));
        assert!(!is_spinner_line(
            "This is a longer prose sentence that trails off..."
        ));
    }
}
