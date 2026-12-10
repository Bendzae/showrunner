use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

use crate::agent::AgentKind;
use crate::{hc, routines};

const SESSION_SEP: &str = "__";

/// hc labels. Sessions are found by their `cm__…` name in `SESSION`; hc's own
/// names are too short for it.
const LABEL_SESSION: &str = "showrunner.session";
const LABEL_AGENT: &str = "showrunner.agent";
const LABEL_CLAUDE_SESSION: &str = "showrunner.claude-session";
const LABEL_PROJECT_PATH: &str = "showrunner.project-path";
const LABEL_TASK_BRANCH: &str = "showrunner.task-branch";
const LABEL_WORKTREE_PATH: &str = "showrunner.worktree-path";
/// On a session's shell terminals (`t`): the session they belong to.
const LABEL_TERMINAL: &str = "showrunner.terminal";
/// On "Run" terminals: their `cmrun-…` name.
const LABEL_RUN: &str = "showrunner.run";
/// Herdr shows terminals carrying both in that space and tab: a space per
/// task (adhoc sessions share their project's), a tab per session.
const LABEL_HERDR_SPACE: &str = "herdr.space";
const LABEL_HERDR_TAB: &str = "herdr.tab";

/// Herdr space and tab ids for a session: the session name without, and
/// with, its session part.
fn herdr_ids(cm_name: &str) -> (&str, &str) {
    let space = cm_name
        .rsplit_once(SESSION_SEP)
        .map_or(cm_name, |(task, _)| task);
    (space, cm_name)
}

/// Where a session's terminals show: a routine's runs in its routine's space.
fn session_herdr_ids(cm_name: &str) -> (String, String) {
    let (space, tab) = herdr_ids(cm_name);
    let space = routines::run_space(cm_name).unwrap_or_else(|| space.to_string());
    (space, tab.to_string())
}

/// The Herdr space a task's sessions show in.
pub fn task_space(project: &str, task: &str) -> String {
    format!(
        "cm{sep}{}{sep}{}",
        sanitize(project),
        sanitize(task),
        sep = SESSION_SEP
    )
}

/// The Herdr space for a project's adhoc sessions and its own run command.
pub fn project_space(project: &str) -> String {
    task_space(project, ADHOC_MARKER)
}

/// Sentinel placed in the task slot of a session name to mark an adhoc session.
/// Adhoc sessions belong to a project but no task; they run in the project dir.
pub const ADHOC_MARKER: &str = "adhoc";

pub fn is_adhoc_marker(s: &str) -> bool {
    sanitize(s).eq_ignore_ascii_case(ADHOC_MARKER)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SessionStatus {
    Running,
    WaitingForInput,
    WaitingForPermission,
    Finished,
}

impl SessionStatus {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "running" => SessionStatus::Running,
            "waiting_input" => SessionStatus::WaitingForInput,
            "waiting_permission" => SessionStatus::WaitingForPermission,
            "finished" => SessionStatus::Finished,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            SessionStatus::Running => "running",
            SessionStatus::WaitingForInput => "waiting_input",
            SessionStatus::WaitingForPermission => "waiting_permission",
            SessionStatus::Finished => "finished",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LiveSession {
    pub name: String,
    pub project_name: String,
    pub task_name: String,
    pub session_name: String,
    /// Host the session lives on; `None` for this machine.
    pub host: Option<String>,
}

impl LiveSession {
    /// Parse a session name like `cm__project__task__session`.
    pub fn from_name(name: &str) -> Option<Self> {
        let rest = name.strip_prefix("cm")?;
        let rest = rest.strip_prefix(SESSION_SEP)?;
        let (project_name, rest) = rest.split_once(SESSION_SEP)?;
        let (task_name, session_name) = rest.split_once(SESSION_SEP)?;
        Some(LiveSession {
            name: name.to_string(),
            project_name: project_name.to_string(),
            task_name: task_name.to_string(),
            session_name: session_name.to_string(),
            host: None,
        })
    }

    /// Key for per-session maps: the session name, prefixed by the host for
    /// remote sessions so equally named sessions on two machines don't collide.
    pub fn key(&self) -> String {
        match &self.host {
            Some(host) => format!("{host}:{}", self.name),
            None => self.name.clone(),
        }
    }

    /// `<project>/<task>/<session>` ref, host-prefixed for remote sessions.
    pub fn reference(&self) -> String {
        let bare = format!(
            "{}/{}/{}",
            self.project_name, self.task_name, self.session_name
        );
        match &self.host {
            Some(host) => format!("{host}:{bare}"),
            None => bare,
        }
    }

    /// Returns the worktree path if this session has one.
    pub fn worktree_path(&self) -> Option<PathBuf> {
        let path = worktree_dir(&self.project_name, &self.task_name, &self.session_name);
        if path.exists() { Some(path) } else { None }
    }
}

/// Sanitize a name for use in session names.
/// Replaces problematic characters and ensures no double underscores.
pub fn sanitize(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    // Collapse multiple hyphens
    let mut result = String::new();
    let mut prev_hyphen = false;
    for c in s.chars() {
        if c == '-' {
            if !prev_hyphen {
                result.push(c);
            }
            prev_hyphen = true;
        } else {
            result.push(c);
            prev_hyphen = false;
        }
    }
    result.trim_matches('-').replace("__", "_").to_string()
}

/// Generate a branch name from a task name.
pub fn to_branch_name(task_name: &str) -> String {
    let s: String = task_name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    let mut result = String::new();
    let mut prev_hyphen = true; // skip leading hyphens
    for c in s.chars() {
        if c == '-' {
            if !prev_hyphen {
                result.push(c);
            }
            prev_hyphen = true;
        } else {
            result.push(c);
            prev_hyphen = false;
        }
    }
    result.trim_end_matches('-').to_string()
}

pub(crate) fn shell_escape(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub fn build_session_name(project: &str, task: &str, session: &str) -> String {
    format!(
        "cm{sep}{}{sep}{}{sep}{}",
        sanitize(project),
        sanitize(task),
        sanitize(session),
        sep = SESSION_SEP
    )
}

/// The always-present first session of a task. Unlike other sessions it works
/// directly on the task branch instead of a `<task-branch>-<session>` branch.
pub const MAIN_SESSION: &str = "main";

pub fn is_main_session(session_name: &str) -> bool {
    session_name == MAIN_SESSION
}

pub fn worktree_dir(project_name: &str, task: &str, session: &str) -> PathBuf {
    crate::config::base_dir()
        .join("worktrees")
        .join(sanitize(project_name))
        .join(format!("{}-{}", sanitize(task), sanitize(session)))
}

pub fn list_sessions() -> Result<Vec<LiveSession>> {
    Ok(agent_terminals()?
        .iter()
        .filter_map(|t| LiveSession::from_name(t.label(LABEL_SESSION)?))
        .collect())
}

/// Live terminals running session agents.
fn agent_terminals() -> Result<Vec<hc::Terminal>> {
    Ok(hc::list(&[])?
        .into_iter()
        .filter(|t| t.labels.contains_key(LABEL_SESSION) && runs_agent(t))
        .collect())
}

/// Whether the terminal still runs the agent it was launched with. Herdr
/// turns on keep for terminals it shows, so a lost agent leaves a live
/// recovered shell behind, which counts as the session having ended.
fn runs_agent(terminal: &hc::Terminal) -> bool {
    terminal
        .argv
        .get(2)
        .is_some_and(|line| line.starts_with("exec "))
}

/// The live terminal running the session's agent.
fn session_terminal(cm_name: &str) -> Option<hc::Terminal> {
    hc::list(&[(LABEL_SESSION, cm_name)])
        .ok()?
        .into_iter()
        .find(runs_agent)
}

/// Put live sessions started before they carried Herdr's labels into Herdr.
pub fn label_for_herdr() {
    for terminal in agent_terminals().unwrap_or_default() {
        let Some(cm_name) = terminal.label(LABEL_SESSION) else {
            continue;
        };
        if terminal.label(LABEL_HERDR_TAB).is_none() {
            let (space, tab) = session_herdr_ids(cm_name);
            let _ = hc::set_labels(
                &terminal.address,
                &[(LABEL_HERDR_SPACE, &space), (LABEL_HERDR_TAB, &tab)],
            );
        }
    }
}

fn session_terminal_required(cm_name: &str) -> Result<hc::Terminal> {
    session_terminal(cm_name).with_context(|| format!("session {cm_name} is not running"))
}

fn session_label(cm_name: &str, key: &str) -> Option<String> {
    session_terminal(cm_name)?.label(key).map(str::to_string)
}

/// Where the session works: its worktree, else the project directory.
fn session_work_dir(cm_name: &str) -> Option<String> {
    let terminal = session_terminal(cm_name)?;
    terminal
        .label(LABEL_WORKTREE_PATH)
        .or(terminal.label(LABEL_PROJECT_PATH))
        .map(str::to_string)
}

/// What a session's agent terminal is started with.
struct Launch<'a> {
    cm_name: &'a str,
    work_dir: &'a str,
    command: &'a str,
    agent: AgentKind,
    project_path: &'a str,
    task_branch: Option<&'a str>,
    worktree_path: Option<&'a str>,
    claude_session_id: Option<&'a str>,
}

fn launch(spec: Launch) -> Result<()> {
    // A finished terminal of the same session (its agent exited), or a
    // recovered shell, would otherwise linger next to the new one.
    for old in hc::list_all(&[(LABEL_SESSION, spec.cm_name)])? {
        if old.is_live() && runs_agent(&old) {
            bail!("session {} is already running", spec.cm_name);
        }
        if !old.is_live() {
            hc::remove(&old.address);
        } else if !runs_agent(&old) {
            hc::kill(&old.address);
        }
    }
    let (space, tab) = session_herdr_ids(spec.cm_name);
    let mut labels = vec![
        (LABEL_SESSION, spec.cm_name),
        (LABEL_HERDR_SPACE, &space),
        (LABEL_HERDR_TAB, &tab),
        (LABEL_AGENT, spec.agent.id()),
        (LABEL_PROJECT_PATH, spec.project_path),
    ];
    labels.extend(spec.task_branch.map(|b| (LABEL_TASK_BRANCH, b)));
    labels.extend(spec.worktree_path.map(|p| (LABEL_WORKTREE_PATH, p)));
    labels.extend(spec.claude_session_id.map(|id| (LABEL_CLAUDE_SESSION, id)));
    let unset: String = NESTING_ENV.iter().map(|var| format!("-u {var} ")).collect();
    hc::run(
        spec.work_dir,
        Some(&format!("exec env {unset}{}", spec.command)),
        &labels,
    )?;
    Ok(())
}

/// What terminals inherit when the hc core was started from inside Claude Code
/// or tmux (the core hands its own environment to every terminal). Claude takes
/// an inherited `CLAUDE_CODE_CHILD_SESSION` as a nested session and stops
/// saving its transcript.
pub(crate) const NESTING_ENV: [&str; 4] = [
    "CLAUDECODE",
    "CLAUDE_CODE_CHILD_SESSION",
    "TMUX",
    "TMUX_PANE",
];

pub fn branch_exists(project_path: &str, branch: &str) -> bool {
    Command::new("git")
        .args([
            "-C",
            project_path,
            "rev-parse",
            "--verify",
            &format!("refs/heads/{branch}"),
        ])
        .output()
        .is_ok_and(|o| o.status.success())
}

/// List checkout-able branches for `project_path`: local branches first, then
/// remote-tracking branches reduced to their short name (so `git checkout <name>`
/// creates a local tracking branch). Remote duplicates of local branches and
/// the symbolic `origin/HEAD` are skipped. Ordering otherwise follows git's
/// most-recently-committed-first.
pub fn list_branches(project_path: &str) -> Vec<String> {
    let mut branches: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();

    // Local branches, most recent commit first.
    if let Ok(out) = Command::new("git")
        .args([
            "-C",
            project_path,
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname:short)",
            "refs/heads",
        ])
        .output()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let name = line.trim();
            if !name.is_empty() && seen.insert(name.to_string()) {
                branches.push(name.to_string());
            }
        }
    }

    // Remote branches, reduced to their short name (origin/foo -> foo).
    if let Ok(out) = Command::new("git")
        .args([
            "-C",
            project_path,
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname:short)",
            "refs/remotes",
        ])
        .output()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let full = line.trim();
            // Skip symbolic refs like `origin/HEAD`.
            if full.is_empty() || full.ends_with("/HEAD") {
                continue;
            }
            let short = full.split_once('/').map(|(_, rest)| rest).unwrap_or(full);
            if !short.is_empty() && seen.insert(short.to_string()) {
                branches.push(short.to_string());
            }
        }
    }

    branches
}

/// Fetch every remote (pruning deleted branches), then fast-forward the
/// currently checked-out branch. The fetch updates all remote-tracking refs;
/// the pull is best-effort (a detached HEAD, missing upstream, or diverged
/// branch leaves the fetch intact and is reported, not treated as failure).
pub fn fetch_pull_all(project_path: &str) -> Result<String> {
    let fetch = Command::new("git")
        .args(["-C", project_path, "fetch", "--all", "--prune"])
        .output()?;
    if !fetch.status.success() {
        let stderr = String::from_utf8_lossy(&fetch.stderr);
        bail!("Fetch failed: {}", stderr.trim());
    }

    let pull = Command::new("git")
        .args(["-C", project_path, "pull", "--ff-only"])
        .output();
    match pull {
        Ok(o) if o.status.success() => {
            Ok("Fetched all remotes; fast-forwarded current branch".to_string())
        }
        _ => Ok("Fetched all remotes (current branch not fast-forwarded)".to_string()),
    }
}

