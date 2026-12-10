use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{Context, Result};
use serde::de::Deserializer;
use serde::{Deserialize, Serialize, Serializer};

use crate::remote;

/// Serializes config / sessions.json reads-modify-writes across threads so
/// concurrent ops (e.g. two async session creations) don't clobber each other.
static IO_LOCK: Mutex<()> = Mutex::new(());

fn kb_quit() -> char {
    'q'
}
fn kb_move_up() -> char {
    'k'
}
fn kb_move_down() -> char {
    'j'
}
fn kb_toggle_collapse() -> char {
    ' '
}
fn kb_context_menu() -> char {
    'a'
}
fn kb_add_project() -> char {
    'p'
}

// Context menu action key defaults
fn cm_add_task() -> char {
    't'
}
fn cm_new_session() -> char {
    'n'
}
fn cm_new_session_no_worktree() -> char {
    'N'
}
fn cm_new_adhoc_session() -> char {
    'A'
}
fn cm_update() -> char {
    'u'
}
fn cm_push() -> char {
    'P'
}
fn cm_checkout() -> char {
    'b'
}
fn cm_open_pr() -> char {
    'o'
}
fn cm_open_linear() -> char {
    'l'
}
fn cm_delete() -> char {
    'd'
}
fn cm_merge() -> char {
    'm'
}
fn cm_copy_path() -> char {
    'y'
}
fn cm_set_base_branch() -> char {
    'B'
}
fn cm_archive() -> char {
    'A'
}

fn cm_review() -> char {
    'r'
}

fn cm_terminal() -> char {
    't'
}
fn cm_fetch_pull() -> char {
    'f'
}
fn cm_run() -> char {
    'x'
}
fn cm_add_task_from_ticket() -> char {
    'l'
}
fn cm_add_task_with_agent() -> char {
    'T'
}
fn cm_new_session_with_agent() -> char {
    'S'
}
fn kb_toggle_archive_view() -> char {
    'Z'
}
fn kb_search() -> char {
    '/'
}

fn kb_cycle_theme() -> char {
    't'
}
fn kb_move_task_up() -> char {
    'K'
}
fn kb_move_task_down() -> char {
    'J'
}
fn kb_add_remote_project() -> char {
    'P'
}
fn cm_group() -> char {
    'g'
}
fn cm_ungroup() -> char {
    'G'
}
fn cm_move_session() -> char {
    'M'
}
fn cm_remote_control() -> char {
    'R'
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Keybindings for context menu actions. All fields are single characters.
/// Configured under `[context_menu_keys]` in `~/.showrunner/keybindings.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextMenuKeyBindings {
    /// Add task to project (default: t)
    #[serde(default = "cm_add_task")]
    pub add_task: char,
    /// New session with worktree (default: n)
    #[serde(default = "cm_new_session")]
    pub new_session: char,
    /// New session without worktree (default: N)
    #[serde(default = "cm_new_session_no_worktree")]
    pub new_session_no_worktree: char,
    /// New adhoc session on project (default: A)
    #[serde(default = "cm_new_adhoc_session")]
    pub new_adhoc_session: char,
    /// Update branch (default: u)
    #[serde(default = "cm_update")]
    pub update: char,
    /// Push branch (default: P)
    #[serde(default = "cm_push")]
    pub push: char,
    /// Checkout branch (default: b)
    #[serde(default = "cm_checkout")]
    pub checkout: char,
    /// Open PR (default: o)
    #[serde(default = "cm_open_pr")]
    pub open_pr: char,
    /// Open the task's linked Linear ticket (default: l)
    #[serde(default = "cm_open_linear")]
    pub open_linear: char,
    /// Delete item (default: d)
    #[serde(default = "cm_delete")]
    pub delete: char,
    /// Merge session (default: m)
    #[serde(default = "cm_merge")]
    pub merge: char,
    /// Copy session worktree path to clipboard (default: y)
    #[serde(default = "cm_copy_path")]
    pub copy_path: char,
    /// Set task base branch (default: B)
    #[serde(default = "cm_set_base_branch")]
    pub set_base_branch: char,
    /// Archive / unarchive task (default: A)
    #[serde(default = "cm_archive")]
    pub archive: char,
    /// Review diff in the configured review tool (default: r)
    #[serde(default = "cm_review")]
    pub review: char,
    /// Open/attach a terminal in the session worktree (default: t)
    #[serde(default = "cm_terminal")]
    pub terminal: char,
    /// Fetch & pull all branches for a project (default: f)
    #[serde(default = "cm_fetch_pull")]
    pub fetch_pull: char,
    /// Run the project's configured run command (default: x)
    #[serde(default = "cm_run")]
    pub run: char,
    /// Add task from a Linear ticket (default: l)
    #[serde(default = "cm_add_task_from_ticket")]
    pub add_task_from_ticket: char,
    /// Add task, picking the agent harness first (default: T)
    #[serde(default = "cm_add_task_with_agent")]
    pub add_task_with_agent: char,
    /// New session, picking the agent harness first (default: S)
    #[serde(default = "cm_new_session_with_agent")]
    pub new_session_with_agent: char,
    /// Set a task's group, or rename a group (default: g)
    #[serde(default = "cm_group")]
    pub group: char,
    /// Dissolve a group (default: G)
    #[serde(default = "cm_ungroup")]
    pub ungroup: char,
    /// Move a session to the other machine (default: M)
    #[serde(default = "cm_move_session")]
    pub move_session: char,
    /// Toggle Remote Control on a Claude session (default: R)
    #[serde(default = "cm_remote_control")]
    pub remote_control: char,
}

impl Default for ContextMenuKeyBindings {
    fn default() -> Self {
        ContextMenuKeyBindings {
            add_task: cm_add_task(),
            new_session: cm_new_session(),
            new_session_no_worktree: cm_new_session_no_worktree(),
            new_adhoc_session: cm_new_adhoc_session(),
            update: cm_update(),
            push: cm_push(),
            checkout: cm_checkout(),
            open_pr: cm_open_pr(),
            open_linear: cm_open_linear(),
            delete: cm_delete(),
            merge: cm_merge(),
            copy_path: cm_copy_path(),
            set_base_branch: cm_set_base_branch(),
            archive: cm_archive(),
            review: cm_review(),
            terminal: cm_terminal(),
            fetch_pull: cm_fetch_pull(),
            run: cm_run(),
            add_task_from_ticket: cm_add_task_from_ticket(),
            add_task_with_agent: cm_add_task_with_agent(),
            new_session_with_agent: cm_new_session_with_agent(),
            group: cm_group(),
            ungroup: cm_ungroup(),
            move_session: cm_move_session(),
            remote_control: cm_remote_control(),
        }
    }
}

/// Keybindings for Normal mode. All fields are single characters.
/// Arrow keys, Enter, Esc, and Tab are not configurable.
/// Loaded from `~/.showrunner/keybindings.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyBindings {
    /// Quit the application (default: q)
    #[serde(default = "kb_quit")]
    pub quit: char,
    /// Move selection up (default: k)
    #[serde(default = "kb_move_up")]
    pub move_up: char,
    /// Move selection down (default: j)
    #[serde(default = "kb_move_down")]
    pub move_down: char,
    /// Toggle collapse of selected item (default: space)
    #[serde(default = "kb_toggle_collapse")]
    pub toggle_collapse: char,
    /// Open context menu (default: a)
    #[serde(default = "kb_context_menu")]
    pub context_menu: char,
    /// Add project from current directory (default: p)
    #[serde(default = "kb_add_project")]
    pub add_project: char,
    /// Toggle archived task view (default: Z)
    #[serde(default = "kb_toggle_archive_view")]
    pub toggle_archive_view: char,
    /// Filter tasks by substring (default: /)
    #[serde(default = "kb_search")]
    pub search: char,
    /// Cycle the color theme (default: t)
    #[serde(default = "kb_cycle_theme")]
    pub cycle_theme: char,
    /// Move the selected task or group up in the list (default: K)
    #[serde(default = "kb_move_task_up")]
    pub move_task_up: char,
    /// Move the selected task or group down in the list (default: J)
    #[serde(default = "kb_move_task_down")]
    pub move_task_down: char,
    /// Add one of the remote host's projects to this list (default: P)
    #[serde(default = "kb_add_remote_project")]
    pub add_remote_project: char,
    /// Context menu action keybindings
    #[serde(default)]
    pub context_menu_keys: ContextMenuKeyBindings,
}

