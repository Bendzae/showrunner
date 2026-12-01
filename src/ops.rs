//! Task and session operations shared by the HTTP server and the CLI, so both
//! headless entry points create and delete things exactly like the TUI does.

use std::collections::HashSet;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::agent::AgentKind;
use crate::config::{self, Config, Project, SessionRecord};
use crate::session;

/// The agent new sessions run: an explicit `--agent` value wins, else the
/// config's `default_agent`, else Claude.
pub fn resolve_agent(cfg: &Config, explicit: Option<&str>) -> Result<AgentKind> {
    match explicit {
        Some(id) => crate::agent::parse_agent_id(id),
        None => Ok(AgentKind::from_id(&cfg.default_agent).unwrap_or_default()),
    }
}

/// Create a session for a task and persist its record.
pub fn create_task_session(
    cfg: &Config,
    project: &Project,
    task_name: &str,
    branch: &str,
    session_name: String,
    use_worktree: bool,
    prompt: Option<&str>,
    agent: AgentKind,
) -> Result<String> {
    let cm_name = session::create_session(
        &project.name,
        &project.path,
        task_name,
        branch,
        &session_name,
        use_worktree,
        &project.copy_patterns,
        &project.setup_commands,
        prompt,
        &cfg.startup_skills,
        agent,
    )?;

    config::add_session_record(
        &cm_name,
        config::SessionRecord {
            project_name: project.name.clone(),
            project_path: project.path.clone(),
            task_name: task_name.to_string(),
            task_branch: branch.to_string(),
            session_name,
            use_worktree,
            archived: false,
            agent: agent.id().to_string(),
            remote_control: false,
            claude_session_id: session::claude_session_id(&cm_name),
        },
    );

    Ok(cm_name)
}

/// Create a task (branch + config entry) and its main session.
/// `branch` defaults to a branch name derived from the task name.
/// `base` sets the task's base branch (for stacking); a newly created task
/// branch starts from it instead of main.
/// Returns the task's branch and the main session's name.
pub fn create_task(
    cfg: &Config,
    project: &Project,
    task_name: &str,
    branch: Option<&str>,
    base: Option<&str>,
    group: Option<&str>,
    prompt: Option<&str>,
    linear: Option<String>,
    agent: AgentKind,
) -> Result<(String, String)> {
    let task_name = task_name.trim();
    if task_name.is_empty() {
        bail!("task name is required");
    }
    if session::is_adhoc_marker(task_name) {
        bail!("'adhoc' is a reserved task name");
    }
    if project.tasks.iter().any(|t| t.name == task_name) {
        bail!(
            "task '{task_name}' already exists in project '{}'",
            project.name
        );
    }

    let branch = branch
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| session::to_branch_name(task_name));
    if branch.is_empty() {
        bail!("task name produces an empty branch name");
    }
    if branch == "main" || branch == "master" {
        bail!("'{branch}' cannot be used as a task branch");
    }

    let base = base.map(str::trim).filter(|b| !b.is_empty());
    if let Some(base) = base {
        if base == branch {
            bail!("base branch can't be the task branch itself");
        }
        if !session::branch_exists(&project.path, base) {
            bail!(
                "base branch '{base}' does not exist in {} (create it first, or check the name)",
                project.path
            );
        }
    }

    if !session::branch_exists(&project.path, &branch) {
        session::create_task_branch(&project.path, &branch, base)?;
    }
    if base.is_some() {
        session::record_base_branch(&project.path, &branch, base);
    }

    let (project_name, task, branch_for_config) =
        (project.name.clone(), task_name.to_string(), branch.clone());
    let base_for_config = base.map(str::to_string);
    let group_for_config = group.map(str::to_string);
    Config::modify(move |c| {
        c.add_task(&project_name, task.clone(), branch_for_config);
        c.set_task_base_branch(&project_name, &task, base_for_config);
        c.set_task_group(&project_name, &task, group_for_config);
        c.set_task_linear(&project_name, &task, linear);
    })?;

    let cm_name = create_task_session(
        cfg,
        project,
        task_name,
        &branch,
        session::MAIN_SESSION.to_string(),
        true,
        prompt,
        agent,
    )?;

    Ok((branch, cm_name))
}

pub struct PrTask {
    pub branch: String,
    pub base: Option<String>,
    pub linear: Option<String>,
}