/// Pull the latest base branch (default "main") and create a task branch from it.
pub fn create_task_branch(project_path: &str, branch_name: &str, base: Option<&str>) -> Result<()> {
    // A branch someone already pushed (a PR's) is taken as it is on origin.
    let pushed = Command::new("git")
        .args(["-C", project_path, "fetch", "origin", branch_name])
        .output()?
        .status
        .success();
    if pushed {
        let output = Command::new("git")
            .args([
                "-C",
                project_path,
                "branch",
                "--track",
                branch_name,
                &format!("origin/{branch_name}"),
            ])
            .output()?;
        if !output.status.success() {
            bail!(
                "Failed to create branch {branch_name} from origin: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        return Ok(());
    }

    let base = base.unwrap_or("main");
    // Try to fetch the latest base from origin
    let _ = Command::new("git")
        .args(["-C", project_path, "fetch", "origin", base])
        .output();

    // Try creating from origin/<base> first, fall back to the local base.
    // `--no-track` prevents inheriting origin/<base> as the upstream — once the
    // branch is pushed, `push -u` will set it to track origin/<branch_name>.
    let status = Command::new("git")
        .args([
            "-C",
            project_path,
            "branch",
            "--no-track",
            branch_name,
            &format!("origin/{base}"),
        ])
        .output()?;

    if !status.status.success() {
        let output = Command::new("git")
            .args([
                "-C",
                project_path,
                "branch",
                "--no-track",
                branch_name,
                base,
            ])
            .output()?;
        if !output.status.success() {
            bail!("Failed to create branch {branch_name} from {base}");
        }
    }

    Ok(())
}

/// Keep a branch's base (a task's base, a session branch's task branch) in git
/// config where `gh` keeps it (`branch.<branch>.gh-merge-base`), so
/// `gh pr create` and Herdr's reviewer compare against it. `None` removes it.
pub fn record_base_branch(project_path: &str, branch: &str, base: Option<&str>) {
    let key = format!("branch.{branch}.gh-merge-base");
    let mut args = vec!["-C", project_path, "config"];
    match base {
        Some(base) => args.extend([key.as_str(), base]),
        None => args.extend(["--unset", key.as_str()]),
    }
    let _ = Command::new("git").args(args).output();
}

/// Where a new session's worktree branch comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checkout {
    /// Fork a fresh `<task-branch>-<session>` off the local task branch (the
    /// main session checks out the task branch itself).
    ForkFromTask,
    /// Check out the session's branch as pushed to origin — a session moved
    /// here from another machine.
    PushedBranch,
}

pub fn create_session(
    project_name: &str,
    project_path: &str,
    task_name: &str,
    task_branch: &str,
    session_name: &str,
    use_worktree: bool,
    copy_patterns: &[String],
    setup_commands: &[String],
    initial_prompt: Option<&str>,
    startup_skills: &[String],
    agent: AgentKind,
) -> Result<String> {
    create_session_with(
        project_name,
        project_path,
        task_name,
        task_branch,
        session_name,
        use_worktree,
        copy_patterns,
        setup_commands,
        initial_prompt,
        startup_skills,
        agent,
        Checkout::ForkFromTask,
    )
}

pub fn create_session_with(
    project_name: &str,
    project_path: &str,
    task_name: &str,
    task_branch: &str,
    session_name: &str,
    use_worktree: bool,
    copy_patterns: &[String],
    setup_commands: &[String],
    initial_prompt: Option<&str>,
    startup_skills: &[String],
    agent: AgentKind,
    checkout: Checkout,
) -> Result<String> {
    let cm_name = build_session_name(project_name, task_name, session_name);

    let work_dir;
    let mut worktree_path_str = String::new();

    if use_worktree {
        let wt_path = worktree_dir(project_name, task_name, session_name);
        worktree_path_str = wt_path.to_string_lossy().to_string();

        // Create parent directories
        if let Some(parent) = wt_path.parent() {
            fs::create_dir_all(parent)?;
        }

        // The main session works on the task branch itself; every other session
        // gets its own branch forked off it.
        let mut args = vec!["-C", project_path, "worktree", "add"];
        let session_branch = format!("{task_branch}-{}", sanitize(session_name));
        let own_branch = if is_main_session(session_name) {
            task_branch
        } else {
            &session_branch
        };
        match checkout {
            Checkout::ForkFromTask => {
                if !is_main_session(session_name) {
                    args.extend(["-b", &session_branch]);
                }
                args.extend([worktree_path_str.as_str(), task_branch]);
            }
            Checkout::PushedBranch => {
                checkout_pushed_branch(project_path, own_branch)?;
                args.extend([worktree_path_str.as_str(), own_branch]);
            }
        }
        let status = Command::new("git").args(&args).output()?;

        if !status.status.success() {
            let stderr = String::from_utf8_lossy(&status.stderr);
            bail!("Failed to create worktree: {stderr}");
        }
        if !is_main_session(session_name) {
            record_base_branch(project_path, &session_branch, Some(task_branch));
        }

        prepare_worktree(
            project_path,
            &worktree_path_str,
            copy_patterns,
            setup_commands,
        )?;

        work_dir = worktree_path_str.clone();
    } else {
        work_dir = project_path.to_string();
    }

    // Always install the showrunner skills (Claude plugin / .agents/skills)
    install_agent_skills(agent, &work_dir);

    let session_branch = if use_worktree && !is_main_session(session_name) {
        Some(format!("{task_branch}-{}", sanitize(session_name)))
    } else {
        None
    };

    let system_prompt = build_base_system_prompt(
        &cm_name,
        project_name,
        task_branch,
        session_branch.as_deref(),
        is_main_session(session_name),
    );

    let claude_session_id = new_claude_session_id(agent);
    let agent_cmd = build_agent_command(
        agent,
        &work_dir,
        Some(&system_prompt),
        build_initial_prompt(startup_skills, initial_prompt, agent).as_deref(),
        false,
        None,
        claude_session_id.as_deref(),
    );

    launch(Launch {
        cm_name: &cm_name,
        work_dir: &work_dir,
        command: &agent_cmd,
        agent,
        project_path,
        task_branch: Some(task_branch),
        worktree_path: use_worktree.then_some(worktree_path_str.as_str()),
        claude_session_id: claude_session_id.as_deref(),
    })?;

    Ok(cm_name)
}

/// Bring the local `branch` up to `origin/<branch>` so a worktree can check it
/// out: fetch, refuse if it is already checked out or has diverged locally,
/// then fast-forward (or create) the local ref.
fn checkout_pushed_branch(project_path: &str, branch: &str) -> Result<()> {
    let fetch = Command::new("git")
        .args(["-C", project_path, "fetch", "origin", branch])
        .output()?;
    if !fetch.status.success() {
        bail!(
            "Failed to fetch origin/{branch}: {}",
            String::from_utf8_lossy(&fetch.stderr).trim()
        );
    }
    if let Some(path) = worktree_for_branch(project_path, branch) {
        bail!("branch {branch} is already checked out at {path}");
    }
    let remote_ref = format!("origin/{branch}");
    if branch_exists(project_path, branch) {
        let is_ancestor = Command::new("git")
            .args([
                "-C",
                project_path,
                "merge-base",
                "--is-ancestor",
                branch,
                &remote_ref,
            ])
            .status()?
            .success();
        if !is_ancestor {
            bail!("local branch {branch} has commits that are not on origin/{branch}");
        }
        let ff = Command::new("git")
            .args(["-C", project_path, "branch", "-f", branch, &remote_ref])
            .output()?;
        if !ff.status.success() {
            bail!(
                "Failed to fast-forward {branch}: {}",
                String::from_utf8_lossy(&ff.stderr).trim()
            );
        }
    } else {
        let create = Command::new("git")
            .args(["-C", project_path, "branch", "--track", branch, &remote_ref])
            .output()?;
        if !create.status.success() {
            bail!(
                "Failed to create {branch} from origin: {}",
                String::from_utf8_lossy(&create.stderr).trim()
            );
        }
    }
    Ok(())
}

/// Path of the worktree (or main checkout) that has `branch` checked out.
fn worktree_for_branch(project_path: &str, branch: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["-C", project_path, "worktree", "list", "--porcelain"])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let text = String::from_utf8_lossy(&out.stdout);
    let wanted = format!("branch refs/heads/{branch}");
    text.split("\n\n").find_map(|block| {
        let path = block.lines().next()?.strip_prefix("worktree ")?;
        block.lines().any(|l| l == wanted).then(|| path.to_string())
    })
}

/// Kill a session and remove its worktree, keeping its branch — the branch
/// lives on elsewhere (a session moved to another machine).
///
/// With `from_inside` the caller runs *in* that session and dies with it, so
/// the kill comes last, after the worktree is gone.
pub fn remove_session_keep_branch(
    name: &str,
    project_path: &str,
    worktree_path: &str,
    from_inside: bool,
) {
    let kill = || {
        let _ = kill_session_only(name);
    };
    if !from_inside {
        kill();
    }
    if Path::new(worktree_path).exists() {
        let _ = Command::new("git")
            .args([
                "-C",
                project_path,
                "worktree",
                "remove",
                "--force",
                worktree_path,
            ])
            .output();
    }
    let _ = Command::new("git")
        .args(["-C", project_path, "worktree", "prune"])
        .output();
    if from_inside {
        kill();
    }
}

/// Create an adhoc session: an agent running in the project directory
/// on whatever branch is currently checked out, with no task or worktree.
/// Applies `startup_skills` if any, then `prompt`.
pub fn create_adhoc_session(
    project_name: &str,
    project_path: &str,
    session_name: &str,
    startup_skills: &[String],
    agent: AgentKind,
    prompt: Option<&str>,
) -> Result<String> {
    let cm_name = build_session_name(project_name, ADHOC_MARKER, session_name);
    install_agent_skills(agent, project_path);

    let claude_session_id = new_claude_session_id(agent);
    let agent_cmd = build_agent_command(
        agent,
        project_path,
        None,
        build_initial_prompt(startup_skills, prompt, agent).as_deref(),
        false,
        None,
        claude_session_id.as_deref(),
    );

    launch(Launch {
        cm_name: &cm_name,
        work_dir: project_path,
        command: &agent_cmd,
        agent,
        project_path,
        task_branch: None,
        worktree_path: None,
        claude_session_id: claude_session_id.as_deref(),
    })?;

    Ok(cm_name)
}

/// Recreate an adhoc session from a saved record (e.g. after a reboot).
pub fn recreate_adhoc_session(
    cm_name: &str,
    record: &crate::config::SessionRecord,
) -> Result<String> {
    let agent = record.agent_kind();
    ensure_agent_installed(agent)?;
    install_agent_skills(agent, &record.project_path);
    let resume = can_resume(agent, &record.project_path, record);
    let rc_name = record
        .remote_control
        .then(|| remote_control_name(&record.project_name, ADHOC_MARKER, &record.session_name));
    let agent_cmd = build_agent_command(
        agent,
        &record.project_path,
        None,
        None,
        resume,
        rc_name.as_deref(),
        record.claude_session_id.as_deref(),
    );

    launch(Launch {
        cm_name,
        work_dir: &record.project_path,
        command: &agent_cmd,
        agent,
        project_path: &record.project_path,
        task_branch: None,
        worktree_path: None,
        claude_session_id: record.claude_session_id.as_deref(),
    })?;

    Ok(cm_name.to_string())
}

/// The Coordinator: one Claude session above every project, for an overview
/// of and work across all projects, tasks and sessions on this machine. Its
/// name has no `<project>/<task>/<session>` parts, so no project lists it.
pub const COORDINATOR: &str = "cm__coordinator__main";

/// The Coordinator as a live session, while it runs. Its name has no project
/// or task, so [`list_sessions`] leaves it out.
pub fn coordinator_session() -> Option<LiveSession> {
    session_terminal(COORDINATOR)?;
    Some(LiveSession {
        name: COORDINATOR.to_string(),
        project_name: String::new(),
        task_name: String::new(),
        session_name: "coordinator".to_string(),
        host: None,
    })
}

pub fn coordinator_space() -> &'static str {
    herdr_ids(COORDINATOR).0
}

/// Start the Coordinator in its own folder unless it runs, resuming its last
/// conversation there. Returns whether it was started.
pub fn ensure_coordinator() -> Result<bool> {
    if session_terminal(COORDINATOR).is_some() {
        return Ok(false);
    }
    let agent = AgentKind::Claude;
    ensure_agent_installed(agent)?;
    let dir = crate::config::base_dir().join("coordinator");
    fs::create_dir_all(&dir)?;
    let work_dir = dir.to_string_lossy().to_string();
    let trusted = claude_trusts(&dir);
    install_agent_skills(agent, &work_dir);
    // The Herdr manuals come with the plugin now, like every session's; older
    // versions put the Coordinator's in .claude/skills.
    for (name, _) in HERDR_SKILLS {
        let _ = fs::remove_dir_all(dir.join(".claude/skills").join(name));
    }
    let command = build_agent_command(
        agent,
        &work_dir,
        Some(&coordinator_prompt()),
        None,
        has_resumable_session(agent, &work_dir),
        None,
        None,
    );
    launch(Launch {
        cm_name: COORDINATOR,
        work_dir: &work_dir,
        command: &command,
        agent,
        project_path: &work_dir,
        task_branch: None,
        worktree_path: None,
        claude_session_id: None,
    })?;
    if !trusted {
        accept_trust_prompt(COORDINATOR);
    }
    Ok(true)
}

/// Whether Claude trusts `dir` (or a folder above it), so it starts without asking.
fn claude_trusts(dir: &Path) -> bool {
    let Some(text) = dirs::home_dir().and_then(|h| fs::read_to_string(h.join(".claude.json")).ok())
    else {
        return false;
    };
    let Ok(config) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    dir.ancestors()
        .any(|d| config["projects"][d.to_string_lossy().as_ref()]["hasTrustDialogAccepted"] == true)
}

/// Claude asks once whether to trust a new folder: answer yes for a folder
/// showrunner made. Claude remembers the answer.
fn accept_trust_prompt(cm_name: &str) {
    for _ in 0..60 {
        std::thread::sleep(std::time::Duration::from_millis(250));
        let Some(address) = session_terminal(cm_name).map(|t| t.address) else {
            continue;
        };
        let Ok(screen) = hc::read(&address, 0) else {
            continue;
        };
        if !screen.contains("trust this folder") {
            continue;
        }
        let on_yes = screen
            .lines()
            .any(|l| l.contains('❯') && l.contains("Yes, I trust"));
        let _ = hc::keys(&address, &[if on_yes { "enter" } else { "down" }]);
        if on_yes {
            return;
        }
    }
}

fn coordinator_prompt() -> String {
    let (space, tab) = herdr_ids(COORDINATOR);
    format!(
        "You are the Coordinator, started by Showrunner, a multi-agent task management tool.\n\
         You are the person's one long-lived agent above every project on this machine: you\n\
         belong to no project or task, and run in your own folder, not in a repository.\n\
         \n\
         - Keep the overview across projects, tasks and sessions: what is working, what\n  \
         waits for the person, what is done, where PRs and tickets stand. `showrunner list`\n  \
         shows it (`--json` for details)\n\
         - Other machines Herdr reaches (`hc machine ls`) may run showrunner with projects of\n  \
         their own: run its commands there with `hc exec --on <machine> -- showrunner ...`\n\
         - Start, steer and coordinate work: create tasks and sessions with self-contained\n  \
         prompts, ask other sessions' agents what they know (`showrunner ask`), brief them\n  \
         (`showrunner send`), read their screens (`showrunner output`). See the\n  \
         `manage-sessions` skill\n\
         - Delegate implementation to task sessions, which work in their own worktrees. Don't\n  \
         change project repositories yourself; read their code when it helps you plan,\n  \
         coordinate or answer\n\
         - Check with the person before you create, archive, delete, move or merge tasks or\n  \
         sessions, or redirect an agent's work, unless they asked for exactly that\n\
         - Sessions run in herdr-core terminals shown in the Herdr app: a space per task, a\n  \
         tab per session. The `hc` skill covers reading, messaging and waiting on terminals\n  \
         and agents; the `herdr-app` skill covers what the person's window shows (change it\n  \
         only when asked)\n\
         - Start long-running commands the person may want to watch in a terminal beside you\n  \
         instead of in the background:\n  \
         `hc run --bg --label herdr.space={space} --label herdr.tab={tab} -- <command>`\n  \
         (it prints the terminal's address, e.g. t7); read its output with\n  \
         `hc read <address>`, stop it with `hc kill <address>`"
    )
}

/// `hc` and `herdr-app` describe themselves for agents (`--skill`). Every
/// session gets their manuals beside the showrunner skills, current as of its
/// start. (The descriptions are plain YAML: no ": " in them.)
const HERDR_SKILLS: [(&str, &str); 2] = [
    (
        "hc",
        "herdr-core's CLI (hc, not the older herdr) for the terminals every showrunner session runs in. Start programs and agents in terminals, read their screens, send them input, wait on them",
    ),
    (
        "herdr-app",
        "The Herdr app window the person watches the sessions in (herdr-app, not the older herdr). Split a pane or open a tab running a command beside you, focus panes, switch layouts",
    ),
];