impl Default for KeyBindings {
    fn default() -> Self {
        KeyBindings {
            quit: kb_quit(),
            move_up: kb_move_up(),
            move_down: kb_move_down(),
            toggle_collapse: kb_toggle_collapse(),
            context_menu: kb_context_menu(),
            add_project: kb_add_project(),
            toggle_archive_view: kb_toggle_archive_view(),
            search: kb_search(),
            cycle_theme: kb_cycle_theme(),
            move_task_up: kb_move_task_up(),
            move_task_down: kb_move_task_down(),
            add_remote_project: kb_add_remote_project(),
            context_menu_keys: ContextMenuKeyBindings::default(),
        }
    }
}

/// Path to the keybindings config file.
pub fn keybindings_path() -> PathBuf {
    base_dir().join("keybindings.toml")
}

impl KeyBindings {
    pub fn load() -> Self {
        let path = keybindings_path();
        if !path.exists() {
            return KeyBindings::default();
        }
        fs::read_to_string(&path)
            .ok()
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub name: String,
    pub branch: String,
    /// Base branch for `update` (rebase target) and diff stats.
    /// `None` means default to "main".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
    /// Archived: hidden from default view, sessions killed but worktrees/branches/context preserved.
    #[serde(default, skip_serializing_if = "is_false")]
    pub archived: bool,
    /// Manual group: tasks sharing a group name are listed together under a
    /// collapsible group header.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// URL of the Linear ticket this task works on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linear: Option<String>,
}

impl Task {
    /// Effective base branch for rebase/diff. Defaults to "main".
    pub fn base_branch(&self) -> &str {
        self.base_branch.as_deref().unwrap_or("main")
    }
}

/// Deserialize `setup_commands` from either a single string or an array of strings.
fn deserialize_setup_commands<'de, D>(deserializer: D) -> std::result::Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }

    Ok(match Option::<OneOrMany>::deserialize(deserializer)? {
        None => vec![],
        Some(OneOrMany::One(s)) => vec![s],
        Some(OneOrMany::Many(v)) => v,
    })
}

/// Serialize `setup_commands`: skip if empty, single string if one element, array otherwise.
fn serialize_setup_commands<S>(
    commands: &[String],
    serializer: S,
) -> std::result::Result<S::Ok, S::Error>
where
    S: Serializer,
{
    match commands.len() {
        0 => serializer.serialize_none(),
        1 => serializer.serialize_str(&commands[0]),
        _ => {
            use serde::ser::SerializeSeq;
            let mut seq = serializer.serialize_seq(Some(commands.len()))?;
            for cmd in commands {
                seq.serialize_element(cmd)?;
            }
            seq.end()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub tasks: Vec<Task>,
    /// File patterns to copy into new worktrees (e.g. [".env", "build/"])
    #[serde(default)]
    pub copy_patterns: Vec<String>,
    /// Commands to run in the worktree after creation (e.g. "./gradlew configureGitHooks")
    /// Accepts a single string or an array of strings in the config.
    #[serde(
        default,
        deserialize_with = "deserialize_setup_commands",
        serialize_with = "serialize_setup_commands"
    )]
    pub setup_commands: Vec<String>,
    /// Command run by the "Run" action (e.g. "npm run dev"). Prompted for and
    /// saved on first use; executed in a dedicated terminal in the selected
    /// item's working directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_command: Option<String>,
    /// Manual group: projects sharing a group name are listed together under
    /// a collapsible group header.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

impl Project {
    /// Tasks chained by `base_branch` → `branch` links form a stack, the same
    /// relationship GitHub's stacked PRs use (each PR's base is the previous
    /// branch). Groups tasks by their chain's root branch; the value holds
    /// each member's branch and 1-based depth. Lone tasks form 1-chains.
    fn stack_chains(&self) -> HashMap<&str, Vec<(&str, usize)>> {
        let by_branch: HashMap<&str, &Task> =
            self.tasks.iter().map(|t| (t.branch.as_str(), t)).collect();

        // Walk each task up its parent links to find its depth and chain root.
        let mut chains: HashMap<&str, Vec<(&str, usize)>> = HashMap::new();
        for task in &self.tasks {
            let mut current = task;
            let mut depth = 1;
            let mut visited = vec![task.branch.as_str()];
            while let Some(parent) = by_branch
                .get(current.base_branch())
                .filter(|p| !visited.contains(&p.branch.as_str()))
            {
                visited.push(parent.branch.as_str());
                depth += 1;
                current = parent;
            }
            chains
                .entry(current.branch.as_str())
                .or_default()
                .push((task.branch.as_str(), depth));
        }
        chains
    }

    /// Each stacked task's 1-based depth and its chain's length, keyed by task
    /// branch; tasks not part of a chain of ≥2 are absent. A forked chain
    /// counts its longest path as the length.
    pub fn stack_positions(&self) -> HashMap<String, (usize, usize)> {
        self.stack_chains()
            .into_values()
            .filter(|members| members.len() >= 2)
            .flat_map(|members| {
                let total = members.iter().map(|(_, d)| *d).max().unwrap_or(1);
                members
                    .into_iter()
                    .map(move |(branch, depth)| (branch.to_string(), (depth, total)))
            })
            .collect()
    }

    /// Display structure of the task list. Each block is either a group (all
    /// its members) or one ungrouped stack chain / lone task, sitting where
    /// its first member appears in config order. Within a block, chains list
    /// their members root first; a chain spanning several groups is split per
    /// group. Values are indices into `tasks`.
    fn display_blocks(&self) -> Vec<DisplayBlock> {
        let index_of: HashMap<&str, usize> = self
            .tasks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.branch.as_str(), i))
            .collect();
        let mut chain_of: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
        for members in self.stack_chains().into_values() {
            let members: Vec<(usize, usize)> = members
                .into_iter()
                .map(|(branch, depth)| (depth, index_of[branch]))
                .collect();
            for (_, idx) in &members {
                chain_of.insert(*idx, members.clone());
            }
        }

        let mut emitted = vec![false; self.tasks.len()];
        let mut blocks: Vec<DisplayBlock> = Vec::new();
        let mut group_block: HashMap<&str, usize> = HashMap::new();
        for (i, task) in self.tasks.iter().enumerate() {
            if emitted[i] {
                continue;
            }
            let mut chain: Vec<(usize, usize)> = chain_of[&i]
                .iter()
                .copied()
                .filter(|(_, idx)| self.tasks[*idx].group == task.group)
                .collect();
            chain.sort();
            let chain: Vec<usize> = chain.into_iter().map(|(_, idx)| idx).collect();
            for idx in &chain {
                emitted[*idx] = true;
            }
            match &task.group {
                Some(group) => match group_block.get(group.as_str()) {
                    Some(&b) => blocks[b].chains.push(chain),
                    None => {
                        group_block.insert(group, blocks.len());
                        blocks.push(DisplayBlock {
                            group: Some(group.clone()),
                            chains: vec![chain],
                        });
                    }
                },
                None => blocks.push(DisplayBlock {
                    group: None,
                    chains: vec![chain],
                }),
            }
        }
        blocks
    }

    /// Tasks in display order: group members together, stack members together
    /// (root first), everything else in config order. See `display_blocks`.
    pub fn tasks_ordered(&self) -> Vec<&Task> {
        self.display_blocks()
            .iter()
            .flat_map(|b| b.chains.iter().flatten())
            .map(|&i| &self.tasks[i])
            .collect()
    }

    fn reorder_tasks(&mut self, blocks: &[DisplayBlock]) {
        let mut slots: Vec<Option<Task>> = std::mem::take(&mut self.tasks)
            .into_iter()
            .map(Some)
            .collect();
        self.tasks = blocks
            .iter()
            .flat_map(|b| b.chains.iter().flatten())
            .map(|&i| slots[i].take().expect("every task appears once"))
            .collect();
    }

    /// Move a task one step up or down in display order, past neighbours
    /// hidden in the other (archived/active) view. A grouped task moves within
    /// its group; an ungrouped one moves past whole groups. Stack chains move
    /// as a unit. Returns false when nothing changed.
    pub fn move_task(&mut self, task_name: &str, up: bool) -> bool {
        let Some(idx) = self.tasks.iter().position(|t| t.name == task_name) else {
            return false;
        };
        let archived = self.tasks[idx].archived;
        let mut blocks = self.display_blocks();
        let Some(bi) = blocks
            .iter()
            .position(|b| b.chains.iter().any(|c| c.contains(&idx)))
        else {
            return false;
        };
        let moved = if blocks[bi].group.is_some() {
            let chains = &mut blocks[bi].chains;
            let ci = chains.iter().position(|c| c.contains(&idx)).unwrap();
            move_element(chains, ci, up, |c| {
                c.iter().any(|&i| self.tasks[i].archived == archived)
            })
        } else {
            move_element(&mut blocks, bi, up, |b| {
                b.has_task_with_archived(&self.tasks, archived)
            })
        };
        if moved {
            self.reorder_tasks(&blocks);
        }
        moved
    }

    /// Move a whole group one step up or down among the top-level blocks
    /// visible in the given (archived/active) view. Returns false when nothing
    /// changed.
    pub fn move_group(&mut self, group: &str, up: bool, archived: bool) -> bool {
        let mut blocks = self.display_blocks();
        let Some(bi) = blocks
            .iter()
            .position(|b| b.group.as_deref() == Some(group))
        else {
            return false;
        };
        let moved = move_element(&mut blocks, bi, up, |b| {
            b.has_task_with_archived(&self.tasks, archived)
        });
        if moved {
            self.reorder_tasks(&blocks);
        }
        moved
    }
}