/// What a task to review or continue a PR takes from it: its branch, its base
/// unless that is the default one, and the Linear issue it mentions (a URL in
/// its body, or an id like ENG-123 in its branch, title or body that Linear
/// knows). `pr` is anything `gh pr view` takes.
pub fn pr_task(project_path: &str, pr: &str) -> Result<PrTask> {
    let output = std::process::Command::new("gh")
        .args([
            "pr",
            "view",
            pr,
            "--json",
            "headRefName,baseRefName,isCrossRepository,title,body",
        ])
        .current_dir(project_path)
        .output()?;
    if !output.status.success() {
        bail!(
            "no PR {pr}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let pr_json: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    if pr_json["isCrossRepository"].as_bool() == Some(true) {
        bail!("PR {pr} comes from a fork; its branch isn't on origin");
    }
    let text = |key: &str| pr_json[key].as_str().unwrap_or_default().to_string();
    let (branch, title, body) = (text("headRefName"), text("title"), text("body"));
    let base = pr_json["baseRefName"]
        .as_str()
        .filter(|b| !matches!(*b, "main" | "master") && session::branch_exists(project_path, b))
        .map(str::to_string);
    let linear = linear_issue_urls(&body).into_iter().next().or_else(|| {
        linear_ids(&format!("{branch} {title} {body}"))
            .iter()
            .take(3)
            .find_map(|id| linear_issue(id).ok().map(|issue| issue.url))
    });
    Ok(PrTask {
        branch,
        base,
        linear,
    })
}

fn linear_issue_urls(text: &str) -> Vec<String> {
    text.split(|c: char| c.is_whitespace() || "()[]<>\"'".contains(c))
        .filter(|w| w.starts_with("https://linear.app/") && w.contains("/issue/"))
        .map(|w| w.trim_end_matches(['/', '.', ',']).to_string())
        .collect()
}

/// Words shaped like Linear ids (`ENG-123`, or the start of `eng-123-fix-x`),
/// uppercased, first seen first.
fn linear_ids(text: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for word in text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-') {
        let mut parts = word.split('-');
        let (Some(team), Some(number)) = (parts.next(), parts.next()) else {
            continue;
        };
        let id = format!("{team}-{number}").to_ascii_uppercase();
        if (2..=10).contains(&team.len())
            && team.chars().all(|c| c.is_ascii_alphabetic())
            && !number.is_empty()
            && number.chars().all(|c| c.is_ascii_digit())
            && !ids.contains(&id)
        {
            ids.push(id);
        }
    }
    ids
}

/// Create an additional session on an existing task, numbered like the TUI does.
pub fn create_session(
    cfg: &Config,
    project: &Project,
    task_name: &str,
    branch: &str,
    use_worktree: bool,
    prompt: Option<&str>,
    agent: AgentKind,
) -> Result<String> {
    let sessions = session::list_sessions()?;
    let session_name =
        session::next_session_number(&project.name, task_name, &sessions).to_string();
    create_task_session(
        cfg,
        project,
        task_name,
        branch,
        session_name,
        use_worktree,
        prompt,
        agent,
    )
}

/// Delete a task: kill its sessions, remove their worktrees/branches, drop the
/// session records and the config entry.
pub fn delete_task(project: &Project, task_name: &str) -> Result<()> {
    let task = project
        .tasks
        .iter()
        .find(|t| t.name == task_name)
        .ok_or_else(|| anyhow::anyhow!("task '{task_name}' not found"))?;

    let sessions = session::list_sessions().unwrap_or_default();
    session::delete_task(
        &project.name,
        &project.path,
        &task.name,
        &task.branch,
        &sessions,
    );
    config::remove_task_session_records(&project.name, &task.name);

    let (project_name, task_name) = (project.name.clone(), task_name.to_string());
    Config::modify(move |c| {
        c.remove_task(&project_name, &task_name);
    })?;

    Ok(())
}

/// Whether a session name belongs to a task's main session (an adhoc session
/// may be called main too: it's no task's).
pub fn is_main_session_name(cm_name: &str) -> bool {
    let mut parts = cm_name.rsplitn(3, "__");
    let (Some(name), Some(task)) = (parts.next(), parts.next()) else {
        return false;
    };
    session::is_main_session(name) && !session::is_adhoc_marker(task)
}

/// Kill a session, removing its worktree and per-session branch.
/// Main sessions are owned by their task — delete the task instead.
pub fn kill_session(cm_name: &str) -> Result<()> {
    if is_main_session_name(cm_name) {
        bail!("the main session can't be killed — delete the task instead");
    }

    let fallback = config::load_sessions()
        .get(cm_name)
        .filter(|r| r.use_worktree)
        .map(|r| session::SessionCleanupInfo {
            project_path: r.project_path.clone(),
            worktree_path: session::worktree_dir(&r.project_name, &r.task_name, &r.session_name)
                .to_string_lossy()
                .to_string(),
            branch_name: Some(format!(
                "{}-{}",
                session::sanitize(&r.task_branch),
                session::sanitize(&r.session_name)
            )),
            task_branch: Some(r.task_branch.clone()),
        });

    session::kill_session_with_fallback(cm_name, fallback)?;
    config::remove_session_record(cm_name);
    Ok(())
}

/// Look up a project by name in the loaded config.
pub fn find_project<'a>(cfg: &'a Config, name: &str) -> Result<&'a Project> {
    cfg.projects
        .iter()
        .find(|p| p.name == name)
        .ok_or_else(|| anyhow::anyhow!("project '{name}' not found"))
}