/// Each Herdr skill's SKILL.md, or None when its program isn't installed.
/// Read once per showrunner run: restoring many sessions asks once.
fn herdr_skills() -> &'static [(&'static str, Option<String>)] {
    static SKILLS: std::sync::OnceLock<Vec<(&'static str, Option<String>)>> =
        std::sync::OnceLock::new();
    SKILLS.get_or_init(|| {
        HERDR_SKILLS
            .iter()
            .map(|&(program, description)| {
                let manual = Command::new(program)
                    .arg("--skill")
                    .output()
                    .ok()
                    .filter(|out| out.status.success())
                    .map(|out| {
                        herdr_skill_md(program, description, &String::from_utf8_lossy(&out.stdout))
                    });
                (program, manual)
            })
            .collect()
    })
}

fn herdr_skill_md(name: &str, description: &str, manual: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\n\n{manual}")
}

/// Writes the Herdr skills into `skills_dir`, and takes one out whose program
/// is gone, so no session keeps a stale manual.
fn install_herdr_skills(skills_dir: &Path, skills: &[(&str, Option<String>)]) {
    for (name, skill) in skills {
        let dir = skills_dir.join(name);
        match skill {
            Some(text) => {
                let _ = fs::create_dir_all(&dir);
                let _ = fs::write(dir.join("SKILL.md"), text);
            }
            None => {
                let _ = fs::remove_dir_all(&dir);
            }
        }
    }
}

fn record_worktree_dir(record: &crate::config::SessionRecord) -> PathBuf {
    worktree_dir(
        &record.project_name,
        &record.task_name,
        &record.session_name,
    )
}

/// A worktree-backed record whose worktree is gone: freed by archiving the
/// task, or removed by hand. See [`restore_record_worktree`].
pub fn record_worktree_missing(record: &crate::config::SessionRecord) -> bool {
    record.use_worktree && !record_worktree_dir(record).exists()
}

/// The branch a record's worktree has checked out: the task branch for the
/// main session, `<task-branch>-<session>` for the others.
pub fn record_branch(record: &crate::config::SessionRecord) -> String {
    if is_main_session(&record.session_name) {
        record.task_branch.clone()
    } else {
        format!("{}-{}", record.task_branch, sanitize(&record.session_name))
    }
}

/// Remove a record's worktree (uncommitted changes included), keeping its
/// branch and the record so the session can be restored later.
pub fn remove_record_worktree(record: &crate::config::SessionRecord) {
    if record.use_worktree {
        remove_worktree(&record.project_path, &record_worktree_dir(record));
    }
}

fn remove_worktree(project_path: &str, wt_path: &Path) {
    if wt_path.exists() {
        let _ = Command::new("git")
            .args(["-C", project_path, "worktree", "remove", "--force"])
            .arg(wt_path)
            .output();
    }
    // Prune regardless, in case the dir was already removed but git still
    // tracks it.
    let _ = Command::new("git")
        .args(["-C", project_path, "worktree", "prune"])
        .output();
}

/// Recreate a record's missing worktree at its old path from the session
/// branch. The path is what agents key their conversations by, so the
/// recreated session resumes the old one.
pub fn restore_record_worktree(
    record: &crate::config::SessionRecord,
    copy_patterns: &[String],
    setup_commands: &[String],
) -> Result<()> {
    restore_worktree(
        &record.project_path,
        &record_worktree_dir(record),
        &record_branch(record),
        copy_patterns,
        setup_commands,
    )
}

fn restore_worktree(
    project_path: &str,
    wt_path: &Path,
    branch: &str,
    copy_patterns: &[String],
    setup_commands: &[String],
) -> Result<()> {
    if let Some(parent) = wt_path.parent() {
        fs::create_dir_all(parent)?;
    }
    // Drop git's stale entry for a worktree removed by hand, which would
    // otherwise block re-adding it at the same path.
    let _ = Command::new("git")
        .args(["-C", project_path, "worktree", "prune"])
        .output();
    let output = Command::new("git")
        .args(["-C", project_path, "worktree", "add"])
        .arg(wt_path)
        .arg(branch)
        .output()?;
    if !output.status.success() {
        bail!(
            "Failed to recreate worktree: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    prepare_worktree(
        project_path,
        &wt_path.to_string_lossy(),
        copy_patterns,
        setup_commands,
    )
}

/// Copy the `.claude/` folder and the configured patterns into a fresh
/// worktree, then run the project's setup commands in it.
fn prepare_worktree(
    project_path: &str,
    worktree_path: &str,
    copy_patterns: &[String],
    setup_commands: &[String],
) -> Result<()> {
    let mut all_patterns = vec![".claude/***".to_string()];
    all_patterns.extend_from_slice(copy_patterns);
    copy_patterns_to_worktree(project_path, worktree_path, &all_patterns);

    for cmd in setup_commands {
        let output = Command::new("sh")
            .args(["-c", cmd])
            .current_dir(worktree_path)
            .output()?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("Setup command failed: {stderr}\nCommand: {cmd}");
        }
    }
    Ok(())
}

fn ensure_agent_installed(agent: AgentKind) -> Result<()> {
    let found = Command::new("which")
        .arg(agent.id())
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !found {
        bail!("'{}' not found in PATH", agent.id());
    }
    Ok(())
}

/// Whether the agent has a prior conversation for `work_dir` that its resume
/// flag can pick up. Resuming without one makes the agent exit right away,
/// which takes its terminal down with it.
fn has_resumable_session(agent: AgentKind, work_dir: &str) -> bool {
    let Some(home) = dirs::home_dir() else {
        return false;
    };
    match agent {
        AgentKind::Claude => dir_has_jsonl(&claude_project_dir(&home, work_dir)),
        AgentKind::Pi => {
            let key = format!("-{}-", format!("{work_dir}/").replace('/', "-"));
            dir_has_jsonl(&home.join(".pi/agent/sessions").join(key))
        }
        AgentKind::Codex => Command::new("grep")
            .args([
                "-rlF",
                "--include=*.jsonl",
                &format!("\"cwd\":\"{work_dir}\""),
            ])
            .arg(home.join(".codex/sessions"))
            .output()
            .is_ok_and(|o| !o.stdout.is_empty()),
    }
}

/// Whether a recreated session has a conversation to resume. A Claude
/// session with a known id resumes only that conversation; otherwise any in
/// its directory.
fn can_resume(agent: AgentKind, work_dir: &str, record: &crate::config::SessionRecord) -> bool {
    match (agent, &record.claude_session_id) {
        (AgentKind::Claude, Some(id)) => dirs::home_dir().is_some_and(|home| {
            claude_project_dir(&home, work_dir)
                .join(format!("{id}.jsonl"))
                .exists()
        }),
        _ => has_resumable_session(agent, work_dir),
    }
}

/// When the session's agent last exchanged a message (a prompt or a turn,
/// not an attach), as Unix seconds. Claude sessions only.
pub fn last_active(session_name: &str) -> Option<u64> {
    if session_agent(session_name) != AgentKind::Claude {
        return None;
    }
    let work_dir = session_work_dir(session_name)?;
    let home = dirs::home_dir()?;
    let newest = fs::read_dir(claude_project_dir(&home, &work_dir))
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|x| x == "jsonl"))
        .max_by_key(|entry| entry.metadata().and_then(|m| m.modified()).ok())?;
    last_message_time(&newest.path())
}

/// The timestamp of the last user or assistant message in a transcript. Only
/// the file's tail is read; Claude also appends bookkeeping entries at other
/// times, so the file's mtime says nothing about work.
fn last_message_time(path: &Path) -> Option<u64> {
    use std::io::{Read, Seek, SeekFrom};
    const TAIL: u64 = 256 * 1024;
    let mut file = fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(TAIL))).ok()?;
    let mut tail = String::new();
    file.read_to_string(&mut tail).ok()?;
    tail.lines().rev().find_map(|line| {
        let entry: serde_json::Value = serde_json::from_str(line).ok()?;
        if !matches!(entry["type"].as_str(), Some("user" | "assistant")) {
            return None;
        }
        parse_utc_timestamp(entry["timestamp"].as_str()?)
    })
}

/// Unix seconds of an RFC 3339 UTC timestamp (`2026-10-13T14:29:16.123Z`).
fn parse_utc_timestamp(text: &str) -> Option<u64> {
    let (date, time) = text.split_once('T')?;
    let mut date = date.split('-').map(|p| p.parse::<i64>().ok());
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let mut time = time.trim_end_matches('Z').split(':');
    let hour: i64 = time.next()?.parse().ok()?;
    let minute: i64 = time.next()?.parse().ok()?;
    let second: i64 = time.next()?.split('.').next()?.parse().ok()?;
    // Days since 1970-01-01 (Howard Hinnant's days_from_civil).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + hour * 3_600 + minute * 60 + second).ok()
}

/// Where Claude keeps the transcripts of conversations run in `work_dir`.
fn claude_project_dir(home: &Path, work_dir: &str) -> PathBuf {
    let key: String = work_dir
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    home.join(".claude/projects").join(key)
}

/// The Claude conversation file a session runs (or last ran): the one recorded
/// for it, else the newest in its folder (the Coordinator keeps no record).
pub fn conversation_file(cm_name: &str) -> Option<PathBuf> {
    let home = dirs::home_dir()?;
    let record = crate::config::load_sessions().remove(cm_name);
    let work_dir = match &record {
        Some(r) if r.use_worktree => record_worktree_dir(r).to_string_lossy().to_string(),
        Some(r) => r.project_path.clone(),
        None if cm_name == COORDINATOR => crate::config::base_dir()
            .join("coordinator")
            .to_string_lossy()
            .to_string(),
        None => session_work_dir(cm_name)?,
    };
    let dir = claude_project_dir(&home, &work_dir);
    let recorded = record
        .and_then(|r| r.claude_session_id)
        .map(|id| dir.join(format!("{id}.jsonl")))
        .filter(|f| f.exists());
    recorded.or_else(|| {
        fs::read_dir(&dir)
            .ok()?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
            .max_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok())
    })
}

fn dir_has_jsonl(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|mut entries| {
        entries.any(|e| e.is_ok_and(|e| e.path().extension().is_some_and(|x| x == "jsonl")))
    })
}

/// Recreate a session from a saved record (e.g. after a reboot) under the
/// record's own `cm_name` in its existing worktree; does NOT send an
/// initial prompt.
pub fn recreate_session(cm_name: &str, record: &crate::config::SessionRecord) -> Result<String> {
    if record_worktree_missing(record) {
        bail!("worktree no longer exists");
    }
    let work_dir = if record.use_worktree {
        record_worktree_dir(record).to_string_lossy().to_string()
    } else {
        record.project_path.clone()
    };

    let agent = record.agent_kind();
    ensure_agent_installed(agent)?;

    // Always install the showrunner skills
    install_agent_skills(agent, &work_dir);

    let session_branch = (record.use_worktree && !is_main_session(&record.session_name))
        .then(|| record_branch(record));

    let system_prompt = build_base_system_prompt(
        cm_name,
        &record.project_name,
        &record.task_branch,
        session_branch.as_deref(),
        is_main_session(&record.session_name),
    );

    let resume = can_resume(agent, &work_dir, record);
    let rc_name = record.remote_control.then(|| {
        remote_control_name(
            &record.project_name,
            &record.task_name,
            &record.session_name,
        )
    });
    let agent_cmd = build_agent_command(
        agent,
        &work_dir,
        Some(&system_prompt),
        None,
        resume,
        rc_name.as_deref(),
        record.claude_session_id.as_deref(),
    );

    launch(Launch {
        cm_name,
        work_dir: &work_dir,
        command: &agent_cmd,
        agent,
        project_path: &record.project_path,
        task_branch: Some(&record.task_branch),
        worktree_path: record.use_worktree.then_some(work_dir.as_str()),
        claude_session_id: record.claude_session_id.as_deref(),
    })?;

    Ok(cm_name.to_string())
}

/// Type text into the session's agent. If `submit` is true, also presses
/// Enter; otherwise the text is left in its input box as a draft.
pub fn send_text(session_name: &str, text: &str, submit: bool) -> Result<()> {
    let terminal = session_terminal_required(session_name)?;
    if submit {
        hc::send(&terminal.address, text, None)?;
    } else {
        hc::paste(&terminal, text)?;
    }
    Ok(())
}

/// The last `lines` lines (including scrollback) of a session's agent
/// terminal as plain text, plus its width in columns.
pub fn capture_output(session_name: &str, lines: usize) -> Option<(String, usize)> {
    let terminal = session_terminal(session_name)?;
    let text = hc::read(&terminal.address, lines).ok()?;
    Some((text, terminal.cols.into()))
}

/// The last `lines` lines (including scrollback) of a session's agent
/// terminal as plain text.
pub fn capture_output_plain(session_name: &str, lines: usize) -> Option<String> {
    let terminal = session_terminal(session_name)?;
    hc::read(&terminal.address, lines).ok()
}

/// Press one key (`enter`, `esc`, `up`, `1`, …) in the session's agent.
/// `Enter`/`Escape` spellings are accepted too.
pub fn send_key(session_name: &str, key: &str) -> Result<()> {
    let terminal = session_terminal_required(session_name)?;
    let key = match key.to_lowercase().as_str() {
        "escape" => "esc".to_string(),
        other => other.to_string(),
    };
    hc::keys(&terminal.address, &[&key])
}

/// Attach to a session's agent, or to a "Run" terminal by its `cmrun-` name.
pub fn attach_session(name: &str) -> Result<()> {
    let terminal = session_terminal(name)
        .or_else(|| run_terminal(name))
        .with_context(|| format!("{name} is not running"))?;
    hc::attach(&terminal.address)
}

/// Attach to the session's shell terminal.
pub fn attach_terminal_window(session_name: &str) -> Result<()> {
    let terminal = terminal_windows(session_name)
        .into_iter()
        .next()
        .with_context(|| format!("{session_name} has no terminal"))?;
    hc::attach(&terminal.address)
}

fn terminal_windows(session_name: &str) -> Vec<hc::Terminal> {
    hc::list(&[(LABEL_TERMINAL, session_name)]).unwrap_or_default()
}

/// Number of shell terminals open for a session.
pub fn count_terminal_windows(session_name: &str) -> usize {
    terminal_windows(session_name).len()
}

/// Open a shell terminal for the session rooted at `work_dir`.
pub fn create_terminal_window(session_name: &str, work_dir: &str) -> Result<()> {
    let (space, tab) = session_herdr_ids(session_name);
    hc::run(
        work_dir,
        None,
        &[
            (LABEL_TERMINAL, session_name),
            (LABEL_HERDR_SPACE, &space),
            (LABEL_HERDR_TAB, &tab),
        ],
    )?;
    Ok(())
}

/// Name of the terminal hosting the run command for `label`. Shared by the
/// launcher and the UI so an item can find its own run terminal. The `cmrun-`
/// prefix is deliberately unparseable by `from_name`.
pub fn run_session_name(label: &str) -> String {
    format!("cmrun-{}", sanitize(label))
}

fn run_terminal(name: &str) -> Option<hc::Terminal> {
    hc::list(&[(LABEL_RUN, name)]).ok()?.into_iter().next()
}

/// Live run terminals mapped to whether their command is still executing
/// (`true`) versus having dropped to its shell (`false`, i.e. the command
/// finished).
pub fn list_run_sessions() -> HashMap<String, bool> {
    hc::list(&[])
        .unwrap_or_default()
        .into_iter()
        .filter_map(|t| {
            let name = t.label(LABEL_RUN)?.to_string();
            let active = t
                .foreground
                .as_ref()
                .is_some_and(|f| !is_shell_command(&f.name) || f.argv.iter().any(|a| a == "-c"));
            Some((name, active))
        })
        .collect()
}

/// Whether `cmd` (a foreground process name) is a shell: running the command
/// line (`sh -c`), or, once it finished, the interactive keep-alive shell.
fn is_shell_command(cmd: &str) -> bool {
    matches!(
        cmd.trim_start_matches('-'),
        "sh" | "bash" | "zsh" | "fish" | "dash" | "ksh" | "tcsh" | "csh"
    )
}