struct DisplayBlock {
    group: Option<String>,
    chains: Vec<Vec<usize>>,
}

impl DisplayBlock {
    fn has_task_with_archived(&self, tasks: &[Task], archived: bool) -> bool {
        self.chains
            .iter()
            .flatten()
            .any(|&i| tasks[i].archived == archived)
    }
}

/// Move `items[i]` past the nearest neighbour in the given direction that
/// satisfies `visible`, skipping the ones that don't. Returns false when there
/// is no such neighbour.
fn move_element<T>(items: &mut Vec<T>, i: usize, up: bool, visible: impl Fn(&T) -> bool) -> bool {
    let target = if up {
        (0..i).rev().find(|&j| visible(&items[j]))
    } else {
        (i + 1..items.len()).find(|&j| visible(&items[j]))
    };
    let Some(j) = target else {
        return false;
    };
    let item = items.remove(i);
    items.insert(j, item);
    true
}

/// Normalized group name: trimmed, `None` when empty.
pub fn normalize_group(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Resolve a Linear ticket reference — an issue URL, or a bare id such as
/// `ENG-123` (needs `workspace`) — to the issue URL.
pub fn linear_ticket_url(reference: &str, workspace: Option<&str>) -> Result<String> {
    let reference = reference.trim();
    if reference.starts_with("https://linear.app/") {
        return Ok(reference.trim_end_matches('/').to_string());
    }
    let is_ticket_id = reference.split_once('-').is_some_and(|(team, number)| {
        team.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && team.chars().all(|c| c.is_ascii_alphanumeric())
            && !number.is_empty()
            && number.chars().all(|c| c.is_ascii_digit())
    });
    if !is_ticket_id {
        anyhow::bail!(
            "'{reference}' is neither a Linear issue URL (https://linear.app/…) nor a ticket id like ENG-123"
        );
    }
    let workspace = workspace.map(str::trim).filter(|w| !w.is_empty()).ok_or_else(|| {
        anyhow::anyhow!(
            "linking a bare ticket id needs `linear_workspace = \"<slug>\"` in config.toml; pass the issue URL instead"
        )
    })?;
    Ok(format!(
        "https://linear.app/{workspace}/issue/{}",
        reference.to_ascii_uppercase()
    ))
}

/// The ticket id (`ENG-123`) in a Linear issue URL.
pub fn linear_ticket_id(url: &str) -> Option<&str> {
    let (_, rest) = url.split_once("/issue/")?;
    rest.split('/').next().filter(|id| !id.is_empty())
}

/// The workspace slug (`acme`) in a Linear issue URL.
pub fn linear_workspace(url: &str) -> Option<&str> {
    let (_, rest) = url.split_once("linear.app/")?;
    rest.split('/').next().filter(|slug| !slug.is_empty())
}

/// Which diff review tool the review action launches.
///
/// - `Hunk` (default) — a terminal diff viewer ([modem-dev/hunk]) run in the
///   foreground, suspending the TUI for the duration of the review.
/// - `Difit` — a browser-based diff viewer run in the background; any comments
///   left on exit are forwarded to the agent session.
///
/// [modem-dev/hunk]: https://github.com/modem-dev/hunk
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReviewTool {
    #[default]
    Hunk,
    Difit,
}

fn default_agent_id() -> String {
    crate::agent::AgentKind::default().id().to_string()
}

fn default_remote_bin() -> String {
    "showrunner".to_string()
}

/// A second machine running showrunner, reachable over ssh. Refs prefixed with
/// `<name>:` are proxied to the `showrunner` binary installed there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remote {
    /// Prefix used to address the remote in refs (e.g. `ec2` → `ec2:myapp/task/2`).
    pub name: String,
    /// ssh destination: `user@host` or a `~/.ssh/config` alias.
    pub ssh: String,
    /// Path of the showrunner binary on the remote. Non-interactive ssh shells
    /// often lack the interactive PATH, so an absolute path is usually needed.
    #[serde(default = "default_remote_bin")]
    pub bin: String,
    /// How sessions on the remote address this machine (`<local_name>:<ref>`).
    /// Defaults to this machine's hostname.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_name: Option<String>,
    /// Shell command run here once when the link starts (e.g. starting a
    /// stopped cloud instance).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_command: Option<String>,
}

/// Something run on a schedule (`showrunner routine`): a shell command, or
/// a prompt started in a new adhoc session of `project` each time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Routine {
    pub name: String,
    /// `every 5m`, `daily 09:00`, … (see `routines::Schedule`).
    pub schedule: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// The agent a prompt runs in (default: `default_agent`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub paused: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Config {
    /// Diff review tool launched by the review action (default: hunk).
    /// Declared first so it serializes before the `[[projects]]` tables (a
    /// scalar emitted after a table would be invalid TOML).
    #[serde(default)]
    pub review_tool: ReviewTool,
    /// Agent harness new sessions run by default ("claude", "codex" or "pi");
    /// overridable per creation with `--agent`. Scalar, so also declared
    /// before `projects`.
    #[serde(default = "default_agent_id")]
    pub default_agent: String,
    /// Optional remote host whose sessions are addressed as `<name>:<ref>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<Remote>,
    /// Linear workspace slug (`linear.app/<slug>/…`), letting a bare ticket id
    /// like `ENG-123` be linked to a task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linear_workspace: Option<String>,
    /// macOS notifications when a session starts needing you (default: on).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notifications: Option<bool>,
    /// Names this machine in Remote Control session names. Defaults to the
    /// hostname.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_name: Option<String>,
    #[serde(default)]
    pub projects: Vec<Project>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub routines: Vec<Routine>,
    /// Startup skills/commands to run before the initial prompt (e.g. ["/prime", "/caveman ultra"])
    #[serde(
        default,
        deserialize_with = "deserialize_setup_commands",
        serialize_with = "serialize_setup_commands"
    )]
    pub startup_skills: Vec<String>,
}

/// Root directory for all showrunner data: `~/.showrunner`, or
/// `$SHOWRUNNER_HOME` (a separate setup, e.g. for testing).
pub fn base_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("SHOWRUNNER_HOME") {
        return PathBuf::from(dir);
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("~"))
        .join(".showrunner")
}

/// The pre-rename data dir (~/.claude-manager).
fn legacy_base_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("~"))
        .join(".claude-manager")
}