/// What another machine needs to pick a session up: its task (recreated there
/// if missing) and the branch it works on, which `export_session` has pushed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionExport {
    pub project_name: String,
    pub task_name: String,
    pub task_branch: String,
    pub base_branch: Option<String>,
    pub group: Option<String>,
    pub session_name: String,
    pub agent: String,
    pub branch: String,
}

/// Commit whatever the session's worktree holds and push its branch, so the
/// session can be recreated from origin elsewhere.
pub fn export_session(cfg: &Config, cm_name: &str) -> Result<SessionExport> {
    let record = config::load_sessions()
        .remove(cm_name)
        .ok_or_else(|| anyhow::anyhow!("no session record for {cm_name}"))?;
    if !record.use_worktree {
        bail!("sessions without a worktree can't be moved");
    }
    let worktree = session::worktree_dir(
        &record.project_name,
        &record.task_name,
        &record.session_name,
    )
    .to_string_lossy()
    .to_string();
    let branch = session::current_branch(&worktree)
        .ok_or_else(|| anyhow::anyhow!("could not read the branch of {worktree}"))?;

    if session::worktree_is_dirty(&worktree) {
        let message = format!(
            "Handoff: {}",
            session::next_commit_message(&worktree, &record.session_name)
        );
        session::commit_all(&worktree, &message)?;
    }
    session::push_branch(&record.project_path, &branch)?;

    let task = cfg.find_task(&record.project_name, &record.task_name);
    Ok(SessionExport {
        project_name: record.project_name,
        task_name: record.task_name,
        task_branch: record.task_branch,
        base_branch: task.and_then(|t| t.base_branch.clone()),
        group: task.and_then(|t| t.group.clone()),
        session_name: record.session_name,
        agent: record.agent,
        branch,
    })
}

/// Recreate an exported session here: register its task if needed, check out
/// its pushed branch in a fresh worktree and start the agent with `prompt`.
pub fn import_session(cfg: &Config, export: &SessionExport, prompt: &str) -> Result<String> {
    let project = find_project(cfg, &export.project_name)?;
    let agent = crate::agent::parse_agent_id(&export.agent)?;
    let sessions = session::list_sessions().unwrap_or_default();
    if !session::sessions_for_task(&project.name, &export.task_name, &sessions)
        .iter()
        .all(|s| s.session_name != session::sanitize(&export.session_name))
    {
        bail!(
            "session {}/{}/{} already exists here",
            project.name,
            export.task_name,
            export.session_name
        );
    }

    if !project.tasks.iter().any(|t| t.name == export.task_name) {
        let (project_name, task_name) = (project.name.clone(), export.task_name.clone());
        let (branch, base, group) = (
            export.task_branch.clone(),
            export.base_branch.clone(),
            export.group.clone(),
        );
        Config::modify(move |c| {
            c.add_task(&project_name, task_name.clone(), branch);
            c.set_task_base_branch(&project_name, &task_name, base);
            c.set_task_group(&project_name, &task_name, group);
        })?;
    }

    let cm_name = session::create_session_with(
        &project.name,
        &project.path,
        &export.task_name,
        &export.task_branch,
        &export.session_name,
        true,
        &project.copy_patterns,
        &project.setup_commands,
        Some(prompt),
        &cfg.startup_skills,
        agent,
        session::Checkout::PushedBranch,
    )?;
    config::add_session_record(
        &cm_name,
        config::SessionRecord {
            project_name: project.name.clone(),
            project_path: project.path.clone(),
            task_name: export.task_name.clone(),
            task_branch: export.task_branch.clone(),
            session_name: export.session_name.clone(),
            use_worktree: true,
            archived: false,
            agent: agent.id().to_string(),
            remote_control: false,
            claude_session_id: session::claude_session_id(&cm_name),
        },
    );
    Ok(cm_name)
}

/// Drop a session that now lives on another machine: kill it and remove its
/// worktree and record, but keep the branch (origin has it; a later move back
/// fast-forwards it).
///
/// `from_inside`: the caller runs in that very session (an agent moving
/// itself) — the record and worktree go first, the kill last.
pub fn release_session(cm_name: &str, from_inside: bool) -> Result<()> {
    let record = config::load_sessions()
        .remove(cm_name)
        .ok_or_else(|| anyhow::anyhow!("no session record for {cm_name}"))?;
    let worktree = session::worktree_dir(
        &record.project_name,
        &record.task_name,
        &record.session_name,
    )
    .to_string_lossy()
    .to_string();
    if from_inside {
        config::remove_session_record(cm_name);
    }
    session::remove_session_keep_branch(cm_name, &record.project_path, &worktree, from_inside);
    if !from_inside {
        config::remove_session_record(cm_name);
    }
    Ok(())
}

/// Outcome of [`restore_sessions`]: refs recreated, and `ref: error` for those
/// that couldn't be.
#[derive(Debug, Default)]
pub struct RestoreReport {
    pub restored: Vec<String>,
    pub failures: Vec<String>,
}