/// Launch `command` in a dedicated run terminal rooted at `work_dir` and
/// return its name. A prior run terminal of the same name is replaced so "Run"
/// always starts fresh. The shell stays alive after the command exits so its
/// output (and any error) remains visible on attach.
/// It shows in Herdr as a tab of `space`.
pub fn run_command_session(
    label: &str,
    work_dir: &str,
    command: &str,
    space: &str,
) -> Result<String> {
    let name = run_session_name(label);
    kill_session_only(&name)?;
    let shell_cmd = format!("{command}; exec \"${{SHELL:-/bin/sh}}\"");
    hc::run(
        work_dir,
        Some(&shell_cmd),
        &[
            (LABEL_RUN, &name),
            (LABEL_HERDR_SPACE, space),
            (LABEL_HERDR_TAB, &name),
        ],
    )?;
    Ok(name)
}

fn new_claude_session_id(agent: AgentKind) -> Option<String> {
    (agent == AgentKind::Claude).then(|| uuid::Uuid::new_v4().to_string())
}

/// The Claude conversation id a session was created with, for its record.
pub fn claude_session_id(cm_name: &str) -> Option<String> {
    session_label(cm_name, LABEL_CLAUDE_SESSION)
}

/// The status the session's agent reports itself (OSC 7501; Claude Code does).
pub fn reported_status(session_name: &str) -> Option<SessionStatus> {
    session_terminal(session_name).and_then(|t| status_of(&t))
}

fn status_of(terminal: &hc::Terminal) -> Option<SessionStatus> {
    Some(match terminal.status.as_ref()?.state.as_str() {
        "working" => SessionStatus::Running,
        "blocked" | "error" => SessionStatus::WaitingForPermission,
        _ => SessionStatus::WaitingForInput,
    })
}

/// How a turn started by [`send_and_wait`] ended.
pub enum TurnEnd {
    Done,
    /// Blocked on a dialog or question, or failed: the person is needed.
    NeedsUser,
    TimedOut,
    NotStarted,
}

/// Submit `text` and wait up to `timeout_secs` for the turn it starts. `None`
/// (nothing sent) when the agent doesn't report its status, so hc can't tell
/// when a turn ends.
pub fn send_and_wait(session_name: &str, text: &str, timeout_secs: u64) -> Result<Option<TurnEnd>> {
    let terminal = session_terminal_required(session_name)?;
    if terminal.status.is_none() {
        return Ok(None);
    }
    let Some(wait) = hc::send(&terminal.address, text, Some(timeout_secs))?.wait else {
        return Ok(Some(TurnEnd::Done));
    };
    Ok(Some(if wait.reason == "not_started" {
        TurnEnd::NotStarted
    } else if !wait.ended {
        TurnEnd::TimedOut
    } else if matches!(wait.status.as_deref(), Some("blocked" | "error")) {
        TurnEnd::NeedsUser
    } else {
        TurnEnd::Done
    }))
}

/// The session a terminal belongs to: the one whose agent it runs, or whose
/// shell terminal it is.
pub fn session_of_terminal(address: &str) -> Option<String> {
    let terminal = hc::get(address).ok()?;
    terminal
        .label(LABEL_SESSION)
        .or(terminal.label(LABEL_TERMINAL))
        .map(str::to_string)
}

/// The agent running in a session.
pub fn session_agent(session_name: &str) -> AgentKind {
    session_label(session_name, LABEL_AGENT)
        .and_then(|id| AgentKind::from_id(&id))
        .unwrap_or_default()
}

/// The Remote Control session name, `<machine> · <project> / <task>[ / <session>]`.
pub fn remote_control_name(project_name: &str, task_name: &str, session_name: &str) -> String {
    let machine = crate::config::Config::load()
        .ok()
        .and_then(|c| c.machine_name)
        .unwrap_or_else(crate::app::detect_hostname);
    format_remote_control_name(&machine, project_name, task_name, session_name)
}

/// Connect a running Claude session to Remote Control under `name`.
pub fn connect_remote_control(session_name: &str, name: &str) -> Result<()> {
    send_text(session_name, &format!("/remote-control {name}"), true)
}

/// Disconnect a running Claude session from Remote Control: `/remote-control`
/// on a connected session opens a menu whose first entry is "Disconnect".
pub fn disconnect_remote_control(session_name: &str) -> Result<()> {
    send_text(session_name, "/remote-control", true)?;
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let terminal = session_terminal_required(session_name)?;
    hc::keys(&terminal.address, &["up", "up", "enter"])
}

fn format_remote_control_name(
    machine: &str,
    project_name: &str,
    task_name: &str,
    session_name: &str,
) -> String {
    let mut name = format!("{machine} · {project_name}");
    if !is_adhoc_marker(task_name) {
        name.push_str(&format!(" / {task_name}"));
    }
    if !is_main_session(session_name) {
        name.push_str(&format!(" / {session_name}"));
    }
    name
}

/// Assemble the shell command that launches (or resumes) the agent for a
/// session. `system_prompt` is the session-context briefing — present for task
/// sessions, absent for adhoc ones; for Claude it also implies loading the
/// showrunner plugin. Agents without a system-prompt flag get it prepended to
/// the first message instead.
fn build_agent_command(
    agent: AgentKind,
    work_dir: &str,
    system_prompt: Option<&str>,
    initial_prompt: Option<&str>,
    resume: bool,
    remote_control_name: Option<&str>,
    claude_session_id: Option<&str>,
) -> String {
    match agent {
        AgentKind::Claude => {
            let mut cmd = String::from("claude --dangerously-skip-permissions");
            match (resume, claude_session_id) {
                (true, Some(id)) => cmd.push_str(&format!(" --resume {id}")),
                (true, None) => cmd.push_str(" --continue"),
                (false, Some(id)) => cmd.push_str(&format!(" --session-id {id}")),
                (false, None) => {}
            }
            if let Some(name) = remote_control_name {
                cmd.push_str(&format!(" --remote-control {}", shell_escape(name)));
            }
            cmd.push_str(&format!(
                " --plugin-dir {}",
                shell_escape(&showrunner_plugin_path(work_dir))
            ));
            if let Some(sp) = system_prompt {
                cmd.push_str(&format!(" --append-system-prompt {}", shell_escape(sp)));
            }
            if let Some(prompt) = initial_prompt {
                cmd.push(' ');
                cmd.push_str(&shell_escape(prompt));
            }
            cmd
        }
        AgentKind::Codex => {
            // Codex shows a per-directory trust dialog on first launch, even
            // in yolo mode — pre-trust the work dir so sessions never stall.
            ensure_codex_trust(work_dir);
            let mut cmd = String::from("codex");
            if resume {
                // cwd-scoped: resumes the most recent session for this work dir.
                cmd.push_str(" resume --last");
            }
            cmd.push_str(" --dangerously-bypass-approvals-and-sandbox");
            if !resume {
                let prompt = match (system_prompt, initial_prompt) {
                    (Some(sp), Some(p)) => Some(format!("{sp}\n\n{p}")),
                    (Some(sp), None) => Some(sp.to_string()),
                    (None, p) => p.map(str::to_string),
                };
                if let Some(prompt) = prompt {
                    cmd.push(' ');
                    cmd.push_str(&shell_escape(&prompt));
                }
            }
            cmd
        }
        AgentKind::Pi => {
            // Pi has no per-command approvals; `--approve` pre-trusts the
            // project-local files we inject (.agents/skills) for this run so
            // the one-time trust dialog never blocks the session.
            let mut cmd = String::from("pi --approve");
            if resume {
                // cwd-scoped: continues the most recent session for this work dir.
                cmd.push_str(" --continue");
            }
            if let Some(sp) = system_prompt {
                cmd.push_str(&format!(" --append-system-prompt {}", shell_escape(sp)));
            }
            if let Some(prompt) = initial_prompt {
                cmd.push(' ');
                cmd.push_str(&shell_escape(prompt));
            }
            cmd
        }
    }
}

/// Ensure `work_dir` is marked trusted in `~/.codex/config.toml`, appending a
/// `[projects."<dir>"]` entry if missing (a `-c` override does not skip the
/// trust dialog; the config file entry does).
fn ensure_codex_trust(work_dir: &str) {
    let Some(home) = dirs::home_dir() else {
        return;
    };
    let config_path = home.join(".codex").join("config.toml");
    let content = fs::read_to_string(&config_path).unwrap_or_default();
    let header = format!("[projects.\"{work_dir}\"]");
    if content.contains(&header) {
        return;
    }
    let _ = fs::create_dir_all(config_path.parent().unwrap());
    let mut updated = content;
    if !updated.is_empty() && !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str(&format!("\n{header}\ntrust_level = \"trusted\"\n"));
    let _ = fs::write(&config_path, updated);
}

/// Fallback paths for cleaning up a session whose terminal is already gone
/// and its labels are unavailable.
pub struct SessionCleanupInfo {
    pub project_path: String,
    pub worktree_path: String,
    /// The branch checked out in the worktree (e.g. "task-branch-session-name").
    /// If not provided, it will be derived from the worktree before removal.
    pub branch_name: Option<String>,
    /// The task branch, which is never deleted (the main session has it checked out).
    pub task_branch: Option<String>,
}

pub fn kill_session(name: &str) -> Result<()> {
    kill_session_with_fallback(name, None)
}

/// End the session's agent, leaving its shell terminals, worktree and record.
pub fn end_agent(cm_name: &str) {
    if let Some(terminal) = session_terminal(cm_name) {
        hc::kill(&terminal.address);
    }
}

/// End the session's terminals only — leave worktrees, branches, and session
/// records intact. Used when archiving a task so the session can be recreated
/// later. Also ends run terminals, by their `cmrun-` name.
pub fn kill_session_only(name: &str) -> Result<()> {
    let terminals = [
        hc::list_all(&[(LABEL_SESSION, name)])?,
        hc::list(&[(LABEL_TERMINAL, name)])?,
        hc::list_all(&[(LABEL_RUN, name)])?,
    ];
    for terminal in terminals.iter().flatten() {
        hc::kill(&terminal.address);
    }
    Ok(())
}