/// One-time migration of the data dir from ~/.claude-manager to ~/.showrunner,
/// run at startup before anything touches `base_dir()`. Renames the directory,
/// then heals what stored absolute paths into the old location: the git
/// back-pointers of the worktrees living inside it. A no-op when there is
/// nothing to migrate or the new dir already exists.
pub fn migrate_legacy_base_dir() {
    if std::env::var_os("SHOWRUNNER_HOME").is_some() {
        return;
    }
    let old = legacy_base_dir();
    let new = base_dir();
    if new.exists() || !old.exists() || fs::rename(&old, &new).is_err() {
        return;
    }

    // Heal git worktree links: each worktree's .git file points at
    // <main-repo>/.git/worktrees/<id> (unaffected by the move), but the
    // back-pointer stored there still holds the old worktree path.
    let worktrees = new.join("worktrees");
    if let Ok(projects) = fs::read_dir(&worktrees) {
        for wt in projects
            .flatten()
            .filter(|p| p.path().is_dir())
            .filter_map(|p| fs::read_dir(p.path()).ok())
            .flatten()
            .flatten()
            .filter(|wt| wt.path().is_dir())
        {
            let gitfile = fs::read_to_string(wt.path().join(".git")).unwrap_or_default();
            if let Some(main_repo) = main_repo_from_gitdir(gitfile.trim()) {
                let _ = std::process::Command::new("git")
                    .arg("-C")
                    .arg(main_repo)
                    .arg("worktree")
                    .arg("repair")
                    .arg(wt.path())
                    .output();
            }
        }
    }
}

/// Extract the main repo path from a worktree `.git` file's
/// `gitdir: <main>/.git/worktrees/<id>` line.
fn main_repo_from_gitdir(gitfile: &str) -> Option<PathBuf> {
    let gitdir = gitfile.strip_prefix("gitdir: ")?.trim();
    let (main_git, _) = gitdir.split_once("/.git/worktrees/")?;
    Some(PathBuf::from(main_git))
}

/// Path to the persisted UI theme name.
pub fn theme_path() -> PathBuf {
    base_dir().join("theme")
}

/// Load the persisted theme name, if any.
pub fn load_theme() -> Option<String> {
    fs::read_to_string(theme_path())
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Persist the selected theme name.
pub fn save_theme(name: &str) {
    let _ = fs::write(theme_path(), name);
}

/// Directory holding cached per-task files (pr_url.txt) for a project/branch.
pub fn task_dir(project_name: &str, branch: &str) -> PathBuf {
    base_dir()
        .join("tasks")
        .join(crate::session::sanitize(project_name))
        .join(crate::session::sanitize(branch))
}

/// Path to the cached PR URL file for a given project/branch.
pub fn pr_url_path(project_name: &str, branch: &str) -> PathBuf {
    task_dir(project_name, branch).join("pr_url.txt")
}

/// Path to the cached workflow state of the task's Linear ticket.
pub fn linear_cache_path(project_name: &str, branch: &str) -> PathBuf {
    task_dir(project_name, branch).join("linear.json")
}

/// Path to the cached PR details (`list --stats` serves these to other hosts
/// without a `gh` call per listing).
pub fn pr_cache_path(project_name: &str, branch: &str) -> PathBuf {
    task_dir(project_name, branch).join("pr.json")
}

/// Metadata needed to recreate a session after its terminal is gone.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    pub project_name: String,
    pub project_path: String,
    pub task_name: String,
    pub task_branch: String,
    pub session_name: String,
    pub use_worktree: bool,
    /// Session belongs to an archived task. Skipped during startup recreation.
    #[serde(default, skip_serializing_if = "is_false")]
    pub archived: bool,
    /// Agent harness running in the session. Records from before agents were
    /// tracked default to "claude".
    #[serde(default = "default_agent_id")]
    pub agent: String,
    /// Claude session reachable via Remote Control; kept on recreation.
    #[serde(default, skip_serializing_if = "is_false")]
    pub remote_control: bool,
    /// Claude conversation id (`--session-id`), so recreation resumes this
    /// session's conversation rather than the latest one in its directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_session_id: Option<String>,
}

impl SessionRecord {
    /// Whether the record is one of this task's sessions. Records keep names
    /// as they were given, so compare them sanitized, as session names are.
    pub fn belongs_to(&self, project: &str, task: &str) -> bool {
        use crate::session::sanitize;
        sanitize(&self.project_name) == sanitize(project)
            && sanitize(&self.task_name) == sanitize(task)
    }

    pub fn agent_kind(&self) -> crate::agent::AgentKind {
        crate::agent::AgentKind::from_id(&self.agent).unwrap_or_default()
    }
}

/// Path to the persisted sessions file.
pub fn sessions_path() -> PathBuf {
    base_dir().join("sessions.json")
}