/// Recreate saved sessions that are no longer running (the machine
/// rebooted). Whether to recreate or prune depends on the task still existing
/// in the config — not on liveness — so sessions come back after a
/// restart, while those of deleted tasks are reaped instead of resurrected.
/// `coordinator`: start the Coordinator too. A machine the person's Herdr
/// reaches over ssh has none: theirs runs where Herdr does.
pub fn restore_sessions(cfg: &Config, coordinator: bool) -> RestoreReport {
    let mut report = RestoreReport::default();
    session::label_for_herdr();
    if coordinator {
        match session::ensure_coordinator() {
            Ok(true) => report.restored.push("coordinator".to_string()),
            Ok(false) => {}
            Err(e) => report.failures.push(format!("coordinator: {e}")),
        }
    }
    if !cfg.routines.is_empty() {
        match crate::routines::ensure_scheduler() {
            Ok(true) => report.restored.push("routine scheduler".to_string()),
            Ok(false) => {}
            Err(e) => report.failures.push(format!("routine scheduler: {e}")),
        }
    }
    let saved = config::load_sessions();
    if saved.is_empty() {
        return report;
    }
    let live: Vec<session::LiveSession> = session::list_sessions().unwrap_or_default();
    let live_names: HashSet<&str> = live.iter().map(|s| s.name.as_str()).collect();
    // Recreating a session still running in tmux would run its agent twice on
    // one conversation: those move with `migrate`.
    let in_tmux: HashSet<String> = crate::migrate::tmux_sessions().into_iter().collect();

    for (cm_name, record) in &saved {
        if record.archived || live_names.contains(cm_name.as_str()) {
            continue;
        }
        if in_tmux.contains(cm_name) {
            report.failures.push(format!(
                "{}/{}/{}: still running in tmux (move it with `showrunner migrate`)",
                record.project_name, record.task_name, record.session_name
            ));
            continue;
        }
        let reference = format!(
            "{}/{}/{}",
            record.project_name, record.task_name, record.session_name
        );

        if session::is_adhoc_marker(&record.task_name) {
            // Adhoc sessions are project-scoped: recreate while the project
            // exists, otherwise prune.
            if !cfg.project_exists(&record.project_path) {
                config::remove_session_record(cm_name);
            } else {
                match session::recreate_adhoc_session(cm_name, record) {
                    Ok(_) => report.restored.push(reference),
                    Err(e) => report.failures.push(format!("{reference}: {e}")),
                }
            }
            continue;
        }

        // Task-scoped: match by branch (+ project path) rather than the display
        // names, which can drift when the config is edited by hand.
        match cfg.find_task_by_branch(&record.project_path, &record.task_branch) {
            Some(_) => {
                let project = cfg.projects.iter().find(|p| p.path == record.project_path);
                match recreate_task_session(project, cm_name, record) {
                    Ok(true) => report.restored.push(reference),
                    Ok(false) => {}
                    Err(e) => report.failures.push(format!("{reference}: {e}")),
                }
            }
            None => {
                // The task is gone from the config: reap the orphan (worktree,
                // cached context, record); the git branch is kept.
                session::cleanup_orphan_session(record);
                config::remove_session_record(cm_name);
            }
        }
    }
    report
}

/// Start a recorded session that isn't running, resuming its conversation.
pub fn resume_session(cfg: &Config, cm_name: &str) -> Result<()> {
    let record = session_record(cm_name)?;
    if session::list_sessions()?.iter().any(|s| s.name == cm_name) {
        bail!("{cm_name} is already running");
    }
    if crate::migrate::tmux_sessions().iter().any(|s| s == cm_name) {
        bail!("it still runs in tmux: move it with `showrunner migrate`");
    }
    if record.archived {
        bail!("its task is archived: unarchive the task instead");
    }
    if session::is_adhoc_marker(&record.task_name) {
        session::recreate_adhoc_session(cm_name, &record)?;
        return Ok(());
    }
    let project = cfg.projects.iter().find(|p| p.path == record.project_path);
    if !recreate_task_session(project, cm_name, &record)? {
        bail!("its branch is gone, so the session was dropped");
    }
    Ok(())
}

/// End a session's agent and resume its conversation in a new terminal, so
/// it picks up changed agent config (settings, plugins, MCP servers).
pub fn restart_session(cfg: &Config, cm_name: &str) -> Result<()> {
    session::end_agent(cm_name);
    if cm_name == session::COORDINATOR {
        session::ensure_coordinator()?;
        return Ok(());
    }
    resume_session(cfg, cm_name)
}

/// Recreate a task session from its record. A missing worktree (the task was
/// archived, or it was removed by hand) is first rebuilt at its old path from
/// the session branch, so the agent resumes the old conversation. When that
/// branch is gone too the record is dropped and `Ok(false)` returned.
pub fn recreate_task_session(
    project: Option<&Project>,
    cm_name: &str,
    record: &SessionRecord,
) -> Result<bool> {
    if session::record_worktree_missing(record) {
        if !session::branch_exists(&record.project_path, &session::record_branch(record)) {
            config::remove_session_record(cm_name);
            return Ok(false);
        }
        let (copy_patterns, setup_commands) = project
            .map(|p| (&p.copy_patterns[..], &p.setup_commands[..]))
            .unwrap_or_default();
        session::restore_record_worktree(record, copy_patterns, setup_commands)?;
    }
    session::recreate_session(cm_name, record)?;
    Ok(true)
}