pub fn kill_session_with_fallback(name: &str, fallback: Option<SessionCleanupInfo>) -> Result<()> {
    // Labels go with the terminal: read them before the kill.
    let terminal = session_terminal(name);
    let label = |key| {
        terminal
            .as_ref()
            .and_then(|t| t.label(key))
            .map(str::to_string)
    };
    let project_path =
        label(LABEL_PROJECT_PATH).or_else(|| fallback.as_ref().map(|f| f.project_path.clone()));
    let worktree_path =
        label(LABEL_WORKTREE_PATH).or_else(|| fallback.as_ref().map(|f| f.worktree_path.clone()));
    let task_branch =
        label(LABEL_TASK_BRANCH).or_else(|| fallback.as_ref().and_then(|f| f.task_branch.clone()));

    kill_session_only(name)?;

    // Clean up worktree and its branch if applicable
    if let (Some(proj_path), Some(wt_path)) = (project_path, worktree_path) {
        // Get the branch name before removing the worktree
        let branch = Command::new("git")
            .args(["-C", &wt_path, "rev-parse", "--abbrev-ref", "HEAD"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .or_else(|| fallback.and_then(|f| f.branch_name));

        if Path::new(&wt_path).exists() {
            let _ = Command::new("git")
                .args(["-C", &proj_path, "worktree", "remove", "--force", &wt_path])
                .output();
        }

        // Prune stale worktree references so git no longer considers the branch checked out
        let _ = Command::new("git")
            .args(["-C", &proj_path, "worktree", "prune"])
            .output();

        // Delete the worktree branch — never the task branch, which the main
        // session has checked out.
        if let Some(branch_name) = branch {
            if !branch_name.is_empty()
                && branch_name != "main"
                && branch_name != "master"
                && Some(&branch_name) != task_branch.as_ref()
            {
                let _ = Command::new("git")
                    .args(["-C", &proj_path, "branch", "-D", &branch_name])
                    .output();
            }
        }
    }

    Ok(())
}

/// Copy specific file patterns from the project into a new worktree.
/// Patterns can be files (`.env`) or directories (`build/`).
fn copy_patterns_to_worktree(project_path: &str, worktree_path: &str, patterns: &[String]) {
    let src = if project_path.ends_with('/') {
        project_path.to_string()
    } else {
        format!("{project_path}/")
    };

    let dst = if worktree_path.ends_with('/') {
        worktree_path.to_string()
    } else {
        format!("{worktree_path}/")
    };

    let mut args = vec!["-a".to_string()];
    for pattern in patterns {
        args.push("--include".to_string());
        args.push(pattern.to_string());
    }
    // Exclude everything not matched
    args.push("--exclude".to_string());
    args.push("*".to_string());
    args.push(src);
    args.push(dst);

    let _ = Command::new("rsync")
        .args(&args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
}

/// Build the base system prompt that all sessions receive. `worktree_branch` is
/// the session's own branch, or `None` for the main session (which works on the
/// task branch) and for sessions running without a worktree.
fn build_base_system_prompt(
    cm_name: &str,
    project_name: &str,
    task_branch: &str,
    worktree_branch: Option<&str>,
    is_main: bool,
) -> String {
    let mut prompt = format!(
        "You have been spawned as a session agent by Showrunner, a multi-agent task management tool.\n\
         \n\
         - Project: {project_name}\n\
         - Task branch: {task_branch}\n"
    );
    if let Some(wt_branch) = worktree_branch {
        prompt.push_str(&format!(
            "- Worktree branch: {wt_branch}\n\
             - You are on your own branch; the task branch is checked out in the task's\n  \
             main session worktree, so never check it out here — merge into it instead\n  \
             (the `commit-push-task` skill does this correctly)\n"
        ));
    } else if is_main {
        prompt.push_str(
            "- You are the task's main session and work on the task branch directly:\n  \
             commit here, there is no merge step\n",
        );
    }
    prompt.push_str(&format!(
        "- PRs should always be opened from the task branch: {task_branch}\n\
         - Other agents may be working on the same task in parallel\n\
         - The `showrunner` CLI lets you list, create and manage other tasks and\n  \
         sessions, and ask an agent in another session a question — see the\n  \
         `manage-sessions` skill"
    ));
    if is_main {
        prompt.push_str(
            "\n- If the task's name, branch or your prompt points to a Linear ticket and\n  \
             `showrunner list` shows none linked to this task, link it with\n  \
             `showrunner task set-linear`",
        );
    }
    if worktree_branch.is_some() {
        prompt.push_str("\n- NEVER push the worktree branch unless explicitly told to do so");
    }
    let (space, tab) = session_herdr_ids(cm_name);
    prompt.push_str(&format!(
        "\n- The person may queue ideas for this task in the Herdr app's Ideas panel: see\n  \
         the `idea-queue` skill when they mention their ideas or the queue\n\
         - When you need the person to do something themselves (decide, approve, log in,\n  \
         review, run a prod command), add it to their todo list: see the `user-todos` skill\n\
         - You run in a herdr-core terminal shown in the Herdr app. Start long-running\n  \
         commands the person may want to watch (dev servers, watchers, long test runs)\n  \
         in a terminal beside you instead of in the background:\n  \
         `hc run --bg --label herdr.space={space} --label herdr.tab={tab} -- <command>`\n  \
         (it prints the terminal's address, e.g. t7); read its output with\n  \
         `hc read <address>`, stop it with `hc kill <address>`"
    ));
    prompt
}

/// Build the combined initial prompt from startup skills and optional user prompt.
/// Returns `None` if both are empty.
fn build_initial_prompt(
    startup_skills: &[String],
    user_prompt: Option<&str>,
    agent: AgentKind,
) -> Option<String> {
    let has_skills = !startup_skills.is_empty();
    let has_prompt = user_prompt.is_some_and(|p| !p.is_empty());

    if !has_skills && !has_prompt {
        return None;
    }

    if !has_skills {
        return user_prompt.map(String::from);
    }

    let skills_list: String = startup_skills
        .iter()
        .enumerate()
        .map(|(i, s)| format!("{}. {s}", i + 1))
        .collect::<Vec<_>>()
        .join("\n");

    // Claude runs these via its Skill tool; other agents get the list as-is
    // (skills they discover are invoked by name, unknown ones are skipped).
    let how = match agent {
        AgentKind::Claude => "(one at a time, using the Skill tool)",
        _ => "(one at a time; skip any that aren't available to you)",
    };

    if !has_prompt {
        return Some(format!(
            "Run these startup skills first {how}:\n{skills_list}"
        ));
    }

    Some(format!(
        "Run these startup skills first {how}, then proceed with the task below:\n\
         {skills_list}\n\n\
         Task: {}",
        user_prompt.unwrap()
    ))
}

// Embedded showrunner plugin files (see showrunner-plugin/ at repo root).
const PLUGIN_MANIFEST: &str = include_str!("../showrunner-plugin/.claude-plugin/plugin.json");
const PLUGIN_SKILL_COMMIT_PUSH_TASK: &str =
    include_str!("../showrunner-plugin/skills/commit-push-task/SKILL.md");
const PLUGIN_SKILL_IDEA_QUEUE: &str =
    include_str!("../showrunner-plugin/skills/idea-queue/SKILL.md");
const PLUGIN_SKILL_USER_TODOS: &str =
    include_str!("../showrunner-plugin/skills/user-todos/SKILL.md");
const PLUGIN_SKILL_MANAGE_SESSIONS: &str =
    include_str!("../showrunner-plugin/skills/manage-sessions/SKILL.md");

/// Filesystem path to the installed showrunner plugin directory inside `work_dir`.
/// This is the path passed to `claude --plugin-dir`.
fn showrunner_plugin_path(work_dir: &str) -> String {
    Path::new(work_dir)
        .join(".claude")
        .join("plugins")
        .join("showrunner")
        .to_string_lossy()
        .to_string()
}

/// Install the showrunner skills in whatever form the agent discovers them:
/// a Claude Code plugin for Claude, plain SKILL.md folders under
/// `.agents/skills/` (the cross-agent location) for everyone else.
fn install_agent_skills(agent: AgentKind, work_dir: &str) {
    if agent.supports_plugin_dir() {
        install_showrunner_plugin(work_dir);
    } else {
        install_agents_dir_skills(work_dir);
    }
}

/// Install the two showrunner skills as plain SKILL.md folders under
/// `<work_dir>/.agents/skills/`, which codex (and pi) scan from the cwd up.
fn install_agents_dir_skills(work_dir: &str) {
    let skills_dir = Path::new(work_dir).join(".agents").join("skills");
    for (name, content) in [
        ("commit-push-task", PLUGIN_SKILL_COMMIT_PUSH_TASK),
        ("manage-sessions", PLUGIN_SKILL_MANAGE_SESSIONS),
        ("idea-queue", PLUGIN_SKILL_IDEA_QUEUE),
        ("user-todos", PLUGIN_SKILL_USER_TODOS),
    ] {
        let dir = skills_dir.join(name);
        let _ = fs::create_dir_all(&dir);
        let _ = fs::write(dir.join("SKILL.md"), content);
    }
    install_herdr_skills(&skills_dir, herdr_skills());
    // Exclude only our own skill folders so a repo's own .agents/skills stay
    // visible to git.
    add_git_excludes(
        work_dir,
        &[
            ".agents/skills/commit-push-task/",
            ".agents/skills/manage-sessions/",
            ".agents/skills/idea-queue/",
            ".agents/skills/user-todos/",
            ".agents/skills/hc/",
            ".agents/skills/herdr-app/",
        ],
    );
}

/// Install the bundled showrunner plugin into the work directory's
/// `.claude/plugins/showrunner/`. The plugin is loaded at session start via
/// `claude --plugin-dir <path>` (see `showrunner_plugin_path`).
fn install_showrunner_plugin(work_dir: &str) {
    // Remove the update-task-context skill that older versions installed
    // (standalone under `.claude/skills/` and inside the plugin) — the shared
    // task context concept no longer exists.
    let legacy_skill_dir = Path::new(work_dir)
        .join(".claude")
        .join("skills")
        .join("update-task-context");
    let _ = fs::remove_dir_all(&legacy_skill_dir);

    // Remove the plugin installed under its pre-rename name (claude-manager).
    let _ = fs::remove_dir_all(
        Path::new(work_dir)
            .join(".claude")
            .join("plugins")
            .join("claude-manager"),
    );

    let plugin_dir = PathBuf::from(showrunner_plugin_path(work_dir));
    // Also drop skills removed in later versions.
    for stale in ["update-task-context", "stacked-pr"] {
        let _ = fs::remove_dir_all(plugin_dir.join("skills").join(stale));
    }

    let _ = fs::create_dir_all(plugin_dir.join(".claude-plugin"));
    let _ = fs::create_dir_all(plugin_dir.join("skills").join("commit-push-task"));
    let _ = fs::create_dir_all(plugin_dir.join("skills").join("manage-sessions"));
    let _ = fs::create_dir_all(plugin_dir.join("skills").join("idea-queue"));
    let _ = fs::write(
        plugin_dir
            .join("skills")
            .join("idea-queue")
            .join("SKILL.md"),
        PLUGIN_SKILL_IDEA_QUEUE,
    );
    let _ = fs::create_dir_all(plugin_dir.join("skills").join("user-todos"));
    let _ = fs::write(
        plugin_dir
            .join("skills")
            .join("user-todos")
            .join("SKILL.md"),
        PLUGIN_SKILL_USER_TODOS,
    );

    let _ = fs::write(
        plugin_dir.join(".claude-plugin").join("plugin.json"),
        PLUGIN_MANIFEST,
    );
    let _ = fs::create_dir_all(plugin_dir.join("hooks"));
    let _ = fs::write(plugin_dir.join("hooks").join("hooks.json"), plugin_hooks());
    let _ = fs::write(
        plugin_dir
            .join("skills")
            .join("commit-push-task")
            .join("SKILL.md"),
        PLUGIN_SKILL_COMMIT_PUSH_TASK,
    );
    let _ = fs::write(
        plugin_dir
            .join("skills")
            .join("manage-sessions")
            .join("SKILL.md"),
        PLUGIN_SKILL_MANAGE_SESSIONS,
    );
    install_herdr_skills(&plugin_dir.join("skills"), herdr_skills());

    // Git-ignore the locally installed plugin via .git/info/exclude.
    add_git_excludes(work_dir, &[".claude/plugins/showrunner/"]);
}

/// The plugin's Claude hooks: when a conversation starts (a new session,
/// `/clear`, `/resume`) the session record follows it, so a recreated session
/// resumes the conversation it last had. The binary creating the session runs
/// it, not whichever `showrunner` the PATH has.
fn plugin_hooks() -> String {
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| "showrunner".to_string());
    let command = format!("{} session set-conversation --hook", shell_escape(&exe));
    serde_json::to_string_pretty(&serde_json::json!({
        "hooks": {
            "SessionStart": [{ "hooks": [{ "type": "command", "command": command }] }]
        }
    }))
    .unwrap_or_default()
}

/// Add entries to the repo's `.git/info/exclude`, skipping any already
/// present. Git only reads `info/exclude` from the COMMON git dir — a linked
/// worktree's own `worktrees/<name>/info/exclude` is ignored — so resolve the
/// common dir; the slash-anchored patterns then apply to the project dir and
/// every worktree alike.
fn add_git_excludes(work_dir: &str, exclude_entries: &[&str]) {
    let real_git_dir = Command::new("git")
        .args([
            "-C",
            work_dir,
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
        ])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()));
    if let Some(gd) = real_git_dir {
        let info_dir = gd.join("info");
        let _ = fs::create_dir_all(&info_dir);
        let exclude_path = info_dir.join("exclude");
        let mut content = fs::read_to_string(&exclude_path).unwrap_or_default();
        let mut changed = false;
        for entry in exclude_entries {
            if !content.lines().any(|l| l.trim() == *entry) {
                if !content.ends_with('\n') && !content.is_empty() {
                    content.push('\n');
                }
                content.push_str(entry);
                content.push('\n');
                changed = true;
            }
        }
        if changed {
            let _ = fs::write(&exclude_path, content);
        }
    }
}

/// Check if a worktree has uncommitted changes.
pub fn worktree_is_dirty(worktree_path: &str) -> bool {
    Command::new("git")
        .args(["-C", worktree_path, "status", "--porcelain"])
        .output()
        .map(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty())
        .unwrap_or(false)
}

/// Generate a default commit message: "<session_name>-<N>" where N increments.
pub fn next_commit_message(worktree_path: &str, session_name: &str) -> String {
    let count = Command::new("git")
        .args(["-C", worktree_path, "rev-list", "--count", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .parse::<u32>()
                .ok()
        })
        .unwrap_or(0);

    format!("{session_name}-{count}")
}

/// Stage all changes and commit.
pub fn commit_all(worktree_path: &str, message: &str) -> Result<()> {
    let output = Command::new("git")
        .args(["-C", worktree_path, "add", "-A"])
        .output()?;
    if !output.status.success() {
        bail!("Failed to stage changes");
    }

    let output = Command::new("git")
        .args(["-C", worktree_path, "commit", "-m", message])
        .output()?;
    if !output.status.success() {
        bail!("Failed to commit");
    }

    Ok(())
}

/// Rebase a session's worktree branch onto the task branch to pull in latest changes.
/// Pull latest main and rebase the task branch onto it.
pub fn push_branch(project_path: &str, branch: &str) -> Result<String> {
    if branch.is_empty() || branch == "main" || branch == "master" {
        bail!("Refusing to push protected branch '{branch}'");
    }

    let output = Command::new("git")
        .args([
            "-C",
            project_path,
            "push",
            "--force-with-lease",
            "-u",
            "origin",
            branch,
        ])
        .output()?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("Push failed: {stderr}");
    }

    Ok(format!("Pushed {branch} to origin"))
}

pub fn update_task_branch(project_path: &str, branch: &str, base_branch: &str) -> Result<String> {
    // Fetch latest base branch from origin (always updates origin/<base>).
    let _ = Command::new("git")
        .args(["-C", project_path, "fetch", "origin", base_branch])
        .output();

    // Pick the rebase target: prefer origin/<base> if it resolves, else local <base>.
    let remote_ref = format!("origin/{base_branch}");
    let has_remote = Command::new("git")
        .args(["-C", project_path, "rev-parse", "--verify", &remote_ref])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    // Fast-forward the local <base> ref to origin/<base>. Worktrees share refs, so
    // this keeps every worktree's view of the base branch (e.g. `main`) current.
    if has_remote {
        update_local_base_branch(project_path, base_branch, &remote_ref);
    }

    let target = if has_remote {
        remote_ref
    } else {
        base_branch.to_string()
    };

    // A dedicated worktree already has the branch checked out — git refuses to
    // check it out again in the project dir, so rebase in place there. Otherwise
    // rebase in the project dir, which checks the branch out and back again.
    let worktree = other_worktree_for_branch(project_path, branch);
    let work_dir = worktree.as_deref().unwrap_or(project_path);

    let original_branch = match &worktree {
        Some(_) => None,
        None => {
            let head = Command::new("git")
                .args(["-C", project_path, "rev-parse", "--abbrev-ref", "HEAD"])
                .output()?;
            Some(String::from_utf8_lossy(&head.stdout).trim().to_string())
        }
    };

    let mut args = vec!["-C", work_dir, "rebase", &target];
    if worktree.is_none() {
        args.push(branch);
    }
    let output = Command::new("git").args(&args).output()?;

    if !output.status.success() {
        // Leave the branch checked out so the user can resolve conflicts
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "Rebase has conflicts. Resolve them in {work_dir} then run `git rebase --continue`.\n{stderr}"
        );
    }

    // Restore original branch only on success
    if let Some(original_branch) = original_branch {
        let _ = Command::new("git")
            .args(["-C", project_path, "checkout", &original_branch])
            .output();
    }

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if stdout.contains("is up to date") {
        Ok(format!(
            "Branch {branch} is already up to date with {base_branch}"
        ))
    } else {
        Ok(format!("Rebased {branch} onto latest {base_branch}"))
    }
}