/// Load all saved session records, keyed by session name.
pub fn load_sessions() -> HashMap<String, SessionRecord> {
    let path = sessions_path();
    fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Save all session records to disk.
fn save_sessions(sessions: &HashMap<String, SessionRecord>) -> Result<()> {
    let path = sessions_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let content = serde_json::to_string_pretty(sessions)?;
    fs::write(&path, content).context("Failed to write sessions file")
}

/// Add a session record and persist.
pub fn add_session_record(cm_name: &str, record: SessionRecord) {
    let _g = IO_LOCK.lock().unwrap();
    let mut sessions = load_sessions();
    sessions.insert(cm_name.to_string(), record);
    let _ = save_sessions(&sessions);
}

/// Remove a session record by session name and persist.
pub fn remove_session_record(cm_name: &str) {
    let _g = IO_LOCK.lock().unwrap();
    let mut sessions = load_sessions();
    if sessions.remove(cm_name).is_some() {
        let _ = save_sessions(&sessions);
    }
}

/// Set a session record's Remote Control flag and persist.
pub fn set_session_record_remote_control(cm_name: &str, on: bool) {
    let _g = IO_LOCK.lock().unwrap();
    let mut sessions = load_sessions();
    if let Some(record) = sessions.get_mut(cm_name) {
        record.remote_control = on;
        let _ = save_sessions(&sessions);
    }
}

/// Set the Claude conversation a session record resumes and persist.
pub fn set_session_record_claude_session_id(cm_name: &str, id: &str) -> bool {
    let _g = IO_LOCK.lock().unwrap();
    let mut sessions = load_sessions();
    let Some(record) = sessions.get_mut(cm_name) else {
        return false;
    };
    if record.claude_session_id.as_deref() != Some(id) {
        record.claude_session_id = Some(id.to_string());
        let _ = save_sessions(&sessions);
    }
    true
}

/// Remove all session records matching a project+task and persist.
pub fn remove_task_session_records(project_name: &str, task_name: &str) {
    let _g = IO_LOCK.lock().unwrap();
    let mut sessions = load_sessions();
    let before = sessions.len();
    sessions.retain(|_, r| !(r.project_name == project_name && r.task_name == task_name));
    if sessions.len() < before {
        let _ = save_sessions(&sessions);
    }
}

/// Mark all session records for a project+task as archived (or not) and persist.
/// Returns true if any record was updated.
pub fn set_task_session_records_archived(
    project_name: &str,
    task_name: &str,
    archived: bool,
) -> bool {
    let _g = IO_LOCK.lock().unwrap();
    let mut sessions = load_sessions();
    let mut changed = false;
    for record in sessions.values_mut() {
        if record.project_name == project_name
            && record.task_name == task_name
            && record.archived != archived
        {
            record.archived = archived;
            changed = true;
        }
    }
    if changed {
        let _ = save_sessions(&sessions);
    }
    changed
}

/// Remove all session records matching a project and persist.
pub fn remove_project_session_records(project_name: &str) {
    let _g = IO_LOCK.lock().unwrap();
    let mut sessions = load_sessions();
    let before = sessions.len();
    sessions.retain(|_, r| r.project_name != project_name);
    if sessions.len() < before {
        let _ = save_sessions(&sessions);
    }
}

impl Config {
    pub fn config_path() -> PathBuf {
        base_dir().join("config.toml")
    }

    pub fn load() -> Result<Self> {
        let path = Self::config_path();
        if !path.exists() {
            return Ok(Config::default());
        }
        let content = fs::read_to_string(&path).context("Failed to read config file")?;
        toml::from_str(&content).context("Failed to parse config file")
    }

    /// Reload the full config from disk, discarding unsaved in-memory state.
    ///
    /// Call this immediately before a mutate-then-save so the mutation is
    /// applied on top of the latest on-disk state. A full reload preserves both
    /// externally-edited fields (e.g. `startup_skills`) AND project/task changes
    /// written concurrently by background ops — for example a task added by
    /// `Config::modify` while a long-running `create_session` is still finishing.
    /// A partial reload would silently drop those concurrent additions on the
    /// next save.
    pub fn reload(&mut self) {
        if let Ok(disk) = Self::load() {
            *self = disk;
        }
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).context("Failed to create config directory")?;
        }
        let content = toml::to_string_pretty(self).context("Failed to serialize config")?;
        fs::write(&path, content).context("Failed to write config file")
    }

    /// Atomic load-modify-save under the global IO lock. Use from background
    /// threads when multiple ops may mutate the config concurrently.
    pub fn modify<F>(f: F) -> Result<Self>
    where
        F: FnOnce(&mut Self),
    {
        let _g = IO_LOCK.lock().unwrap();
        let mut config = Self::load()?;
        f(&mut config);
        config.save()?;
        Ok(config)
    }

    pub fn add_project(&mut self, name: String, path: String) {
        if !self.projects.iter().any(|p| p.path == path) {
            self.projects.push(Project {
                name,
                path,
                tasks: vec![],
                copy_patterns: vec![],
                setup_commands: vec![],
                run_command: None,
                group: None,
            });
        }
    }

    /// Projects on a host are listed here too (as `host:path`) and may share a
    /// local project's name: a name here means the local one.
    pub fn local_project(&self, name: &str) -> Option<&Project> {
        self.projects
            .iter()
            .find(|p| p.name == name && remote::host_of_path(&p.path).is_none())
    }

    pub fn local_project_mut(&mut self, name: &str) -> Option<&mut Project> {
        self.projects
            .iter_mut()
            .find(|p| p.name == name && remote::host_of_path(&p.path).is_none())
    }

    pub fn has_project_at(&self, path: &str) -> bool {
        self.projects.iter().any(|p| p.path == path)
    }

    pub fn add_task(&mut self, project_name: &str, task_name: String, branch: String) -> bool {
        if let Some(project) = self.local_project_mut(project_name) {
            if !project.tasks.iter().any(|t| t.name == task_name) {
                project.tasks.push(Task {
                    name: task_name,
                    branch,
                    base_branch: None,
                    archived: false,
                    group: None,
                    linear: None,
                });
                return true;
            }
        }
        false
    }

    pub fn remove_task(&mut self, project_name: &str, task_name: &str) -> bool {
        if let Some(project) = self.local_project_mut(project_name) {
            let before = project.tasks.len();
            project.tasks.retain(|t| t.name != task_name);
            return project.tasks.len() < before;
        }
        false
    }

    /// Set the base branch for a task. Pass `None` to reset to the default ("main").
    pub fn set_task_base_branch(
        &mut self,
        project_name: &str,
        task_name: &str,
        base_branch: Option<String>,
    ) -> bool {
        if let Some(project) = self.local_project_mut(project_name) {
            if let Some(task) = project.tasks.iter_mut().find(|t| t.name == task_name) {
                task.base_branch = base_branch
                    .map(|b| b.trim().to_string())
                    .filter(|b| !b.is_empty() && b != "main");
                return true;
            }
        }
        false
    }

    /// Put a task into a group (`None` removes it from its group).
    pub fn set_task_group(&mut self, project_name: &str, task_name: &str, group: Option<String>) {
        if let Some(task) = self
            .local_project_mut(project_name)
            .and_then(|p| p.tasks.iter_mut().find(|t| t.name == task_name))
        {
            task.group = group.as_deref().and_then(normalize_group);
        }
    }

    pub fn set_task_linear(&mut self, project_name: &str, task_name: &str, url: Option<String>) {
        if let Some(task) = self
            .local_project_mut(project_name)
            .and_then(|p| p.tasks.iter_mut().find(|t| t.name == task_name))
        {
            task.linear = url;
        }
    }

    /// Rename a group across its members; `None` dissolves it.
    pub fn rename_group(&mut self, project_name: &str, group: &str, new_name: Option<String>) {
        let new_name = new_name.as_deref().and_then(normalize_group);
        if let Some(project) = self.local_project_mut(project_name) {
            for task in project
                .tasks
                .iter_mut()
                .filter(|t| t.group.as_deref() == Some(group))
            {
                task.group = new_name.clone();
            }
        }
    }

    /// The configured run command for a project, trimmed; `None` if unset/empty.
    pub fn project_run_command(&self, project_name: &str) -> Option<&str> {
        self.local_project(project_name)
            .and_then(|p| p.run_command.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// Set (or clear, when empty) the run command for a project. Returns true if
    /// the project was found.
    pub fn set_project_run_command(&mut self, project_name: &str, command: String) -> bool {
        if let Some(project) = self.local_project_mut(project_name) {
            let trimmed = command.trim();
            project.run_command = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            };
            return true;
        }
        false
    }

    /// Set the archived flag for a task. Returns true if the task was found.
    pub fn set_task_archived(
        &mut self,
        project_name: &str,
        task_name: &str,
        archived: bool,
    ) -> bool {
        if let Some(project) = self.local_project_mut(project_name) {
            if let Some(task) = project.tasks.iter_mut().find(|t| t.name == task_name) {
                task.archived = archived;
                return true;
            }
        }
        false
    }

    #[allow(dead_code)]
    pub fn find_task(&self, project_name: &str, task_name: &str) -> Option<&Task> {
        self.local_project(project_name)?
            .tasks
            .iter()
            .find(|t| t.name == task_name)
    }

    /// Find a task by its branch within the project identified by path.
    /// Unlike [`find_task`], this keys on `project_path` + `branch` — use it when
    /// reconciling persisted session records (whose name fields may be stale).
    pub fn find_task_by_branch(&self, project_path: &str, branch: &str) -> Option<&Task> {
        self.projects
            .iter()
            .find(|p| p.path == project_path)?
            .tasks
            .iter()
            .find(|t| t.branch == branch)
    }

    /// Whether a project with the given path still exists in the config.
    pub fn project_exists(&self, project_path: &str) -> bool {
        self.projects.iter().any(|p| p.path == project_path)
    }

    pub fn remove_project(&mut self, path: &str) {
        self.projects.retain(|p| p.path != path);
    }

    /// Project indices in display order, as blocks: a group's members
    /// gathered at its first member's slot, each ungrouped project a block of
    /// its own.
    fn project_blocks(&self) -> Vec<Vec<usize>> {
        let mut blocks: Vec<Vec<usize>> = Vec::new();
        let mut group_block: HashMap<&str, usize> = HashMap::new();
        for (i, project) in self.projects.iter().enumerate() {
            match project.group.as_deref() {
                Some(group) => match group_block.get(group) {
                    Some(&b) => blocks[b].push(i),
                    None => {
                        group_block.insert(group, blocks.len());
                        blocks.push(vec![i]);
                    }
                },
                None => blocks.push(vec![i]),
            }
        }
        blocks
    }

    /// Projects in display order: group members together, the rest in config
    /// order.
    pub fn projects_ordered(&self) -> Vec<&Project> {
        self.project_blocks()
            .into_iter()
            .flatten()
            .map(|i| &self.projects[i])
            .collect()
    }

    fn reorder_projects(&mut self, blocks: &[Vec<usize>]) {
        let mut slots: Vec<Option<Project>> = std::mem::take(&mut self.projects)
            .into_iter()
            .map(Some)
            .collect();
        self.projects = blocks
            .iter()
            .flatten()
            .map(|&i| slots[i].take().expect("every project appears once"))
            .collect();
    }

    /// Move the project at `path` one step up or down in display order. A
    /// grouped project moves within its group; an ungrouped one moves past
    /// whole groups. Local and remote projects can be interleaved as the user
    /// likes.
    pub fn move_project(&mut self, path: &str, up: bool) -> bool {
        let Some(idx) = self.projects.iter().position(|p| p.path == path) else {
            return false;
        };
        let mut blocks = self.project_blocks();
        let bi = blocks
            .iter()
            .position(|b| b.contains(&idx))
            .expect("every project is in a block");
        let moved = if self.projects[idx].group.is_some() {
            let block = &mut blocks[bi];
            let i = block.iter().position(|&x| x == idx).unwrap();
            move_element(block, i, up, |_| true)
        } else {
            move_element(&mut blocks, bi, up, |_| true)
        };
        if moved {
            self.reorder_projects(&blocks);
        }
        moved
    }

    /// Move a whole project group one step up or down.
    pub fn move_project_group(&mut self, group: &str, up: bool) -> bool {
        let mut blocks = self.project_blocks();
        let Some(bi) = blocks
            .iter()
            .position(|b| self.projects[b[0]].group.as_deref() == Some(group))
        else {
            return false;
        };
        let moved = move_element(&mut blocks, bi, up, |_| true);
        if moved {
            self.reorder_projects(&blocks);
        }
        moved
    }

    /// Put a project into a group (`None` removes it from its group).
    pub fn set_project_group(&mut self, project_name: &str, group: Option<String>) {
        if let Some(project) = self.local_project_mut(project_name) {
            project.group = group.as_deref().and_then(normalize_group);
        }
    }

    /// Rename a project group across its members; `None` dissolves it.
    pub fn rename_project_group(&mut self, group: &str, new_name: Option<String>) {
        let new_name = new_name.as_deref().and_then(normalize_group);
        for project in self
            .projects
            .iter_mut()
            .filter(|p| p.group.as_deref() == Some(group))
        {
            project.group = new_name.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_config() -> Config {
        Config::default()
    }

    fn task(name: &str, branch: &str, base: Option<&str>) -> Task {
        Task {
            name: name.into(),
            branch: branch.into(),
            base_branch: base.map(str::to_string),
            archived: false,
            group: None,
            linear: None,
        }
    }

    fn project_with_tasks(tasks: Vec<Task>) -> Project {
        Project {
            name: "App".into(),
            path: "/tmp/app".into(),
            tasks,
            copy_patterns: vec![],
            setup_commands: vec![],
            run_command: None,
            group: None,
        }
    }

    #[test]
    fn stack_positions_numbers_a_base_branch_chain() {
        let project = project_with_tasks(vec![
            task("api", "feat/api", None),
            task("cleanup", "feat/cleanup", Some("feat/api")),
            task("tests", "feat/tests", Some("feat/cleanup")),
            task("unrelated", "fix/typo", None),
        ]);

        let stacks = project.stack_positions();
        assert_eq!(stacks.get("feat/api"), Some(&(1, 3)));
        assert_eq!(stacks.get("feat/cleanup"), Some(&(2, 3)));
        assert_eq!(stacks.get("feat/tests"), Some(&(3, 3)));
        assert_eq!(stacks.get("fix/typo"), None);
    }

    #[test]
    fn stack_positions_ignores_lone_tasks_and_non_task_bases() {
        let project = project_with_tasks(vec![
            task("a", "feat/a", None),
            task("b", "feat/b", Some("develop")),
        ]);
        assert!(project.stack_positions().is_empty());
    }

    #[test]
    fn tasks_ordered_groups_chain_members_at_the_first_members_slot() {
        let project = project_with_tasks(vec![
            task("api", "feat/api", None),
            task("other", "fix/typo", None),
            task("tests", "feat/tests", Some("feat/cleanup")),
            task("last", "chore/last", None),
            task("cleanup", "feat/cleanup", Some("feat/api")),
        ]);

        let order: Vec<&str> = project
            .tasks_ordered()
            .iter()
            .map(|t| t.name.as_str())
            .collect();
        // The chain surfaces where "api" (its first member in config order)
        // sits, sorted root-first; the rest keep config order.
        assert_eq!(order, vec!["api", "cleanup", "tests", "other", "last"]);
    }

    #[test]
    fn tasks_ordered_keeps_config_order_without_stacks() {
        let project = project_with_tasks(vec![
            task("a", "feat/a", None),
            task("b", "feat/b", Some("develop")),
            task("c", "feat/c", None),
        ]);

        let order: Vec<&str> = project
            .tasks_ordered()
            .iter()
            .map(|t| t.name.as_str())
            .collect();
        assert_eq!(order, vec!["a", "b", "c"]);
    }

    #[test]
    fn tasks_ordered_places_a_chain_at_a_child_seen_before_its_root() {
        let project = project_with_tasks(vec![
            task("tests", "feat/tests", Some("feat/api")),
            task("other", "fix/typo", None),
            task("api", "feat/api", None),
        ]);

        let order: Vec<&str> = project
            .tasks_ordered()
            .iter()
            .map(|t| t.name.as_str())
            .collect();
        // "tests" is seen first, so its whole chain (root first) lands there.
        assert_eq!(order, vec!["api", "tests", "other"]);
    }

    fn grouped(mut t: Task, group: &str) -> Task {
        t.group = Some(group.into());
        t
    }

    fn names(project: &Project) -> Vec<&str> {
        project
            .tasks_ordered()
            .iter()
            .map(|t| t.name.as_str())
            .collect()
    }

    #[test]
    fn tasks_ordered_gathers_group_members_at_the_first_members_slot() {
        let project = project_with_tasks(vec![
            grouped(task("a", "feat/a", None), "auth"),
            task("b", "feat/b", None),
            grouped(task("c", "feat/c", None), "auth"),
            task("d", "feat/d", None),
        ]);
        assert_eq!(names(&project), vec!["a", "c", "b", "d"]);
    }

    #[test]
    fn tasks_ordered_splits_a_chain_spanning_groups() {
        let project = project_with_tasks(vec![
            task("root", "feat/root", None),
            task("other", "fix/other", None),
            grouped(task("child", "feat/child", Some("feat/root")), "g"),
        ]);
        assert_eq!(names(&project), vec!["root", "other", "child"]);
    }

    #[test]
    fn move_task_swaps_with_its_neighbour() {
        let mut project = project_with_tasks(vec![
            task("a", "feat/a", None),
            task("b", "feat/b", None),
            task("c", "feat/c", None),
        ]);
        assert!(project.move_task("c", true));
        assert_eq!(names(&project), vec!["a", "c", "b"]);
        assert!(project.move_task("a", false));
        assert_eq!(names(&project), vec!["c", "a", "b"]);
        assert!(!project.move_task("c", true));
        assert!(!project.move_task("b", false));
    }

    #[test]
    fn move_task_jumps_over_whole_groups_and_chains() {
        let mut project = project_with_tasks(vec![
            task("solo", "feat/solo", None),
            grouped(task("g1", "feat/g1", None), "g"),
            grouped(task("g2", "feat/g2", None), "g"),
            task("root", "feat/root", None),
            task("child", "feat/child", Some("feat/root")),
        ]);
        assert!(project.move_task("solo", false));
        assert_eq!(names(&project), vec!["g1", "g2", "solo", "root", "child"]);
        assert!(project.move_task("solo", false));
        assert_eq!(names(&project), vec!["g1", "g2", "root", "child", "solo"]);
        assert!(project.move_task("child", true));
        assert_eq!(names(&project), vec!["root", "child", "g1", "g2", "solo"]);
    }

    #[test]
    fn move_task_stays_inside_its_group() {
        let mut project = project_with_tasks(vec![
            task("solo", "feat/solo", None),
            grouped(task("g1", "feat/g1", None), "g"),
            grouped(task("g2", "feat/g2", None), "g"),
            task("last", "feat/last", None),
        ]);
        assert!(project.move_task("g2", true));
        assert_eq!(names(&project), vec!["solo", "g2", "g1", "last"]);
        assert!(!project.move_task("g2", true));
        assert!(!project.move_task("g1", false));
    }

    #[test]
    fn move_group_moves_all_members() {
        let mut project = project_with_tasks(vec![
            task("solo", "feat/solo", None),
            grouped(task("g1", "feat/g1", None), "g"),
            grouped(task("g2", "feat/g2", None), "g"),
        ]);
        assert!(project.move_group("g", true, false));
        assert_eq!(names(&project), vec!["g1", "g2", "solo"]);
        assert!(!project.move_group("g", true, false));
    }

    #[test]
    fn move_task_skips_neighbours_hidden_in_the_other_view() {
        let mut archived = task("hidden", "feat/hidden", None);
        archived.archived = true;
        let mut project = project_with_tasks(vec![
            task("a", "feat/a", None),
            archived,
            task("b", "feat/b", None),
        ]);
        assert!(project.move_task("b", true));
        assert_eq!(names(&project), vec!["b", "a", "hidden"]);
        assert!(!project.move_task("hidden", false));
    }

    #[test]
    fn linear_ticket_url_accepts_urls_and_ids_with_a_workspace() {
        let url = "https://linear.app/acme/issue/ENG-123/fix-login";
        assert_eq!(linear_ticket_url(url, None).unwrap(), url);
        assert_eq!(
            linear_ticket_url(" eng-42 ", Some("acme")).unwrap(),
            "https://linear.app/acme/issue/ENG-42"
        );
        assert!(linear_ticket_url("ENG-42", None).is_err());
        assert!(linear_ticket_url("not a ticket", Some("acme")).is_err());
        assert!(linear_ticket_url("ENG-", Some("acme")).is_err());
        assert_eq!(linear_ticket_id(url), Some("ENG-123"));
        assert_eq!(linear_ticket_id("https://linear.app/acme"), None);
        assert_eq!(linear_workspace(url), Some("acme"));
    }

    #[test]
    fn set_task_group_normalizes_and_rename_group_updates_members() {
        let mut cfg = empty_config();
        cfg.add_project("App".into(), "/tmp/app".into());
        cfg.add_task("App", "a".into(), "feat/a".into());
        cfg.add_task("App", "b".into(), "feat/b".into());

        cfg.set_task_group("App", "a", Some(" auth ".into()));
        cfg.set_task_group("App", "b", Some("auth".into()));
        assert_eq!(cfg.projects[0].tasks[0].group.as_deref(), Some("auth"));

        cfg.rename_group("App", "auth", Some("login".into()));
        assert!(
            cfg.projects[0]
                .tasks
                .iter()
                .all(|t| t.group.as_deref() == Some("login"))
        );

        cfg.set_task_group("App", "a", Some("  ".into()));
        assert_eq!(cfg.projects[0].tasks[0].group, None);

        cfg.rename_group("App", "login", None);
        assert!(cfg.projects[0].tasks.iter().all(|t| t.group.is_none()));
    }

    #[test]
    fn stack_positions_survives_a_base_branch_cycle() {
        let project = project_with_tasks(vec![
            task("a", "feat/a", Some("feat/b")),
            task("b", "feat/b", Some("feat/a")),
        ]);
        // A cycle has no meaningful root/order; just don't hang or panic.
        let _ = project.stack_positions();
    }

    #[test]
    fn add_project_stores_it() {
        let mut cfg = empty_config();
        cfg.add_project("My App".into(), "/tmp/my-app".into());
        assert_eq!(cfg.projects.len(), 1);
        assert_eq!(cfg.projects[0].name, "My App");
        assert_eq!(cfg.projects[0].path, "/tmp/my-app");
    }

    #[test]
    fn add_project_deduplicates_by_path() {
        let mut cfg = empty_config();
        cfg.add_project("App".into(), "/tmp/app".into());
        cfg.add_project("App2".into(), "/tmp/app".into());
        assert_eq!(cfg.projects.len(), 1);
    }

    #[test]
    fn session_records_belong_to_their_task_by_sanitized_names() {
        let record = SessionRecord {
            project_name: "web app".into(),
            project_path: "/tmp/web".into(),
            task_name: "Fix login flow".into(),
            task_branch: "fix-login-flow".into(),
            session_name: "main".into(),
            use_worktree: true,
            archived: false,
            agent: "claude".into(),
            remote_control: false,
            claude_session_id: None,
        };
        assert!(record.belongs_to("web app", "Fix login flow"));
        assert!(record.belongs_to("web-app", "Fix-login-flow"));
        assert!(!record.belongs_to("web app", "Fix login"));
    }

    #[test]
    fn has_project_at() {
        let mut cfg = empty_config();
        assert!(!cfg.has_project_at("/tmp/app"));
        cfg.add_project("App".into(), "/tmp/app".into());
        assert!(cfg.has_project_at("/tmp/app"));
    }

    #[test]
    fn task_without_optional_fields_defaults() {
        let task: Task = toml::from_str("name = \"t\"\nbranch = \"b\"\n").unwrap();
        assert!(!task.archived);
        assert_eq!(task.base_branch(), "main");
    }

    #[test]
    fn add_task_to_project() {
        let mut cfg = empty_config();
        cfg.add_project("App".into(), "/tmp/app".into());
        assert!(cfg.add_task("App", "fix-bug".into(), "fix-bug-branch".into()));
        assert_eq!(cfg.projects[0].tasks.len(), 1);
        assert_eq!(cfg.projects[0].tasks[0].name, "fix-bug");
        assert_eq!(cfg.projects[0].tasks[0].branch, "fix-bug-branch");
    }

    #[test]
    fn add_task_deduplicates_by_name() {
        let mut cfg = empty_config();
        cfg.add_project("App".into(), "/tmp/app".into());
        cfg.add_task("App", "fix-bug".into(), "branch-1".into());
        assert!(!cfg.add_task("App", "fix-bug".into(), "branch-2".into()));
        assert_eq!(cfg.projects[0].tasks.len(), 1);
    }

    #[test]
    fn add_task_to_missing_project() {
        let mut cfg = empty_config();
        assert!(!cfg.add_task("Missing", "task".into(), "branch".into()));
    }

    #[test]
    fn set_task_base_branch_trims_and_normalizes_main_to_none() {
        let mut cfg = empty_config();
        cfg.add_project("App".into(), "/tmp/app".into());
        cfg.add_task("App", "t".into(), "b".into());

        assert!(cfg.set_task_base_branch("App", "t", Some(" feature-1 ".into())));
        assert_eq!(
            cfg.projects[0].tasks[0].base_branch.as_deref(),
            Some("feature-1")
        );

        assert!(cfg.set_task_base_branch("App", "t", Some("main".into())));
        assert_eq!(cfg.projects[0].tasks[0].base_branch, None);

        assert!(cfg.set_task_base_branch("App", "t", None));
        assert_eq!(cfg.projects[0].tasks[0].base_branch, None);

        assert!(!cfg.set_task_base_branch("App", "missing", Some("x".into())));
    }

    #[test]
    fn remove_task() {
        let mut cfg = empty_config();
        cfg.add_project("App".into(), "/tmp/app".into());
        cfg.add_task("App", "t1".into(), "b1".into());
        cfg.add_task("App", "t2".into(), "b2".into());
        assert!(cfg.remove_task("App", "t1"));
        assert_eq!(cfg.projects[0].tasks.len(), 1);
        assert_eq!(cfg.projects[0].tasks[0].name, "t2");
    }

    #[test]
    fn remove_task_not_found() {
        let mut cfg = empty_config();
        cfg.add_project("App".into(), "/tmp/app".into());
        assert!(!cfg.remove_task("App", "nope"));
    }

    #[test]
    fn find_task() {
        let mut cfg = empty_config();
        cfg.add_project("App".into(), "/tmp/app".into());
        cfg.add_task("App", "t1".into(), "b1".into());
        let task = cfg.find_task("App", "t1");
        assert!(task.is_some());
        assert_eq!(task.unwrap().branch, "b1");
        assert!(cfg.find_task("App", "missing").is_none());
        assert!(cfg.find_task("Missing", "t1").is_none());
    }

    #[test]
    fn find_task_by_branch() {
        let mut cfg = empty_config();
        cfg.add_project("App".into(), "/tmp/app".into());
        cfg.add_task("App", "task-name".into(), "b1".into());
        let task = cfg.find_task_by_branch("/tmp/app", "b1");
        assert!(task.is_some());
        assert_eq!(task.unwrap().name, "task-name");
        // A branch that no longer exists (task deleted) is reported as gone.
        assert!(
            cfg.find_task_by_branch("/tmp/app", "missing-branch")
                .is_none()
        );
        assert!(cfg.find_task_by_branch("/tmp/other", "b1").is_none());
    }

    #[test]
    fn project_exists_by_path() {
        let mut cfg = empty_config();
        assert!(!cfg.project_exists("/tmp/app"));
        cfg.add_project("App".into(), "/tmp/app".into());
        assert!(cfg.project_exists("/tmp/app"));
        assert!(!cfg.project_exists("/tmp/gone"));
    }

    #[test]
    fn remove_project() {
        let mut cfg = empty_config();
        cfg.add_project("App".into(), "/tmp/app".into());
        cfg.remove_project("/tmp/app");
        assert!(cfg.projects.is_empty());
    }

    #[test]
    fn project_run_command_round_trip() {
        let mut cfg = empty_config();
        cfg.add_project("App".into(), "/tmp/app".into());
        assert_eq!(cfg.project_run_command("App"), None);

        assert!(cfg.set_project_run_command("App", "  npm run dev  ".into()));
        // Stored trimmed and read back.
        assert_eq!(cfg.project_run_command("App"), Some("npm run dev"));

        // Blank input clears it.
        assert!(cfg.set_project_run_command("App", "   ".into()));
        assert_eq!(cfg.project_run_command("App"), None);

        // Unknown project is a no-op miss.
        assert!(!cfg.set_project_run_command("Missing", "x".into()));
        assert_eq!(cfg.project_run_command("Missing"), None);
    }

    #[test]
    fn run_command_skipped_when_unset() {
        let mut cfg = empty_config();
        cfg.add_project("App".into(), "/tmp/app".into());
        let s = toml::to_string_pretty(&cfg).unwrap();
        assert!(!s.contains("run_command"));
        cfg.set_project_run_command("App", "make serve".into());
        let s = toml::to_string_pretty(&cfg).unwrap();
        assert!(s.contains("run_command = \"make serve\""));
    }

    #[test]
    fn set_task_archived_round_trip() {
        let mut cfg = empty_config();
        cfg.add_project("App".into(), "/tmp/app".into());
        cfg.add_task("App", "t1".into(), "b1".into());
        assert!(!cfg.projects[0].tasks[0].archived);
        assert!(cfg.set_task_archived("App", "t1", true));
        assert!(cfg.projects[0].tasks[0].archived);
        assert!(cfg.set_task_archived("App", "t1", false));
        assert!(!cfg.projects[0].tasks[0].archived);
        assert!(!cfg.set_task_archived("App", "missing", true));
        assert!(!cfg.set_task_archived("Missing", "t1", true));
    }

    #[test]
    fn task_archived_skipped_when_false() {
        let mut cfg = empty_config();
        cfg.add_project("App".into(), "/tmp/app".into());
        cfg.add_task("App", "t1".into(), "b1".into());
        let s = toml::to_string_pretty(&cfg).unwrap();
        assert!(!s.contains("archived"));
        cfg.set_task_archived("App", "t1", true);
        let s = toml::to_string_pretty(&cfg).unwrap();
        assert!(s.contains("archived = true"));
    }

    #[test]
    fn review_tool_defaults_to_hunk() {
        assert_eq!(Config::default().review_tool, ReviewTool::Hunk);
        // An existing config without the key deserializes to the default.
        let cfg: Config = toml::from_str("").unwrap();
        assert_eq!(cfg.review_tool, ReviewTool::Hunk);
    }

    #[test]
    fn review_tool_parses_and_round_trips() {
        let cfg: Config = toml::from_str("review_tool = \"difit\"\n").unwrap();
        assert_eq!(cfg.review_tool, ReviewTool::Difit);
        let s = toml::to_string_pretty(&cfg).unwrap();
        assert!(s.contains("review_tool = \"difit\""));
        assert_eq!(
            toml::from_str::<Config>(&s).unwrap().review_tool,
            ReviewTool::Difit
        );
    }

    #[test]
    fn review_tool_serializes_before_project_tables() {
        // `review_tool` is a scalar; if emitted after `[[projects]]` it would be
        // invalid TOML and fail to re-parse. Guards the field ordering.
        let mut cfg = empty_config();
        cfg.review_tool = ReviewTool::Hunk;
        cfg.add_project("App".into(), "/tmp/app".into());
        let s = toml::to_string_pretty(&cfg).unwrap();
        let back: Config = toml::from_str(&s).unwrap();
        assert_eq!(back.review_tool, ReviewTool::Hunk);
        assert_eq!(back.projects.len(), 1);
    }

    #[test]
    fn roundtrip_serialization() {
        let mut cfg = empty_config();
        cfg.add_project("App".into(), "/tmp/app".into());
        cfg.add_task("App", "task1".into(), "branch1".into());

        let serialized = toml::to_string_pretty(&cfg).unwrap();
        let deserialized: Config = toml::from_str(&serialized).unwrap();
        assert_eq!(deserialized.projects.len(), 1);
        assert_eq!(deserialized.projects[0].tasks.len(), 1);
        assert_eq!(deserialized.projects[0].tasks[0].name, "task1");
    }

    #[test]
    fn move_project_swaps_neighbours_and_stops_at_the_ends() {
        let mut cfg = empty_config();
        cfg.add_project("A".into(), "/a".into());
        cfg.add_project("B".into(), "ec2:/b".into());
        cfg.add_project("C".into(), "/c".into());
        assert!(!cfg.move_project("/a", true));
        assert!(cfg.move_project("ec2:/b", true));
        assert_eq!(
            cfg.projects
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["B", "A", "C"]
        );
        assert!(!cfg.move_project("/c", false));
        assert!(!cfg.move_project("/missing", true));
    }

    fn project_names(cfg: &Config) -> Vec<&str> {
        cfg.projects_ordered()
            .iter()
            .map(|p| p.name.as_str())
            .collect()
    }

    #[test]
    fn name_lookups_skip_a_host_project_of_the_same_name() {
        let mut cfg = empty_config();
        cfg.add_project("App".into(), "ec2:/home/ben/app".into());
        cfg.add_project("App".into(), "/Users/ben/app".into());
        assert!(cfg.add_task("App", "Task".into(), "task".into()));
        assert_eq!(cfg.local_project("App").unwrap().path, "/Users/ben/app");
        assert!(cfg.remove_task("App", "Task"));
    }

    fn grouped_projects() -> Config {
        let mut cfg = empty_config();
        for name in ["A", "G1", "B", "G2"] {
            cfg.add_project(name.into(), format!("/{name}"));
        }
        cfg.set_project_group("G1", Some("work".into()));
        cfg.set_project_group("G2", Some(" work ".into()));
        cfg
    }

    #[test]
    fn projects_ordered_gathers_group_members_at_the_first_members_slot() {
        assert_eq!(project_names(&grouped_projects()), ["A", "G1", "G2", "B"]);
    }

    #[test]
    fn move_project_jumps_over_whole_groups_and_stays_inside_its_own() {
        let mut cfg = grouped_projects();
        assert!(cfg.move_project("/B", true));
        assert_eq!(project_names(&cfg), ["A", "B", "G1", "G2"]);
        assert!(!cfg.move_project("/G1", true));
        assert!(cfg.move_project("/G1", false));
        assert_eq!(project_names(&cfg), ["A", "B", "G2", "G1"]);
        assert!(!cfg.move_project("/G1", false));
    }

    #[test]
    fn move_project_group_moves_all_members() {
        let mut cfg = grouped_projects();
        assert!(cfg.move_project_group("work", true));
        assert_eq!(project_names(&cfg), ["G1", "G2", "A", "B"]);
        assert!(!cfg.move_project_group("work", true));
        assert!(!cfg.move_project_group("missing", true));
    }

    #[test]
    fn rename_project_group_renames_or_dissolves() {
        let mut cfg = grouped_projects();
        cfg.rename_project_group("work", Some("job".into()));
        assert!(
            cfg.projects
                .iter()
                .filter(|p| p.group.as_deref() == Some("job"))
                .count()
                == 2
        );
        cfg.rename_project_group("job", None);
        assert!(cfg.projects.iter().all(|p| p.group.is_none()));
    }

    #[test]
    fn remote_roundtrips_and_defaults_bin() {
        let parsed: Config = toml::from_str(
            "[remote]\nname = \"ec2\"\nssh = \"ben@box\"\n\n[[projects]]\nname = \"App\"\npath = \"/tmp/app\"\n",
        )
        .unwrap();
        let remote = parsed.remote.clone().unwrap();
        assert_eq!(remote.bin, "showrunner");

        let serialized = toml::to_string_pretty(&parsed).unwrap();
        let back: Config = toml::from_str(&serialized).unwrap();
        assert_eq!(back.remote.unwrap(), remote);
        assert_eq!(back.projects.len(), 1);
        assert!(
            !toml::to_string_pretty(&empty_config())
                .unwrap()
                .contains("remote")
        );
    }
}

#[cfg(test)]
mod migration_tests {
    use super::*;

    #[test]
    fn main_repo_parsed_from_worktree_gitfile() {
        assert_eq!(
            main_repo_from_gitdir("gitdir: /home/u/proj/.git/worktrees/task-main"),
            Some(PathBuf::from("/home/u/proj"))
        );
        assert_eq!(main_repo_from_gitdir("gitdir: /home/u/proj/.git"), None);
        assert_eq!(main_repo_from_gitdir(""), None);
    }
}