/// PR details for a task branch, from the on-disk cache when it is younger than
/// `max_age`, else freshly from `gh` (and cached). Absence of a PR is cached
/// too, so branches without one don't cost a `gh` call per listing.
pub fn cached_pr_info(
    project_name: &str,
    project_path: &str,
    branch: &str,
    max_age: std::time::Duration,
) -> Option<session::PrInfo> {
    let path = config::pr_cache_path(project_name, branch);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Some(cached) = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        && cached["fetched_at"]
            .as_u64()
            .is_some_and(|t| now.saturating_sub(t) < max_age.as_secs())
    {
        return session::PrInfo::from_json(&cached["pr"]);
    }

    let info = session::get_pr_info(project_path, branch);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let entry = serde_json::json!({
        "fetched_at": now,
        "pr": info.as_ref().map(|i| i.to_json()),
    });
    let _ = std::fs::write(&path, entry.to_string());
    if let Some(info) = &info {
        let _ = std::fs::write(config::pr_url_path(project_name, branch), &info.url);
    }
    info
}

/// The workflow state (`{ name, color, type }`) of the task's Linear ticket,
/// cached in the task dir for `max_age`. `None` without a Linear token or
/// when Linear can't be reached.
pub fn cached_linear_state(
    project_name: &str,
    branch: &str,
    ticket_id: &str,
    workspace: Option<&str>,
    max_age: std::time::Duration,
) -> Option<serde_json::Value> {
    let path = config::linear_cache_path(project_name, branch);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Some(cached) = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        && cached["ticket"] == ticket_id
        && cached["fetched_at"]
            .as_u64()
            .is_some_and(|t| now.saturating_sub(t) < max_age.as_secs())
    {
        return Some(cached["state"].clone()).filter(|s| !s.is_null());
    }

    let token = linear_token(workspace)?;
    let state = fetch_linear_state(ticket_id, &token);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let entry = serde_json::json!({ "fetched_at": now, "ticket": ticket_id, "state": state });
    let _ = std::fs::write(&path, entry.to_string());
    state
}