pub fn current_branch(project_path: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["-C", project_path, "rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .ok()?;
    let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if name.is_empty() || name == "HEAD" {
        None
    } else {
        Some(name)
    }
}

/// A worktree other than the project dir that has `branch` checked out, if any.
fn other_worktree_for_branch(project_path: &str, branch: &str) -> Option<String> {
    find_worktree_for_branch(project_path, branch).filter(|p| p.as_str() != project_path)
}

pub fn rebase_session_on_task(
    project_path: &str,
    task_branch: &str,
    worktree_path: &str,
) -> Result<String> {
    // Check for uncommitted changes
    if worktree_is_dirty(worktree_path) {
        bail!("Worktree has uncommitted changes. Commit or stash first.");
    }

    // Get the session branch name
    let output = Command::new("git")
        .args(["-C", worktree_path, "rev-parse", "--abbrev-ref", "HEAD"])
        .output()?;
    if !output.status.success() {
        bail!("Failed to determine worktree branch");
    }
    let session_branch = String::from_utf8_lossy(&output.stdout).trim().to_string();

    // Check if already up to date
    let is_ancestor = Command::new("git")
        .args([
            "-C",
            project_path,
            "merge-base",
            "--is-ancestor",
            task_branch,
            &session_branch,
        ])
        .output()?
        .status
        .success();

    if is_ancestor {
        return Ok(format!(
            "{session_branch} is already up to date with {task_branch}"
        ));
    }

    // Rebase onto task branch
    let output = Command::new("git")
        .args(["-C", worktree_path, "rebase", task_branch])
        .output()?;

    if !output.status.success() {
        let _ = Command::new("git")
            .args(["-C", worktree_path, "rebase", "--abort"])
            .output();
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("Rebase conflict. Aborted. Resolve manually.\n{stderr}");
    }

    Ok(format!("Rebased {session_branch} onto {task_branch}"))
}

/// Merge a session's worktree branch into the task branch.
pub fn merge_session_to_task(
    project_path: &str,
    task_branch: &str,
    _session_name: &str,
    worktree_path: &str,
) -> Result<String> {
    // Get the session branch name from the worktree
    let output = Command::new("git")
        .args(["-C", worktree_path, "rev-parse", "--abbrev-ref", "HEAD"])
        .output()?;
    if !output.status.success() {
        bail!("Failed to determine worktree branch");
    }
    let session_branch = String::from_utf8_lossy(&output.stdout).trim().to_string();

    if session_branch.is_empty() {
        bail!("Could not determine session branch");
    }

    // Find a worktree that has the task branch checked out
    let task_wt = find_worktree_for_branch(project_path, task_branch);

    if let Some(task_wt_path) = task_wt {
        // Merge in the worktree that has the task branch — this naturally updates
        // its index and working tree, and respects uncommitted changes.
        let output = Command::new("git")
            .args(["-C", &task_wt_path, "merge", "--ff-only", &session_branch])
            .output()?;

        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            return Ok(format!(
                "Merged {session_branch} into {task_branch} (ff)\n{}",
                stdout.trim()
            ));
        }

        // ff-only failed — try a real merge
        let output = Command::new("git")
            .args([
                "-C",
                &task_wt_path,
                "merge",
                &session_branch,
                "-m",
                &format!("Merge {session_branch} into {task_branch}"),
            ])
            .output()?;

        if !output.status.success() {
            let _ = Command::new("git")
                .args(["-C", &task_wt_path, "merge", "--abort"])
                .output();
            let stderr = String::from_utf8_lossy(&output.stderr);
            bail!("Merge conflict. Aborted. Resolve manually.\n{stderr}");
        }

        Ok(format!("Merged {session_branch} into {task_branch}"))
    } else {
        // No worktree has the task branch — safe to use update-ref
        let is_ancestor = Command::new("git")
            .args([
                "-C",
                project_path,
                "merge-base",
                "--is-ancestor",
                task_branch,
                &session_branch,
            ])
            .output()?
            .status
            .success();

        if is_ancestor {
            let output = Command::new("git")
                .args(["-C", project_path, "rev-parse", &session_branch])
                .output()?;
            if !output.status.success() {
                bail!("Failed to resolve {session_branch}");
            }
            let session_sha = String::from_utf8_lossy(&output.stdout).trim().to_string();

            let output = Command::new("git")
                .args([
                    "-C",
                    project_path,
                    "rev-list",
                    "--count",
                    &format!("{task_branch}..{session_branch}"),
                ])
                .output()?;
            let count = String::from_utf8_lossy(&output.stdout).trim().to_string();

            let output = Command::new("git")
                .args([
                    "-C",
                    project_path,
                    "update-ref",
                    &format!("refs/heads/{task_branch}"),
                    &session_sha,
                ])
                .output()?;
            if !output.status.success() {
                bail!("Failed to fast-forward {task_branch}");
            }

            Ok(format!(
                "Fast-forwarded {task_branch} ({count} commit(s) from {session_branch})"
            ))
        } else {
            // Non-ff merge without a worktree: do it in the session worktree temporarily
            let output = Command::new("git")
                .args(["-C", worktree_path, "checkout", task_branch])
                .output()?;
            if !output.status.success() {
                bail!("Failed to checkout {task_branch} in worktree");
            }

            let output = Command::new("git")
                .args([
                    "-C",
                    worktree_path,
                    "merge",
                    &session_branch,
                    "-m",
                    &format!("Merge {session_branch} into {task_branch}"),
                ])
                .output()?;

            if !output.status.success() {
                let _ = Command::new("git")
                    .args(["-C", worktree_path, "merge", "--abort"])
                    .output();
                let _ = Command::new("git")
                    .args(["-C", worktree_path, "checkout", &session_branch])
                    .output();
                let stderr = String::from_utf8_lossy(&output.stderr);
                bail!("Merge conflict. Aborted. Resolve manually.\n{stderr}");
            }

            let _ = Command::new("git")
                .args(["-C", worktree_path, "checkout", &session_branch])
                .output();

            Ok(format!("Merged {session_branch} into {task_branch}"))
        }
    }
}

/// Find a worktree path that has the given branch checked out.
/// Fast-forward the local `base_branch` ref to `remote_ref` (origin/<base>) so that
/// every worktree — which share a single ref store — sees the latest base branch.
///
/// Git refuses to update a checked-out branch via `fetch origin base:base`, so when
/// the base branch is checked out somewhere we fast-forward it in that worktree
/// instead. If it isn't checked out anywhere, the ref is updated directly. All steps
/// are best-effort and no-ops when already up to date.
fn update_local_base_branch(project_path: &str, base_branch: &str, remote_ref: &str) {
    match find_worktree_for_branch(project_path, base_branch) {
        Some(wt) => {
            // Checked out — fast-forward its working tree. Skip if dirty so we never
            // touch uncommitted work; a non-ff history is left untouched by --ff-only.
            if !worktree_is_dirty(&wt) {
                let _ = Command::new("git")
                    .args(["-C", &wt, "merge", "--ff-only", remote_ref])
                    .output();
            }
        }
        None => {
            // Not checked out anywhere — safe to update the local ref directly.
            let _ = Command::new("git")
                .args([
                    "-C",
                    project_path,
                    "fetch",
                    "origin",
                    &format!("{base_branch}:{base_branch}"),
                ])
                .output();
        }
    }
}