/// A Linear API token: `LINEAR_API_KEY`, else the one the `linear` CLI keeps
/// in the macOS keychain for `workspace`.
fn linear_token(workspace: Option<&str>) -> Option<String> {
    if let Some(key) = std::env::var("LINEAR_API_KEY")
        .ok()
        .filter(|k| !k.is_empty())
    {
        return Some(key);
    }
    if !cfg!(target_os = "macos") {
        return None;
    }
    let output = std::process::Command::new("security")
        .args([
            "find-generic-password",
            "-s",
            "linear-cli",
            "-a",
            workspace?,
            "-w",
        ])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn fetch_linear_state(ticket_id: &str, token: &str) -> Option<serde_json::Value> {
    let data = linear_query(
        "query($id: String!) { issue(id: $id) { state { name color type } } }",
        ticket_id,
        token,
    )?;
    Some(data["issue"]["state"].clone()).filter(|s| s.is_object())
}

/// A Linear ticket's content for reading: title, state, people, description
/// and its latest comments, fetched live.
pub fn linear_ticket(ticket_id: &str, workspace: Option<&str>) -> Result<serde_json::Value> {
    let token = linear_token(workspace).ok_or_else(|| {
        anyhow::anyhow!("no Linear token: set LINEAR_API_KEY or log in with the linear CLI")
    })?;
    let data = linear_query(
        "query($id: String!) { issue(id: $id) { \
           identifier title url description priorityLabel \
           state { name color type } assignee { displayName } creator { displayName } \
           labels { nodes { name color } } \
           comments(last: 10) { nodes { body createdAt user { displayName } } } } }",
        ticket_id,
        &token,
    )
    .ok_or_else(|| anyhow::anyhow!("could not fetch {ticket_id} from Linear"))?;
    let issue = data["issue"].clone();
    if !issue.is_object() {
        bail!("Linear has no ticket {ticket_id}");
    }
    Ok(issue)
}

pub struct LinearIssue {
    pub identifier: String,
    pub title: String,
    pub url: String,
    pub branch_name: String,
}

/// Look up a Linear issue (URL or id like `ENG-123`) with the `linear` CLI.
pub fn linear_issue(reference: &str) -> Result<LinearIssue> {
    let output = std::process::Command::new("linear")
        .args([
            "issue",
            "view",
            reference.trim(),
            "--json",
            "--no-comments",
            "--no-download",
            "--no-input",
        ])
        .output()
        .context("could not run the linear CLI")?;
    if !output.status.success() {
        bail!(
            "linear issue view failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let issue: serde_json::Value =
        serde_json::from_slice(&output.stdout).context("could not parse the linear CLI output")?;
    let field = |name: &str| issue[name].as_str().unwrap_or_default().to_string();
    Ok(LinearIssue {
        identifier: field("identifier"),
        title: field("title"),
        url: field("url"),
        branch_name: field("branchName"),
    })
}

/// The initial prompt of a task created from a Linear ticket.
pub fn ticket_prompt(identifier: &str) -> String {
    format!(
        "Read the Linear ticket {identifier} linked to this task (`showrunner session ticket`) and start working on it."
    )
}

/// Run a GraphQL query taking one `$id` against Linear and return its `data`.
fn linear_query(query: &str, id: &str, token: &str) -> Option<serde_json::Value> {
    use std::io::Write;
    let body = serde_json::json!({ "query": query, "variables": { "id": id } });
    // The token goes in on stdin (`-H @-`) so it never shows in the process list.
    let mut child = std::process::Command::new("curl")
        .args([
            "-sf",
            "--max-time",
            "10",
            "-X",
            "POST",
            "https://api.linear.app/graphql",
            "-H",
            "Content-Type: application/json",
            "-H",
            "@-",
            "-d",
            &body.to_string(),
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    child
        .stdin
        .take()?
        .write_all(format!("Authorization: {token}\n").as_bytes())
        .ok()?;
    let output = child.wait_with_output().ok()?;
    if !output.status.success() {
        return None;
    }
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    Some(response["data"].clone()).filter(|d| d.is_object())
}

/// A task's PR for reading: title, state, checks and unresolved review
/// threads, fetched live through `gh`.
pub fn pr_details(project_path: &str, branch: &str) -> Result<serde_json::Value> {
    let gh = |args: &[&str]| -> Result<serde_json::Value> {
        let output = std::process::Command::new("gh")
            .args(args)
            .current_dir(project_path)
            .output()?;
        if !output.status.success() {
            bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
        }
        Ok(serde_json::from_slice(&output.stdout)?)
    };

    let pr = gh(&[
        "pr",
        "view",
        branch,
        "--json",
        "number,title,url,state,isDraft,reviewDecision,statusCheckRollup,additions,deletions,changedFiles",
    ])
    .map_err(|e| anyhow::anyhow!("no PR for {branch}: {e}"))?;

    let checks: Vec<serde_json::Value> = pr["statusCheckRollup"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|run| {
            // CheckRun: status + conclusion; StatusContext: state.
            let outcome = run["conclusion"]
                .as_str()
                .filter(|c| !c.is_empty())
                .or_else(|| run["state"].as_str())
                .unwrap_or("");
            let state = match outcome {
                "SUCCESS" => "pass",
                "FAILURE" | "ERROR" | "TIMED_OUT" | "CANCELLED" | "ACTION_REQUIRED"
                | "STARTUP_FAILURE" => "fail",
                "SKIPPED" | "NEUTRAL" | "STALE" => "skipped",
                _ => "pending",
            };
            serde_json::json!({
                "name": run["name"].as_str().or_else(|| run["context"].as_str()),
                "state": state,
                "url": run["detailsUrl"].as_str().or_else(|| run["targetUrl"].as_str()),
            })
        })
        .collect();

    let number = pr["number"].as_u64().unwrap_or(0).to_string();
    let threads = gh(&[
        "api",
        "graphql",
        "-F",
        "owner={owner}",
        "-F",
        "repo={repo}",
        "-F",
        &format!("number={number}"),
        "-f",
        "query=query($owner: String!, $repo: String!, $number: Int!) { repository(owner: $owner, name: $repo) { pullRequest(number: $number) { reviewThreads(first: 100) { nodes { isResolved path line comments(first: 1) { nodes { author { login } body url } } } } } } }",
    ])
    .map(|v| {
        v["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|t| t["isResolved"] == false)
            .map(|t| {
                let first = &t["comments"]["nodes"][0];
                serde_json::json!({
                    "path": t["path"],
                    "line": t["line"],
                    "author": first["author"]["login"],
                    "body": first["body"],
                    "url": first["url"],
                })
            })
            .collect::<Vec<_>>()
    })
    .unwrap_or_default();

    let state = match (pr["state"].as_str(), pr["isDraft"].as_bool()) {
        (Some("MERGED"), _) => "merged",
        (Some("CLOSED"), _) => "closed",
        (_, Some(true)) => "draft",
        _ => "open",
    };
    Ok(serde_json::json!({
        "number": pr["number"],
        "title": pr["title"],
        "url": pr["url"],
        "state": state,
        "review": pr["reviewDecision"],
        "additions": pr["additions"],
        "deletions": pr["deletions"],
        "changed_files": pr["changedFiles"],
        "checks": checks,
        "threads": threads,
    }))
}

/// Register a git repository as a project; returns its name (`name`, else the
/// folder's).
pub fn add_project(path: &str, name: Option<&str>) -> Result<String> {
    let path = std::path::PathBuf::from(crate::app::expand_tilde(path.trim()));
    if !path.is_dir() {
        bail!("{} is not a directory", path.display());
    }
    let path = path.canonicalize().unwrap_or(path);
    if !path.join(".git").is_dir() {
        bail!("{} is not a git repository", path.display());
    }
    let path_str = path.to_string_lossy().to_string();
    let name = name
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .or_else(|| path.file_name().map(|n| n.to_string_lossy().to_string()))
        .unwrap_or_else(|| "unknown".into());
    if Config::load()?.has_project_at(&path_str) {
        bail!("{path_str} is already a project");
    }
    let added = name.clone();
    Config::modify(move |c| c.add_project(added, path_str))?;
    Ok(name)
}

/// Delete a project: every task's sessions, worktrees and branches, its
/// folders under the data dir, and the config entry. The repository itself
/// stays.
pub fn delete_project(project: &Project) -> Result<()> {
    let sessions = session::list_sessions().unwrap_or_default();
    for task in &project.tasks {
        session::delete_task(
            &project.name,
            &project.path,
            &task.name,
            &task.branch,
            &sessions,
        );
    }
    for adhoc in session::adhoc_sessions_for_project(&project.name, &sessions) {
        let _ = session::kill_session(&adhoc.name);
    }
    session::cleanup_project_dirs(&project.name);
    config::remove_project_session_records(&project.name);
    let path = project.path.clone();
    Config::modify(move |c| c.remove_project(&path))?;
    Ok(())
}

/// Archive a task: its sessions stop and their worktrees go (branches stay),
/// and the records are kept so unarchiving brings them back. Returns how many
/// sessions were running.
pub fn archive_task(project: &Project, task_name: &str) -> Result<usize> {
    find_task(project, task_name)?;
    let (project_name, task) = (project.name.clone(), task_name.to_string());
    Config::modify(move |c| {
        c.set_task_archived(&project_name, &task, true);
    })?;
    config::set_task_session_records_archived(&project.name, task_name, true);

    let sessions = session::list_sessions().unwrap_or_default();
    let live = session::sessions_for_task(&project.name, task_name, &sessions);
    for s in &live {
        let _ = session::kill_session_only(&s.name);
    }
    for record in config::load_sessions().values() {
        if record.belongs_to(&project.name, task_name) {
            session::remove_record_worktree(record);
        }
    }
    Ok(live.len())
}

/// Bring an archived task back with its sessions, each resuming its
/// conversation in a recreated worktree. Returns the sessions restored and
/// `session: error` for those that couldn't be.
pub fn unarchive_task(project: &Project, task_name: &str) -> Result<(usize, Vec<String>)> {
    find_task(project, task_name)?;
    let (project_name, task) = (project.name.clone(), task_name.to_string());
    Config::modify(move |c| {
        c.set_task_archived(&project_name, &task, false);
    })?;
    config::set_task_session_records_archived(&project.name, task_name, false);

    let mut restored = 0;
    let mut failed = Vec::new();
    for (cm_name, record) in &config::load_sessions() {
        if !record.belongs_to(&project.name, task_name) {
            continue;
        }
        match recreate_task_session(Some(project), cm_name, record) {
            Ok(true) => restored += 1,
            Ok(false) => {}
            Err(e) => failed.push(format!("{}: {e}", record.session_name)),
        }
    }
    Ok((restored, failed))
}

pub fn find_task<'a>(project: &'a Project, task_name: &str) -> Result<&'a config::Task> {
    project
        .tasks
        .iter()
        .find(|t| t.name == task_name)
        .ok_or_else(|| {
            anyhow::anyhow!("task '{task_name}' not found in project '{}'", project.name)
        })
}

/// Start an adhoc session: the agent in the project directory, on whatever
/// branch is checked out there, starting on `prompt` when given.
pub fn create_adhoc_session(
    cfg: &Config,
    project: &Project,
    name: &str,
    agent: AgentKind,
    prompt: Option<&str>,
) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        bail!("an adhoc session needs a name");
    }
    let cm_name = session::build_session_name(&project.name, session::ADHOC_MARKER, name);
    if session::list_sessions()?.iter().any(|s| s.name == cm_name) {
        bail!("adhoc session '{name}' already exists");
    }
    let cm_name = session::create_adhoc_session(
        &project.name,
        &project.path,
        name,
        &cfg.startup_skills,
        agent,
        prompt,
    )?;
    config::add_session_record(
        &cm_name,
        SessionRecord {
            project_name: project.name.clone(),
            project_path: project.path.clone(),
            task_name: session::ADHOC_MARKER.to_string(),
            task_branch: String::new(),
            session_name: name.to_string(),
            use_worktree: false,
            archived: false,
            agent: agent.id().to_string(),
            remote_control: false,
            claude_session_id: session::claude_session_id(&cm_name),
        },
    );
    Ok(cm_name)
}

/// A live session's record, which knows its task and worktree.
fn session_record(cm_name: &str) -> Result<SessionRecord> {
    config::load_sessions()
        .remove(cm_name)
        .ok_or_else(|| anyhow::anyhow!("no session record for {cm_name}"))
}

fn session_worktree(record: &SessionRecord) -> Result<String> {
    if !record.use_worktree {
        bail!("the session has no worktree");
    }
    Ok(session::worktree_dir(
        &record.project_name,
        &record.task_name,
        &record.session_name,
    )
    .to_string_lossy()
    .to_string())
}

/// Merge a session's branch into its task branch, first committing what its
/// worktree holds (with `message`, else a numbered default).
pub fn merge_session(cm_name: &str, message: Option<&str>) -> Result<String> {
    if is_main_session_name(cm_name) {
        bail!("the main session is on the task branch already: nothing to merge");
    }
    let record = session_record(cm_name)?;
    let worktree = session_worktree(&record)?;
    if session::worktree_is_dirty(&worktree) {
        let message = message
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| session::next_commit_message(&worktree, &record.session_name));
        session::commit_all(&worktree, &message)?;
    }
    session::merge_session_to_task(
        &record.project_path,
        &record.task_branch,
        &record.session_name,
        &worktree,
    )
}

/// Rebase a session's branch onto its task branch.
pub fn update_session(cm_name: &str) -> Result<String> {
    if is_main_session_name(cm_name) {
        bail!("the main session is the task branch: update the task instead");
    }
    let record = session_record(cm_name)?;
    let worktree = session_worktree(&record)?;
    session::rebase_session_on_task(&record.project_path, &record.task_branch, &worktree)
}

/// The task's PR in the browser; with none yet, push the branch and open a
/// draft one (against the task's base when it has one). Returns its URL.
pub fn open_or_create_pr(project: &Project, task: &config::Task) -> Result<String> {
    if let Some(pr) = session::get_pr_info(&project.path, &task.branch) {
        crate::app::open_url(&pr.url);
        return Ok(pr.url);
    }
    session::push_branch(&project.path, &task.branch).context("pushing the branch")?;
    let mut args = vec![
        "pr",
        "create",
        "--draft",
        "--title",
        &task.name,
        "--body",
        "",
        "--head",
        &task.branch,
    ];
    let base = task.base_branch.as_deref().filter(|b| !b.trim().is_empty());
    if let Some(base) = base {
        args.extend(["--base", base]);
    }
    let out = std::process::Command::new("gh")
        .args(&args)
        .current_dir(&project.path)
        .output()
        .context("running gh")?;
    if !out.status.success() {
        bail!(
            "creating the PR failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
    crate::app::open_url(&url);
    Ok(url)
}

/// What a "Run" acts on: a project (its folder), a task (its first session's
/// worktree) or a session (its worktree).
pub struct RunTarget {
    /// The run terminal's label; see [`session::run_session_name`].
    pub label: String,
    pub cwd: String,
    /// The Herdr space the run terminal shows in.
    pub space: String,
    pub project: String,
}

pub fn run_target_project(project: &Project) -> RunTarget {
    RunTarget {
        label: project.name.clone(),
        cwd: project.path.clone(),
        space: session::project_space(&project.name),
        project: project.name.clone(),
    }
}

pub fn run_target_task(project: &Project, task: &config::Task) -> RunTarget {
    let sessions = session::list_sessions().unwrap_or_default();
    let cwd = session::sessions_for_task(&project.name, &task.name, &sessions)
        .first()
        .and_then(|s| s.worktree_path())
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| project.path.clone());
    RunTarget {
        label: format!("{}-{}", project.name, task.name),
        cwd,
        space: session::task_space(&project.name, &task.name),
        project: project.name.clone(),
    }
}

pub fn run_target_session(project: &Project, live: &session::LiveSession) -> RunTarget {
    RunTarget {
        label: live.name.clone(),
        cwd: live
            .worktree_path()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| project.path.clone()),
        space: session::task_space(&live.project_name, &live.task_name),
        project: project.name.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::{is_main_session_name, linear_ids, linear_issue_urls};

    #[test]
    fn linear_references_come_from_urls_and_id_shaped_words() {
        assert_eq!(
            linear_issue_urls(
                "Fixes [ENG-1](https://linear.app/acme/issue/ENG-1/x). See https://linear.app/acme/team"
            ),
            ["https://linear.app/acme/issue/ENG-1/x"]
        );
        assert_eq!(
            linear_ids("feature/eng-4570-ecr-tags ENG-4570: ECR, UTF-8 and v2-beta"),
            ["ENG-4570", "UTF-8"]
        );
    }

    #[test]
    fn only_a_tasks_main_session_is_main() {
        assert!(is_main_session_name("cm__app__Fix-login__main"));
        assert!(!is_main_session_name("cm__app__Fix-login__2"));
        assert!(!is_main_session_name("cm__app__adhoc__main"));
        assert!(!is_main_session_name("main"));
    }
}