fn find_worktree_for_branch(project_path: &str, branch: &str) -> Option<String> {
    // Check main repo first
    let output = Command::new("git")
        .args(["-C", project_path, "rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .ok()?;
    if output.status.success() {
        let current = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if current == branch {
            return Some(project_path.to_string());
        }
    }

    // Check worktrees
    let output = Command::new("git")
        .args(["-C", project_path, "worktree", "list", "--porcelain"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut current_path = None;

    for line in stdout.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            current_path = Some(path.to_string());
        } else if let Some(b) = line.strip_prefix("branch refs/heads/") {
            if b == branch {
                return current_path;
            }
        } else if line.is_empty() {
            current_path = None;
        }
    }

    None
}

#[derive(Debug, Clone, Default)]
pub struct DiffStats {
    pub added: usize,
    pub removed: usize,
}

impl DiffStats {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({ "added": self.added, "removed": self.removed })
    }

    pub fn from_json(v: &serde_json::Value) -> Option<Self> {
        Some(DiffStats {
            added: v["added"].as_u64()? as usize,
            removed: v["removed"].as_u64()? as usize,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.added == 0 && self.removed == 0
    }
}

/// The branch currently checked out in the session's worktree (or the project
/// directory for no-worktree sessions).
pub fn get_session_branch(session_name: &str) -> Option<String> {
    current_branch(&session_work_dir(session_name)?)
}

fn count_diff(diff: &str) -> DiffStats {
    let mut added = 0;
    let mut removed = 0;
    for line in diff.lines() {
        if line.starts_with('+') && !line.starts_with("+++") {
            added += 1;
        } else if line.starts_with('-') && !line.starts_with("---") {
            removed += 1;
        }
    }
    DiffStats { added, removed }
}

/// Full unified diff of a session's worktree against its task branch
/// (includes committed + uncommitted changes).
pub fn get_session_diff_text(session_name: &str) -> Option<String> {
    let terminal = session_terminal(session_name)?;
    let worktree_path = terminal
        .label(LABEL_WORKTREE_PATH)
        .or(terminal.label(LABEL_PROJECT_PATH))?;
    let diff_target = terminal.label(LABEL_TASK_BRANCH)?;

    if !std::path::Path::new(worktree_path).exists() {
        return None;
    }

    // Stage intent-to-add for untracked files so they show up in diff
    let _ = Command::new("git")
        .args(["-C", worktree_path, "add", "-N", "."])
        .output();

    let output = Command::new("git")
        .args(["-C", worktree_path, "--no-pager", "diff", diff_target])
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    Some(String::from_utf8_lossy(&output.stdout).to_string())
}

/// Compute diff stats for a session's worktree against its base commit.
pub fn get_diff_stats(session_name: &str) -> Option<DiffStats> {
    Some(count_diff(&get_session_diff_text(session_name)?))
}

/// Compute diff stats for a task branch against its base branch.
/// Resolve a diff base ref, preferring `origin/<base>` when it exists (matching
/// `get_branch_diff`), else the local branch name.
pub fn resolve_base_ref(project_path: &str, base_branch: &str) -> String {
    let remote = format!("origin/{base_branch}");
    let has_remote = Command::new("git")
        .args([
            "-C",
            project_path,
            "rev-parse",
            "--verify",
            "--quiet",
            &remote,
        ])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if has_remote {
        remote
    } else {
        base_branch.to_string()
    }
}

/// Full unified diff of a task branch against its base branch.
pub fn get_branch_diff_text(project_path: &str, branch: &str, base_branch: &str) -> Option<String> {
    let base = resolve_base_ref(project_path, base_branch);

    let output = Command::new("git")
        .args([
            "-C",
            project_path,
            "--no-pager",
            "diff",
            &format!("{base}...{branch}"),
        ])
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    Some(String::from_utf8_lossy(&output.stdout).to_string())
}

pub fn get_branch_diff(project_path: &str, branch: &str, base_branch: &str) -> Option<DiffStats> {
    Some(count_diff(&get_branch_diff_text(
        project_path,
        branch,
        base_branch,
    )?))
}

/// Raw signals from a session's agent for status detection. A session whose
/// agent ended has no live terminal, so no probe.
pub struct SessionProbe {
    pub content_hash: u64,
    pub has_permission_prompt: bool,
    /// Status the agent reports itself (OSC 7501), trusted over the screen
    /// heuristics, which are left out when it reports.
    pub reported: Option<SessionStatus>,
}

/// Probe a session for raw status signals.
pub fn probe_session(session_name: &str) -> Option<SessionProbe> {
    Some(probe_terminal(&session_terminal(session_name)?))
}

/// All live sessions with their probes, from one listing.
pub fn probe_sessions() -> Vec<(LiveSession, SessionProbe)> {
    agent_terminals()
        .unwrap_or_default()
        .iter()
        .filter_map(|t| {
            let session = LiveSession::from_name(t.label(LABEL_SESSION)?)?;
            Some((session, probe_terminal(t)))
        })
        .collect()
}

fn probe_terminal(terminal: &hc::Terminal) -> SessionProbe {
    let reported = status_of(terminal);
    if reported.is_some() {
        return SessionProbe {
            content_hash: 0,
            has_permission_prompt: false,
            reported,
        };
    }
    let agent = terminal
        .label(LABEL_AGENT)
        .and_then(AgentKind::from_id)
        .unwrap_or_default();
    let content = hc::read(&terminal.address, 0).unwrap_or_default();
    SessionProbe {
        content_hash: hash_content(&content),
        has_permission_prompt: detect_attention_dialog(&content, agent),
        reported,
    }
}

/// Whether the screen shows an active dialog needing the user (permission
/// prompt or question selector).
///
/// Two guards against false positives from dialog text merely echoed in the
/// transcript: markers must appear near the bottom of the screen (active
/// dialogs render there), and — for Claude — the screen must not currently show
/// the regular input prompt (a bare `❯`/`>` line), which Claude Code replaces
/// while a dialog is open. Codex has no such guard: its selector line (`› 1.`)
/// uses the same glyph as its input line, and its idle placeholder never
/// matches the marker.
pub(crate) fn detect_attention_dialog(content: &str, agent: AgentKind) -> bool {
    let nonempty: Vec<&str> = content.lines().filter(|l| !l.trim().is_empty()).collect();

    if agent == AgentKind::Claude {
        let at_input_prompt = nonempty[nonempty.len().saturating_sub(8)..]
            .iter()
            .any(|l| matches!(l.trim(), "❯" | ">"));
        if at_input_prompt {
            return false;
        }
    }

    let tail = nonempty[nonempty.len().saturating_sub(12)..].join("\n");
    agent.attention_markers().iter().any(|p| tail.contains(p))
}

fn hash_content(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut hasher);
    hasher.finish()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrState {
    Open,
    Draft,
    Merged,
    Closed,
}

impl PrState {
    pub fn as_str(self) -> &'static str {
        match self {
            PrState::Open => "open",
            PrState::Draft => "draft",
            PrState::Merged => "merged",
            PrState::Closed => "closed",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrReview {
    Approved,
    ChangesRequested,
    /// Reviewers were requested but none has approved or requested changes yet.
    Requested,
    NotRequested,
}

impl PrReview {
    pub fn as_str(self) -> &'static str {
        match self {
            PrReview::Approved => "approved",
            PrReview::ChangesRequested => "changes_requested",
            PrReview::Requested => "requested",
            PrReview::NotRequested => "not_requested",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiStatus {
    Passing,
    Failing,
    Pending,
}

impl CiStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            CiStatus::Passing => "passing",
            CiStatus::Failing => "failing",
            CiStatus::Pending => "pending",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrInfo {
    pub url: String,
    pub state: PrState,
    pub review: PrReview,
    /// `None` when the PR has no status checks at all.
    pub checks: Option<CiStatus>,
}

impl PrInfo {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "url": self.url,
            "state": self.state.as_str(),
            "review": self.review.as_str(),
            "checks": self.checks.map(|c| c.as_str()),
        })
    }

    /// Inverse of [`PrInfo::to_json`]; `None` for anything malformed.
    pub fn from_json(v: &serde_json::Value) -> Option<Self> {
        let parse_state = |s: &str| {
            [
                PrState::Open,
                PrState::Draft,
                PrState::Merged,
                PrState::Closed,
            ]
            .into_iter()
            .find(|st| st.as_str() == s)
        };
        let parse_review = |s: &str| {
            [
                PrReview::Approved,
                PrReview::ChangesRequested,
                PrReview::Requested,
                PrReview::NotRequested,
            ]
            .into_iter()
            .find(|r| r.as_str() == s)
        };
        let parse_checks = |s: &str| {
            [CiStatus::Passing, CiStatus::Failing, CiStatus::Pending]
                .into_iter()
                .find(|c| c.as_str() == s)
        };
        Some(PrInfo {
            url: v["url"].as_str()?.to_string(),
            state: parse_state(v["state"].as_str()?)?,
            review: parse_review(v["review"].as_str()?)?,
            checks: match v["checks"].as_str() {
                Some(s) => Some(parse_checks(s)?),
                None => None,
            },
        })
    }
}

/// Get PR details for a branch using the `gh` CLI.
pub fn get_pr_info(project_path: &str, branch: &str) -> Option<PrInfo> {
    let output = Command::new("gh")
        .args([
            "pr",
            "view",
            branch,
            "--json",
            "url,state,isDraft,reviewDecision,reviewRequests,statusCheckRollup",
        ])
        .current_dir(project_path)
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    parse_pr_info(&String::from_utf8_lossy(&output.stdout))
}

fn parse_pr_info(json: &str) -> Option<PrInfo> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let url = v["url"].as_str()?.trim().to_string();
    if url.is_empty() {
        return None;
    }

    let state = match (v["state"].as_str(), v["isDraft"].as_bool()) {
        (Some("MERGED"), _) => PrState::Merged,
        (Some("CLOSED"), _) => PrState::Closed,
        (_, Some(true)) => PrState::Draft,
        _ => PrState::Open,
    };

    let requests = v["reviewRequests"].as_array().map_or(0, Vec::len);
    let review = match v["reviewDecision"].as_str() {
        Some("APPROVED") => PrReview::Approved,
        Some("CHANGES_REQUESTED") => PrReview::ChangesRequested,
        _ if requests > 0 => PrReview::Requested,
        _ => PrReview::NotRequested,
    };

    let checks = v["statusCheckRollup"]
        .as_array()
        .filter(|runs| !runs.is_empty())
        .map(|runs| ci_rollup(runs));

    Some(PrInfo {
        url,
        state,
        review,
        checks,
    })
}

/// Fold GitHub's per-check entries (CheckRun `status`/`conclusion` or legacy
/// StatusContext `state`) into one status: any failure wins, then any pending.
fn ci_rollup(runs: &[serde_json::Value]) -> CiStatus {
    const FAILED: &[&str] = &[
        "FAILURE",
        "ERROR",
        "CANCELLED",
        "TIMED_OUT",
        "ACTION_REQUIRED",
        "STARTUP_FAILURE",
        "STALE",
    ];
    let mut pending = false;
    for run in runs {
        let conclusion = run["conclusion"].as_str().unwrap_or("");
        let state = run["state"].as_str().unwrap_or("");
        if FAILED.contains(&conclusion) || FAILED.contains(&state) {
            return CiStatus::Failing;
        }
        let status = run["status"].as_str();
        if status.is_some_and(|s| s != "COMPLETED") || matches!(state, "PENDING" | "EXPECTED") {
            pending = true;
        }
    }
    if pending {
        CiStatus::Pending
    } else {
        CiStatus::Passing
    }
}

/// The next free session number of a task, past the live sessions and the
/// recorded ones that aren't running (a resumed one keeps its number).
pub fn next_session_number(project_name: &str, task_name: &str, sessions: &[LiveSession]) -> u32 {
    let records = crate::config::load_sessions();
    next_number_among(
        project_name,
        task_name,
        sessions
            .iter()
            .map(|s| {
                (
                    s.project_name.as_str(),
                    s.task_name.as_str(),
                    s.session_name.as_str(),
                )
            })
            .chain(records.values().map(|r| {
                (
                    r.project_name.as_str(),
                    r.task_name.as_str(),
                    r.session_name.as_str(),
                )
            })),
    )
}

/// Session names in ids are sanitized: compare the task the same way.
fn next_number_among<'a>(
    project_name: &str,
    task_name: &str,
    sessions: impl Iterator<Item = (&'a str, &'a str, &'a str)>,
) -> u32 {
    let (project, task) = (sanitize(project_name), sanitize(task_name));
    let max = sessions
        .filter(|(p, t, _)| sanitize(p) == project && sanitize(t) == task)
        .filter_map(|(_, _, name)| name.parse::<u32>().ok())
        .max()
        .unwrap_or(0);
    max + 1
}

pub fn sessions_for_task(
    project_name: &str,
    task_name: &str,
    sessions: &[LiveSession],
) -> Vec<LiveSession> {
    let mut task_sessions: Vec<LiveSession> = sessions
        .iter()
        .filter(|s| s.project_name == sanitize(project_name) && s.task_name == sanitize(task_name))
        .cloned()
        .collect();
    // The main session always sorts first.
    task_sessions.sort_by_key(|s| (!is_main_session(&s.session_name), s.session_name.clone()));
    task_sessions
}

/// All adhoc sessions belonging to a project.
pub fn adhoc_sessions_for_project(
    project_name: &str,
    sessions: &[LiveSession],
) -> Vec<LiveSession> {
    sessions
        .iter()
        .filter(|s| s.project_name == sanitize(project_name) && is_adhoc_marker(&s.task_name))
        .cloned()
        .collect()
}

/// Delete a task and all its sessions, worktrees, branches, and config files.
/// Returns a description of what was cleaned up.
pub fn delete_task(
    project_name: &str,
    project_path: &str,
    task_name: &str,
    task_branch: &str,
    sessions: &[LiveSession],
) -> String {
    let task_sessions = sessions_for_task(project_name, task_name, sessions);
    let session_count = task_sessions.len();

    // Collect names of live sessions so we can identify orphaned records
    let live_names: std::collections::HashSet<&str> =
        task_sessions.iter().map(|s| s.name.as_str()).collect();

    // Kill all live sessions (this also removes worktrees + session branches)
    for session in &task_sessions {
        let _ = kill_session(&session.name);
    }

    // Other terminals opened in the task's space, like a shell tab.
    let space = task_space(project_name, task_name);
    for terminal in hc::list_all(&[(LABEL_HERDR_SPACE, &space)]).unwrap_or_default() {
        hc::kill(&terminal.address);
    }

    // Also clean up any orphaned session records (terminal already gone)
    let records = crate::config::load_sessions();
    for (cm_name, record) in &records {
        if record.project_name == sanitize(project_name)
            && record.task_name == sanitize(task_name)
            && !live_names.contains(cm_name.as_str())
        {
            // This record's session is dead — clean up its worktree and branch
            let wt_path = worktree_dir(
                &record.project_name,
                &record.task_name,
                &record.session_name,
            );
            if record.use_worktree {
                let session_branch = format!(
                    "{}-{}",
                    sanitize(task_branch),
                    sanitize(&record.session_name)
                );
                let _ = kill_session_with_fallback(
                    cm_name,
                    Some(SessionCleanupInfo {
                        project_path: record.project_path.clone(),
                        worktree_path: wt_path.to_string_lossy().to_string(),
                        branch_name: Some(session_branch),
                        // The task branch is deleted explicitly further down.
                        task_branch: Some(task_branch.to_string()),
                    }),
                );
            }
        }
    }

    // Clean up any remaining worktree directories for this task that weren't covered above
    // (e.g. if session records were also lost)
    let task_wt_prefix = format!("{}-", sanitize(task_name));
    let project_wt_dir = crate::config::base_dir()
        .join("worktrees")
        .join(sanitize(project_name));
    if project_wt_dir.exists() {
        if let Ok(entries) = std::fs::read_dir(&project_wt_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if name_str.starts_with(&task_wt_prefix) && entry.path().is_dir() {
                    // Derive branch name from worktree before removing
                    let wt_path_str = entry.path().to_string_lossy().to_string();
                    let branch = Command::new("git")
                        .args(["-C", &wt_path_str, "rev-parse", "--abbrev-ref", "HEAD"])
                        .output()
                        .ok()
                        .filter(|o| o.status.success())
                        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());

                    let _ = Command::new("git")
                        .args([
                            "-C",
                            project_path,
                            "worktree",
                            "remove",
                            "--force",
                            &wt_path_str,
                        ])
                        .output();

                    // If git refused (e.g. the dir was never registered as a
                    // worktree), drop the directory so nothing is left behind.
                    if entry.path().exists() {
                        let _ = std::fs::remove_dir_all(entry.path());
                    }

                    if let Some(branch_name) = branch {
                        if !branch_name.is_empty()
                            && branch_name != "main"
                            && branch_name != "master"
                        {
                            let _ = Command::new("git")
                                .args(["-C", project_path, "branch", "-D", &branch_name])
                                .output();
                        }
                    }
                }
            }
        }
    }

    // Prune any stale worktree references
    let _ = Command::new("git")
        .args(["-C", project_path, "worktree", "prune"])
        .output();

    // Delete cached task files (pr_url.txt)
    let _ = std::fs::remove_dir_all(crate::config::task_dir(project_name, task_branch));

    // Delete the task branch itself (session branches are already cleaned up above)
    if !task_branch.is_empty() && task_branch != "main" && task_branch != "master" {
        let _ = Command::new("git")
            .args(["-C", project_path, "branch", "-D", task_branch])
            .output();
    }

    if session_count > 0 {
        format!(
            "Deleted task '{}' and {} session(s)",
            task_name, session_count
        )
    } else {
        format!("Deleted task '{}'", task_name)
    }
}

/// Reap an orphaned session record whose task no longer exists in config.
///
/// Removes the worktree directory and cached task files, but deliberately
/// PRESERVES the git branch so any committed work stays recoverable. This is
/// meant for automatic startup reconciliation, where silently deleting branches
/// would be unsafe. Explicit, user-initiated deletion still goes through
/// [`delete_task`], which also removes the branch.
pub fn cleanup_orphan_session(record: &crate::config::SessionRecord) {
    // Remove the worktree directory if this session used one (committed work
    // remains on the branch, which we keep).
    remove_record_worktree(record);

    // Remove the cached task directory (pr_url.txt). The dir is
    // shared by all sessions of a task; since orphan status is per-task, every
    // session of this task is being reaped together.
    let _ = std::fs::remove_dir_all(crate::config::task_dir(
        &record.project_name,
        &record.task_branch,
    ));
}

/// Clean up worktree and task config directories for a project.
pub fn cleanup_project_dirs(project_name: &str) {
    let sanitized = sanitize(project_name);
    let base = crate::config::base_dir();

    // Remove worktree directory for this project
    let wt_dir = base.join("worktrees").join(&sanitized);
    if wt_dir.exists() {
        let _ = std::fs::remove_dir_all(&wt_dir);
    }

    // Remove task config directory for this project
    let task_dir = base.join("tasks").join(&sanitized);
    if task_dir.exists() {
        let _ = std::fs::remove_dir_all(&task_dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- sanitize ---

    #[test]
    fn sanitize_alphanumeric_unchanged() {
        assert_eq!(sanitize("hello123"), "hello123");
    }

    #[test]
    fn sanitize_replaces_special_chars() {
        assert_eq!(sanitize("hello world!"), "hello-world");
    }

    #[test]
    fn sanitize_collapses_hyphens() {
        assert_eq!(sanitize("a--b---c"), "a-b-c");
    }

    #[test]
    fn sanitize_trims_leading_trailing_hyphens() {
        assert_eq!(sanitize("-hello-"), "hello");
    }

    #[test]
    fn sanitize_replaces_dots_and_slashes() {
        assert_eq!(sanitize("my.project/path"), "my-project-path");
    }

    #[test]
    fn sanitize_replaces_underscores_with_hyphens() {
        // Underscores are not alphanumeric or '-', so they become hyphens
        assert_eq!(sanitize("a__b"), "a-b");
    }

    // --- run sessions ---

    #[test]
    fn run_session_name_is_prefixed_and_sanitized() {
        assert_eq!(run_session_name("My App"), "cmrun-My-App");
        // The prefix is intentionally unparseable as a managed session.
        assert!(LiveSession::from_name(&run_session_name("App")).is_none());
    }

    #[test]
    fn is_shell_command_detects_shells_and_processes() {
        assert!(is_shell_command("zsh"));
        assert!(is_shell_command("bash"));
        assert!(is_shell_command("-zsh")); // login shell form
        assert!(!is_shell_command("node"));
        assert!(!is_shell_command("npm"));
        assert!(!is_shell_command("cargo"));
    }

    // --- to_branch_name ---

    #[test]
    fn branch_name_lowercases() {
        assert_eq!(to_branch_name("Fix Bug"), "fix-bug");
    }

    #[test]
    fn branch_name_strips_special_chars() {
        assert_eq!(to_branch_name("Add feature #123!"), "add-feature-123");
    }

    #[test]
    fn branch_name_collapses_hyphens() {
        assert_eq!(to_branch_name("a   b"), "a-b");
    }

    #[test]
    fn branch_name_trims_edges() {
        assert_eq!(to_branch_name(" hello "), "hello");
    }

    // --- LiveSession::from_name ---

    #[test]
    fn parse_valid_session_name() {
        let session = LiveSession::from_name("cm__myproject__mytask__mysession").unwrap();
        assert_eq!(session.project_name, "myproject");
        assert_eq!(session.task_name, "mytask");
        assert_eq!(session.session_name, "mysession");
        assert_eq!(session.name, "cm__myproject__mytask__mysession");
    }

    #[test]
    fn parse_session_with_hyphens() {
        let session = LiveSession::from_name("cm__my-project__my-task__my-session").unwrap();
        assert_eq!(session.project_name, "my-project");
        assert_eq!(session.task_name, "my-task");
        assert_eq!(session.session_name, "my-session");
    }

    #[test]
    fn parse_rejects_no_prefix() {
        assert!(LiveSession::from_name("myproject__task__session").is_none());
    }

    #[test]
    fn parse_rejects_too_few_parts() {
        assert!(LiveSession::from_name("cm__project__task").is_none());
    }

    #[test]
    fn parse_rejects_unrelated_session() {
        assert!(LiveSession::from_name("random-session").is_none());
    }

    // --- build_session_name ---

    #[test]
    fn build_session_name_basic() {
        assert_eq!(
            build_session_name("proj", "task", "sess"),
            "cm__proj__task__sess"
        );
    }

    #[test]
    fn build_session_name_sanitizes_parts() {
        let name = build_session_name("my project", "my task", "my session");
        assert_eq!(name, "cm__my-project__my-task__my-session");
    }

    #[test]
    fn build_session_name_roundtrips() {
        let name = build_session_name("proj", "task", "sess");
        let parsed = LiveSession::from_name(&name).unwrap();
        assert_eq!(parsed.project_name, "proj");
        assert_eq!(parsed.task_name, "task");
        assert_eq!(parsed.session_name, "sess");
    }

    // --- adhoc helpers ---

    #[test]
    fn adhoc_marker_recognises_canonical() {
        assert!(is_adhoc_marker("adhoc"));
        assert!(is_adhoc_marker("Adhoc"));
        assert!(is_adhoc_marker("ADHOC"));
    }

    #[test]
    fn adhoc_marker_rejects_other_names() {
        assert!(!is_adhoc_marker("ad-hoc"));
        assert!(!is_adhoc_marker("adhocs"));
        assert!(!is_adhoc_marker("explore"));
    }

    #[test]
    fn next_session_number_matches_tasks_by_their_sanitized_names() {
        let sessions = [
            ("webapp", "Add-dark-mode", "main"),
            ("webapp", "Add-dark-mode", "1"),
            ("webapp", "Add dark mode", "3"),
            ("webapp", "Other-task", "7"),
        ];
        assert_eq!(
            next_number_among("webapp", "Add dark mode", sessions.into_iter()),
            4
        );
        assert_eq!(
            next_number_among("webapp", "New task", sessions.into_iter()),
            1
        );
    }

    #[test]
    fn herdr_space_is_the_task_and_tab_the_session() {
        assert_eq!(
            herdr_ids("cm__app__fix-auth__2"),
            ("cm__app__fix-auth", "cm__app__fix-auth__2")
        );
        assert_eq!(
            herdr_ids("cm__app__adhoc__scratch"),
            ("cm__app__adhoc", "cm__app__adhoc__scratch")
        );
    }

    #[test]
    fn recovered_shell_does_not_run_the_agent() {
        let launched = hc::Terminal {
            argv: vec!["sh".into(), "-c".into(), "exec claude".into()],
            ..Default::default()
        };
        let recovered = hc::Terminal {
            argv: vec!["/bin/zsh".into(), "-l".into()],
            ..Default::default()
        };
        assert!(runs_agent(&launched));
        assert!(!runs_agent(&recovered));
    }

    #[test]
    fn adhoc_session_name_uses_marker_slot() {
        let name = build_session_name("proj", ADHOC_MARKER, "explore");
        assert_eq!(name, "cm__proj__adhoc__explore");
        let parsed = LiveSession::from_name(&name).unwrap();
        assert!(is_adhoc_marker(&parsed.task_name));
    }

    #[test]
    fn adhoc_sessions_for_project_filters() {
        let sessions = vec![
            LiveSession::from_name("cm__proj__adhoc__a").unwrap(),
            LiveSession::from_name("cm__proj__task1__1").unwrap(),
            LiveSession::from_name("cm__other__adhoc__a").unwrap(),
        ];
        let adhoc = adhoc_sessions_for_project("proj", &sessions);
        assert_eq!(adhoc.len(), 1);
        assert_eq!(adhoc[0].session_name, "a");
    }

    // --- shell_escape ---

    #[test]
    fn shell_escape_simple() {
        assert_eq!(shell_escape("hello"), "'hello'");
    }

    #[test]
    fn shell_escape_with_single_quotes() {
        assert_eq!(shell_escape("it's"), "'it'\\''s'");
    }

    #[test]
    fn shell_escape_with_spaces() {
        assert_eq!(shell_escape("hello world"), "'hello world'");
    }

    // --- DiffStats ---

    // --- build_initial_prompt ---

    #[test]
    fn initial_prompt_none_when_empty() {
        assert!(build_initial_prompt(&[], None, AgentKind::Claude).is_none());
        assert!(build_initial_prompt(&[], Some(""), AgentKind::Claude).is_none());
    }

    #[test]
    fn initial_prompt_passthrough_no_skills() {
        assert_eq!(
            build_initial_prompt(&[], Some("do stuff"), AgentKind::Claude),
            Some("do stuff".into())
        );
    }

    #[test]
    fn initial_prompt_skills_only() {
        let result = build_initial_prompt(&["/prime".into()], None, AgentKind::Claude).unwrap();
        assert!(result.contains("/prime"));
        assert!(!result.contains("Task:"));
    }

    #[test]
    fn initial_prompt_skills_and_prompt() {
        let result = build_initial_prompt(
            &["/prime".into(), "/caveman ultra".into()],
            Some("fix bug"),
            AgentKind::Claude,
        )
        .unwrap();
        assert!(result.contains("1. /prime"));
        assert!(result.contains("2. /caveman ultra"));
        assert!(result.contains("Task: fix bug"));
    }

    // --- DiffStats ---

    #[test]
    fn diff_stats_empty() {
        let stats = DiffStats {
            added: 0,
            removed: 0,
        };
        assert!(stats.is_empty());
    }

    #[test]
    fn diff_stats_not_empty() {
        let stats = DiffStats {
            added: 5,
            removed: 3,
        };
        assert!(!stats.is_empty());
    }

    // --- detect_attention_dialog ---

    #[test]
    fn attention_for_active_question_dialog() {
        let pane = "⏺ Some earlier output\n\n\
                    Which approach should we take?\n\
                    ❯ 1. Option A\n  \
                    2. Option B\n  \
                    3. Option C\n\n  \
                    Enter to confirm";
        assert!(detect_attention_dialog(pane, AgentKind::Claude));
    }

    #[test]
    fn attention_for_active_permission_prompt() {
        let pane = "⏺ Bash(rm -rf build)\n\n\
                    Do you want to proceed?\n\
                    ❯ 1. Yes\n  \
                    2. Yes, allow all edits during this session\n  \
                    3. No, and tell Claude what to do differently";
        assert!(detect_attention_dialog(pane, AgentKind::Claude));
    }

    #[test]
    fn no_attention_when_idle_at_input_prompt() {
        // Dialog-like text echoed in the transcript above an idle input box
        // (bare ❯ line) must not count as an active dialog.
        let pane = "⏺ Added \"❯ 1.\" to the marker list\n\n\
                    Do you want to test this?\n\
                    ────────────\n\
                    ❯ \n\
                    ────────────\n  \
                    -- INSERT -- ⏵⏵ bypass permissions on";
        assert!(!detect_attention_dialog(pane, AgentKind::Claude));
    }

    #[test]
    fn no_attention_when_marker_scrolled_far_up() {
        let mut pane = String::from("❯ 1. Old answered dialog\n");
        for i in 0..20 {
            pane.push_str(&format!("output line {i}\n"));
        }
        assert!(!detect_attention_dialog(&pane, AgentKind::Claude));
    }

    #[test]
    fn no_attention_on_plain_output() {
        assert!(!detect_attention_dialog(
            "⏺ Done. All tests pass.\n",
            AgentKind::Claude
        ));
    }

    // --- codex (captured from codex-cli 0.148.0 panes) ---

    #[test]
    fn codex_attention_for_trust_dialog() {
        let pane = "  Do you trust the contents of this directory?\n\n\
                    › 1. Yes, continue\n  \
                    2. No, quit\n\n  \
                    Press enter to continue";
        assert!(detect_attention_dialog(pane, AgentKind::Codex));
    }

    #[test]
    fn codex_no_attention_when_idle() {
        let pane = "• 4\n  beef42\n\n\
                    › Ask Codex to do anything\n  \
                    gpt-5.6-sol default · /some/dir";
        assert!(!detect_attention_dialog(pane, AgentKind::Codex));
    }

    #[test]
    fn codex_no_attention_while_working() {
        let pane = "• Running the command exactly as provided.\n\
                    • Working (2s • esc to interrupt)\n\
                    › Ask Codex to do anything\n  \
                    gpt-5.6-sol default · /some/dir";
        assert!(!detect_attention_dialog(pane, AgentKind::Codex));
    }

    // --- pi (captured from pi 0.84.2 panes) ---

    #[test]
    fn pi_attention_for_trust_dialog() {
        let pane = "\
────────────────────────────\n \
Trust project folder?\n \
/some/work/dir\n \
This allows pi to load .pi settings and resources, install missing project packages, and execute project extensions.\n \
→ Trust\n   \
Trust parent folder (/some/work)\n   \
Trust (this session only)\n   \
Do not trust\n   \
Do not trust (this session only)\n \
↑↓ navigate  enter select  escape/ctrl+c cancel\n\
────────────────────────────";
        assert!(detect_attention_dialog(pane, AgentKind::Pi));
    }

    #[test]
    fn pi_no_attention_when_idle() {
        let pane = "\
Some transcript output.\n\
────────────────────────────\n\
\n\
────────────────────────────\n\
/some/work/dir (main)\n\
0.0%/128k (auto)                    (openrouter) openai/gpt-4o-mini";
        assert!(!detect_attention_dialog(pane, AgentKind::Pi));
    }

    #[test]
    fn pi_no_attention_while_working() {
        let pane = "\
 ⠏ Working...\n\
────────────────────────────\n\
\n\
────────────────────────────\n\
/some/work/dir (main)\n\
0.0%/128k (auto)                    (openrouter) openai/gpt-4o-mini";
        assert!(!detect_attention_dialog(pane, AgentKind::Pi));
    }

    #[test]
    fn pi_command_uses_approve_system_prompt_flag_and_positional_prompt() {
        let cmd = build_agent_command(
            AgentKind::Pi,
            "/w",
            Some("briefing"),
            Some("do it"),
            false,
            None,
            None,
        );
        assert_eq!(
            cmd,
            "pi --approve --append-system-prompt 'briefing' 'do it'"
        );

        let resumed = build_agent_command(
            AgentKind::Pi,
            "/w",
            Some("briefing"),
            None,
            true,
            None,
            None,
        );
        assert_eq!(
            resumed,
            "pi --approve --continue --append-system-prompt 'briefing'"
        );
    }

    #[test]
    fn parses_utc_timestamps() {
        assert_eq!(parse_utc_timestamp("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_utc_timestamp("2026-10-13T14:29:16.123Z"),
            Some(1_791_901_756)
        );
        assert_eq!(parse_utc_timestamp("garbage"), None);
    }

    #[test]
    fn claude_command_pins_conversation_by_session_id() {
        let new = build_agent_command(
            AgentKind::Claude,
            "/w",
            None,
            None,
            false,
            None,
            Some("id1"),
        );
        // Every Claude session loads the plugin (its conversation hook).
        let plugin = " --plugin-dir '/w/.claude/plugins/showrunner'";
        assert_eq!(
            new,
            format!("claude --dangerously-skip-permissions --session-id id1{plugin}")
        );
        let resumed =
            build_agent_command(AgentKind::Claude, "/w", None, None, true, None, Some("id1"));
        assert_eq!(
            resumed,
            format!("claude --dangerously-skip-permissions --resume id1{plugin}")
        );
        let legacy = build_agent_command(AgentKind::Claude, "/w", None, None, true, None, None);
        assert_eq!(
            legacy,
            format!("claude --dangerously-skip-permissions --continue{plugin}")
        );
    }

    #[test]
    fn claude_command_passes_remote_control_name() {
        let cmd = build_agent_command(
            AgentKind::Claude,
            "/w",
            None,
            None,
            true,
            Some("mac · app / fix"),
            None,
        );
        assert_eq!(
            cmd,
            "claude --dangerously-skip-permissions --continue --remote-control 'mac · app / fix' \
             --plugin-dir '/w/.claude/plugins/showrunner'"
        );
    }

    #[test]
    fn remote_control_name_omits_main_session_and_adhoc_task() {
        assert_eq!(
            format_remote_control_name("mac", "app", "fix", "main"),
            "mac · app / fix"
        );
        assert_eq!(
            format_remote_control_name("mac", "app", "fix", "2"),
            "mac · app / fix / 2"
        );
        assert_eq!(
            format_remote_control_name("mac", "app", ADHOC_MARKER, "scratch"),
            "mac · app / scratch"
        );
    }

    #[test]
    fn codex_initial_prompt_avoids_skill_tool_wording() {
        let result =
            build_initial_prompt(&["/prime".into()], Some("fix bug"), AgentKind::Codex).unwrap();
        assert!(result.contains("1. /prime"));
        assert!(result.contains("Task: fix bug"));
        assert!(!result.contains("Skill tool"));
    }

    // --- parse_pr_info ---

    #[test]
    fn parse_pr_info_open_with_pending_review_and_passing_ci() {
        let json = r#"{"url":"https://github.com/o/r/pull/7","state":"OPEN","isDraft":false,
            "reviewDecision":"REVIEW_REQUIRED","reviewRequests":[{"login":"bob"}],
            "statusCheckRollup":[
              {"__typename":"CheckRun","status":"COMPLETED","conclusion":"SUCCESS"},
              {"__typename":"CheckRun","status":"COMPLETED","conclusion":"SKIPPED"},
              {"__typename":"StatusContext","state":"SUCCESS"}]}"#;
        let info = parse_pr_info(json).unwrap();
        assert_eq!(info.url, "https://github.com/o/r/pull/7");
        assert_eq!(info.state, PrState::Open);
        assert_eq!(info.review, PrReview::Requested);
        assert_eq!(info.checks, Some(CiStatus::Passing));
    }

    #[test]
    fn parse_pr_info_draft_without_reviewers_or_checks() {
        let json = r#"{"url":"https://github.com/o/r/pull/8","state":"OPEN","isDraft":true,
            "reviewDecision":"","reviewRequests":[],"statusCheckRollup":[]}"#;
        let info = parse_pr_info(json).unwrap();
        assert_eq!(info.state, PrState::Draft);
        assert_eq!(info.review, PrReview::NotRequested);
        assert_eq!(info.checks, None);
    }

    #[test]
    fn parse_pr_info_merged_approved() {
        let json = r#"{"url":"https://github.com/o/r/pull/9","state":"MERGED","isDraft":false,
            "reviewDecision":"APPROVED","reviewRequests":[],"statusCheckRollup":[
              {"__typename":"CheckRun","status":"COMPLETED","conclusion":"SUCCESS"}]}"#;
        let info = parse_pr_info(json).unwrap();
        assert_eq!(info.state, PrState::Merged);
        assert_eq!(info.review, PrReview::Approved);
    }

    #[test]
    fn ci_rollup_failure_beats_pending() {
        let runs: Vec<serde_json::Value> = serde_json::from_str(
            r#"[{"status":"IN_PROGRESS","conclusion":null},
                {"status":"COMPLETED","conclusion":"FAILURE"}]"#,
        )
        .unwrap();
        assert_eq!(ci_rollup(&runs), CiStatus::Failing);
    }

    #[test]
    fn ci_rollup_pending_when_any_check_unfinished() {
        let runs: Vec<serde_json::Value> = serde_json::from_str(
            r#"[{"status":"QUEUED","conclusion":null},
                {"status":"COMPLETED","conclusion":"SUCCESS"},
                {"state":"PENDING"}]"#,
        )
        .unwrap();
        assert_eq!(ci_rollup(&runs), CiStatus::Pending);
    }

    #[test]
    fn parse_pr_info_changes_requested_with_failing_status_context() {
        let json = r#"{"url":"https://github.com/o/r/pull/10","state":"OPEN","isDraft":false,
            "reviewDecision":"CHANGES_REQUESTED","reviewRequests":[],
            "statusCheckRollup":[{"__typename":"StatusContext","state":"FAILURE"}]}"#;
        let info = parse_pr_info(json).unwrap();
        assert_eq!(info.review, PrReview::ChangesRequested);
        assert_eq!(info.checks, Some(CiStatus::Failing));
    }

    // --- worktree remove / restore ---

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn scratch_repo(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("showrunner-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let repo = dir.join("repo");
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(
            &repo,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "init",
            ],
        );
        repo
    }

    #[test]
    fn base_branch_is_recorded_and_removed_in_git_config() {
        let repo = scratch_repo("base");
        let project = repo.to_string_lossy().to_string();
        let key = "branch.task-x.gh-merge-base";

        record_base_branch(&project, "task-x", Some("task"));
        assert_eq!(git(&repo, &["config", key]), "task");

        record_base_branch(&project, "task-x", None);
        assert!(
            !Command::new("git")
                .args(["-C", &project, "config", key])
                .status()
                .unwrap()
                .success()
        );
        fs::remove_dir_all(repo.parent().unwrap()).unwrap();
    }

    #[test]
    fn removed_worktree_is_restored_at_same_path_on_its_branch() {
        let repo = scratch_repo("restore");
        let project = repo.to_string_lossy().to_string();
        let wt = repo.parent().unwrap().join("worktrees/task-review");
        fs::create_dir_all(wt.parent().unwrap()).unwrap();
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "task-review",
                wt.to_str().unwrap(),
            ],
        );
        fs::write(wt.join("scratch.txt"), "uncommitted").unwrap();

        remove_worktree(&project, &wt);
        assert!(!wt.exists());
        assert!(branch_exists(&project, "task-review"));

        restore_worktree(
            &project,
            &wt,
            "task-review",
            &[],
            &["touch setup-ran".into()],
        )
        .unwrap();
        assert_eq!(
            git(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]),
            "task-review"
        );
        assert!(wt.join("setup-ran").exists());

        let _ = fs::remove_dir_all(repo.parent().unwrap());
    }

    #[test]
    fn worktree_removed_by_hand_is_restored() {
        let repo = scratch_repo("by-hand");
        let project = repo.to_string_lossy().to_string();
        let wt = repo.parent().unwrap().join("worktrees/task-main");
        fs::create_dir_all(wt.parent().unwrap()).unwrap();
        git(&repo, &["branch", "task"]);
        git(
            &repo,
            &["worktree", "add", "-q", wt.to_str().unwrap(), "task"],
        );
        fs::remove_dir_all(&wt).unwrap();

        restore_worktree(&project, &wt, "task", &[], &[]).unwrap();
        assert_eq!(git(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]), "task");

        let _ = fs::remove_dir_all(repo.parent().unwrap());
    }

    #[test]
    fn record_branch_is_task_branch_for_main_else_session_branch() {
        let record = |session: &str| crate::config::SessionRecord {
            project_name: "p".into(),
            project_path: "/p".into(),
            task_name: "t".into(),
            task_branch: "feat".into(),
            session_name: session.into(),
            use_worktree: true,
            archived: false,
            agent: "claude".into(),
            remote_control: false,
            claude_session_id: None,
        };
        assert_eq!(record_branch(&record(MAIN_SESSION)), "feat");
        assert_eq!(record_branch(&record("code review")), "feat-code-review");
    }

    #[test]
    fn herdr_skills_are_written_and_a_missing_programs_taken_out() {
        let dir = std::env::temp_dir().join(format!("sr-herdr-skills-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("herdr-app")).unwrap();
        fs::write(dir.join("herdr-app/SKILL.md"), "stale").unwrap();

        let hc = herdr_skill_md("hc", HERDR_SKILLS[0].1, "# hc manual\n");
        install_herdr_skills(&dir, &[("hc", Some(hc.clone())), ("herdr-app", None)]);

        assert_eq!(fs::read_to_string(dir.join("hc/SKILL.md")).unwrap(), hc);
        assert!(hc.starts_with("---\nname: hc\ndescription: "));
        assert!(!dir.join("herdr-app").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn herdr_skill_descriptions_are_plain_yaml() {
        for (_, description) in HERDR_SKILLS {
            assert!(
                !description.contains(": ") && !description.contains('\n'),
                "{description}"
            );
        }
    }
}
