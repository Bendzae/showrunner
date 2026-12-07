<h1><picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/wordmark-dark.svg">
  <img src="assets/wordmark-light.svg" alt="showrunner" width="330">
</picture></h1>

> Formerly **claude-manager**.

A terminal UI (TUI) for managing multiple coding-agent sessions — Claude Code, Codex CLI and Pi today, more harnesses planned — organized by projects and tasks. Built with Rust using [ratatui](https://github.com/ratatui/ratatui).

Showrunner runs agent sessions in the background in [herdr-core](https://github.com/herdrdev/herdr-core) (`hc`) terminals, letting you organize them into projects and tasks, monitor their status, review diffs, and attach/detach freely.
<img width="800" height="430" alt="showcase-gif" src="https://github.com/user-attachments/assets/63b6a5b1-b821-44b3-b764-481ee40fd33f" />

## Prerequisites

- **Cargo** (Rust 1.85+) — [install via rustup](https://rustup.rs/)
- **herdr-core** (`hc`) — the terminal runtime sessions run in; see [herdr-core](https://github.com/herdrdev/herdr-core) for install. Its terminals survive hc restarts and updates, and show up in the Herdr app
- **Herdr app** (`herdr-app`, recommended) — the frontend: Showrunner's sidebar, panels and menus run as Herdr mods ([herdr.dev](https://herdr.dev), see [In the Herdr app](#in-the-herdr-app))
- **An agent CLI** on your PATH — **Claude Code** (`claude`, the default), **Codex CLI** (`codex`) and/or **Pi** (`pi`) — see [Agent harnesses](#agent-harnesses)
- **git** — for worktree and branch management
- **gh** (optional) — GitHub CLI, for PR creation features
- **hunk** (optional) — the default diff review tool (`r`), a terminal diff viewer ([modem-dev/hunk](https://github.com/modem-dev/hunk)). Installed globally (`npm i -g hunkdiff`) it launches instantly; otherwise it runs via `npx hunkdiff` automatically (Node.js required), fetched on first use.
- **difit** (optional) — an alternative browser-based diff review tool, used when `review_tool = "difit"` is set in config. Installed globally (`npm i -g difit`) it launches instantly; otherwise it runs via `npx difit` automatically (Node.js required).

## Installation

Homebrew (macOS and Linux):

```bash
brew install Bendzae/tap/showrunner
```

Prebuilt binaries (macOS and Linux):

```bash
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/Bendzae/showrunner/releases/latest/download/showrunner-installer.sh | sh
```

Or via cargo:

```bash
cargo install showrunner
```

Data lives in `~/.showrunner/`. Upgrading from claude-manager keeps all projects, tasks and sessions: on first start the old `~/.showrunner/` dir is migrated automatically (renamed, worktree git links repaired, live sessions re-pointed). Remove the old binary with `cargo uninstall claude-manager`.

Or build from source:

```bash
git clone git@github.com:Bendzae/showrunner.git
cd showrunner
cargo install --path .
```

## Usage

```bash
showrunner
```

Launch from any directory. Configuration is stored in `~/.showrunner/config.toml`.

> **Tip:** When you attach to a session (with `Enter`), you're on its hc terminal. Detach with `Ctrl-\` to get back to showrunner; the session keeps running in the background.

> **Moving from tmux:** Older showrunner versions ran sessions in tmux. `showrunner migrate` moves every idle session still running there into hc (killing its tmux session and resuming its conversation in hc), and lists what it left alone: sessions that are working or waiting for you, and Codex/Pi sessions (or Claude ones without a recorded conversation id) that share their folder with other sessions, where resuming would pick the folder's latest conversation rather than their own.

### Concepts

- **Project** — A git repository you want to manage agent sessions for. Added by its filesystem path (`p` prompts for path and name).
- **Task** — A unit of work within a project, tied to a git branch. Each task can have multiple sessions.
- **Session** — An agent instance (Claude Code, Codex CLI or Pi, per `default_agent`/`--agent`) running in its own hc terminal. Sessions can be created with an optional initial prompt, and (by default) in their own git worktree so they don't collide.
- **Main session** (`◆ main`) — Every task has one, created with the task. It works in a worktree with the **task branch itself** checked out, so its commits land on the task branch directly — no merge step. Extra sessions (`n`) get their own `<task-branch>-<name>` branch and merge back into it.
- **Adhoc session** — A project-scoped session that runs the agent directly in the project directory on whatever branch is checked out, with no task or worktree. Created with `A` from a project's context menu and grouped under the project. Handy for quick, throwaway work that doesn't warrant a task.

### Keybindings

All keybindings are customizable via `~/.showrunner/keybindings.toml`. The tables below show the defaults. See [`keybindings.example.toml`](keybindings.example.toml) for a full template.

#### Global

| Key | Action | Config key |
|-----|--------|------------|
| `j/k` or `Up/Down` | Navigate | `move_down` / `move_up` |
| `Enter` | Attach to session (on a task: its main session), or collapse/expand project or group | — |
| `Space` | Collapse/expand project or task | `toggle_collapse` |
| `a` | Open context menu | `context_menu` |
| `p` | Add project | `add_project` |
| `P` | Add one of the remote's projects (with a `[remote]` configured) | `add_remote_project` |
| `/` | Filter projects/tasks/sessions | `search` |
| `Z` | Toggle archived view | `toggle_archive_view` |
| `K` / `J` | Move the selected project, task or group up / down (order is saved) | `move_task_up` / `move_task_down` |
| `t` | Cycle color theme | `cycle_theme` |
| `q` | Quit | `quit` |

`t` cycles through the built-in themes: **default**, **catppuccin**, **tokyo-night**, and **dracula**.

#### Context Menu (press `a` to open)

The context menu shows actions relevant to the selected item. Press the hotkey character to execute directly, or navigate with `j/k` and confirm with `Enter`. Context menu keys are configured under the `[context_menu_keys]` section.

**Project actions:**

| Key | Action | Config key |
|-----|--------|------------|
| `t` | Add task | `add_task` |
| `T` | Add task, choosing the agent harness first | `add_task_with_agent` |
| `l` | Add task from a Linear ticket: named after its title, on its Linear branch, linked, with a session prompted to start on it | `add_task_from_ticket` |
| `A` | New adhoc session | `new_adhoc_session` |
| `x` | Run the project's configured run command | `run` |
| `b` | Checkout branch (fuzzy-search the branch list) | `checkout` |
| `f` | Fetch & pull all branches (`git fetch --all --prune` + ff-only pull) | `fetch_pull` |
| `y` | Copy project path to clipboard | `copy_path` |
| `d` | Delete | `delete` |

The branch checkout picker opens a fuzzy finder over the project's local and remote branches — type to filter, `↑/↓` to navigate, `Enter` to check out (a remote-only branch is checked out as a new local tracking branch).

**Run command** (`x`, available on projects, tasks, and sessions) launches a per-project command in a dedicated hc terminal and attaches to it. The first time you run it for a project you're prompted for the command (e.g. `npm run dev`); it's saved to that project's `run_command` config and reused everywhere afterwards. It runs in the selected item's working directory: the session's worktree for a session, the task's first session worktree (or the project dir) for a task, and the project dir for a project.

Each item shows a green run indicator while it has a live run session — an animated spinner (`⠙`) while the command is still executing, and a static `▷` once it finishes (the shell stays open so you can read its output). Detaching with `Ctrl-\` leaves the command running in the background.

Pressing Run (`x`) again on an item that **already has a live run session** opens a small menu instead of relaunching:

| Key | Action |
|-----|--------|
| `a` | **Attach** — re-attach to the running session |
| `r` | **Restart** — kill and relaunch the run command |
| `k` | **Kill** — stop the run session |

Run sessions are independent per item, so running on a different item starts a separate session. (Outside the TUI they show in `hc ls`, labeled `showrunner.run=cmrun-<name>`, and `hc attach <t>` attaches.)

**Task actions:**

| Key | Action | Config key |
|-----|--------|------------|
| `n` | New session (with worktree) | `new_session` |
| `S` | New session, choosing the agent harness first | `new_session_with_agent` |
| `N` | New session (without worktree) | `new_session_no_worktree` |
| `r` | Review branch-vs-base diff (difit or hunk) | `review` |
| `x` | Run the project's configured run command | `run` |
| `u` | Update/rebase branch onto its base branch (default `main`) | `update` |
| `B` | Set base branch | `set_base_branch` |
| `P` | Push branch | `push` |
| `b` | Checkout branch in project dir | `checkout` |
| `o` | Open/create PR | `open_pr` |
| `l` | Open linked Linear ticket | `open_linear` |
| `g` | Set group (fuzzy picker over existing groups; type a new name to create one) | `group` |
| `R` | Enable/disable Remote Control on the main session (Claude) | `remote_control` |
| `A` | Archive | `archive` |
| `d` | Delete | `delete` |

**Task group actions** (on a group header):

| Key | Action | Config key |
|-----|--------|------------|
| `t` | Add task to the group | `add_task` |
| `g` | Rename group | `group` |
| `G` | Ungroup tasks (dissolve the group) | `ungroup` |

**Session actions:**

| Key | Action | Config key |
|-----|--------|------------|
| `r` | Review uncommitted changes (difit or hunk) | `review` |
| `m` | Merge into task branch | `merge` |
| `u` | Update/rebase onto task branch | `update` |
| `t` | Open/attach a shell terminal in the worktree | `terminal` |
| `x` | Run the project's configured run command | `run` |
| `y` | Copy worktree path to clipboard | `copy_path` |
| `R` | Enable/disable Remote Control (Claude sessions) | `remote_control` |
| `d` | Delete | `delete` |

The main session only offers Review, Terminal, Run, Copy path and Remote Control: it is already on the task branch, so Merge and Update have nothing to do, and it can't be deleted on its own — delete or archive the task instead.

**Remote Control** (`R`, Claude sessions, also adhoc and on a remote host) makes a session show up in the Claude desktop and mobile apps and on claude.ai/code, by sending `/remote-control <name>` into it — no restart. It's named `<machine> · <project> / <task>[ / <session>]`, with `<machine>` from `machine_name` in that machine's config (default: its hostname). Pressing `R` again disconnects it. The setting is kept on the session, so a session recreated after a reboot comes back connected. Same from the CLI: `showrunner session remote-control <session> [on|off]`. Needs a claude.ai login with Remote Control allowed by your org; the first time on a machine Claude asks for consent in the session.

The **Review** action (`r`) launches the configured diff review tool on the relevant diff — branch-vs-base for a task, uncommitted changes for a session. Choose the tool with `review_tool` in `~/.showrunner/config.toml` (`"hunk"`, the default, or `"difit"`):

- **hunk** (default, [modem-dev/hunk](https://github.com/modem-dev/hunk)) opens a terminal viewer in the foreground, suspending the TUI until you exit. Comments you leave are polled from hunk's live review session while it runs and forwarded to the agent session on exit. (A comment added in the last fraction of a second before quitting may be missed, since hunk's session is gone once it closes.)
- **difit** opens a browser-based viewer in the background, so the TUI stays interactive. Any comments you leave are captured on exit and forwarded back to the agent session as a new prompt, so you can review a diff and hand the feedback straight to the agent. When a task review ends with comments and the task has several sessions, a picker asks which session receives them.

```toml
# ~/.showrunner/config.toml
review_tool = "difit"   # or "hunk" (default)
```

### Session Status Indicators

Sessions display their current status:
- **Running** — the agent is actively working
- **Waiting for input** — the agent is waiting for your response
- **Needs you** — the agent stopped on a permission or question dialog (or, for Claude, hit an error such as a lost login); shown as a solid orange ` ! ` badge (each theme's own orange, used for nothing else) at the end of the session's line; its task's line turns orange (with the badge after the name while collapsed), and a collapsed project shows how many of its sessions need you. While the TUI runs, a session that starts needing you also posts a macOS notification — through `terminal-notifier` when installed, so a click brings your terminal forward, else `osascript`; set `notifications = false` in `config.toml` to turn them off
- **Finished** — the agent process has exited

### Hot tasks

A task whose agent exchanged a message (your prompt or a turn — attaching doesn't count) in the last 2 hours shows a 🔥 after its name, so the tasks you're actually working on stand out from the ones waiting on something. It's read from the end of each Claude session's transcript; the order of tasks doesn't change.

### PR Status

Tasks with a pull request (found via `gh`) show it in the `PR` column as `#123` plus two glyphs, refreshed about once a minute. Selecting the task spells the same information out in the status bar.

| Cell | Meaning |
|------|---------|
| `#123` / `#123 draft` / `#123 merged` / `#123 closed` | PR number and state (open PRs have no suffix) |
| `✓` / `✗` / `◌` / `·` | Review: approved / changes requested / review requested, no decision yet / no reviewers requested |
| `●` green / `●` red / `◍` yellow | CI: all checks passed / a check failed / checks still running (omitted when the PR has no checks) |

Merged and closed PRs show only their state, since review and CI no longer apply.

### Linear Tickets

A task can be linked to a Linear ticket; its id (`ENG-123`) shows next to the task name and `l` opens it. Linking is done through the CLI — the task's main session agent links a ticket itself when the task's name, branch or prompt refers to one:

```sh
showrunner task set-linear <project> <task> https://linear.app/acme/issue/ENG-123
showrunner task set-linear <project> <task> ENG-123   # needs linear_workspace
showrunner task create <project> <name> --linear ENG-123
```

```toml
# ~/.showrunner/config.toml — lets bare ids like ENG-123 be linked
linear_workspace = "acme"
```

### Worktrees

Every session gets a git worktree so it works on an isolated copy of the codebase. The task's **main session** checks out the task branch itself; additional sessions created with `n` get their own `<task-branch>-<name>` branch. Use `N` to skip worktree creation and work directly in the project directory.

Because the main session's worktree owns the task branch, `b` (checkout in the project dir) fails while it exists — check out the branch in a worktree instead, or delete the task. **Update branch** (`u`) and session **Merge** (`m`) run inside that worktree rather than checking the branch out in the project dir. Worktrees are removed when their session is deleted, and all of a task's worktrees when the task (`d`) or project is deleted.

The project's `.claude/` directory is always copied into new worktrees, so project-level agent config and skills are available there. You can copy additional file patterns (e.g. `.env` files) by adding `copy_patterns` to your project config. To run commands inside each freshly-created worktree (installing dependencies, configuring git hooks, etc.), add `setup_commands` (a single string or a list):

```toml
[[projects]]
name = "My App"
path = "/path/to/my-app"
copy_patterns = [".env", ".env.local"]
setup_commands = ["npm install", "./scripts/configure-hooks.sh"]
```

### Configuration

The config file at `~/.showrunner/config.toml` is managed automatically through the TUI, but can also be edited manually:

```toml
# Global: agent harness new sessions run by default ("claude", "codex" or "pi");
# override per creation with --agent. Codex sessions launch in yolo mode with
# the work dir pre-trusted, and resume via `codex resume --last`. Pi sessions
# launch with `--approve` (project files pre-trusted) and resume via `pi --continue`.
default_agent = "claude"

# Global: skills/slash-commands run in every new session before the initial
# prompt (a single string or a list). Useful for priming context.
startup_skills = ["/prime"]

# Global: names this machine in Remote Control session names (default: hostname).
machine_name = "work-laptop"

[[projects]]
name = "My App"
path = "/home/user/my-app"
copy_patterns = [".env"]               # files copied into each new worktree
setup_commands = ["npm install"]       # commands run in each new worktree
run_command = "npm run dev"            # command launched by the Run action (x)

[[projects.tasks]]
name = "fix-auth-bug"
branch = "fix/auth-bug"
base_branch = "develop"                # rebase/diff target (defaults to "main")

[[projects.tasks]]
name = "add-dark-mode"
branch = "feature/dark-mode"
group = "ui"                            # optional manual grouping in the task list
```

Most of these fields are set for you through the TUI (`run_command` on first Run, `base_branch` via `B`), so manual editing is rarely necessary. A running TUI picks up external edits on its next idle refresh.

#### Task groups and ordering

Projects and tasks are listed in the order they appear in the config. `K` / `J` move the selected task up / down within its project, or the selected project up / down in the list — local and remote projects alike, so a remote project can sit right under its local counterpart (the change is saved to the config, so the CLI and Herdr see the same order). Members of a [stack](#stacked-prs) move together as one unit.

Tasks can also be grouped by hand: `g` on a task opens a fuzzy picker over the project's existing groups (typing a name that matches none offers to create it; `(no group)` removes the task from its group), and every task in a project sharing that name is listed under a collapsible group header, its members marked with a `┆` rail. A grouped task moves within its group; selecting the header moves the whole group, and its context menu adds a task straight into the group, renames it or dissolves it. The group is stored as `group = "..."` on each `[[projects.tasks]]` entry and shows up as `group=...` in `showrunner list` (a `group` field in `--json`); from the CLI, `task create --group` and `task set-group` set it.

Projects can be grouped the same way in the Herdr sidebar: `g` on a project picks or creates its group, and the group's projects are listed under a collapsible header without being indented (ungrouped projects stay at the top level). Project groups start collapsed every time the sidebar starts. `K` / `J` on a grouped project move it within its group, on the header move the whole group; the header's menu renames or dissolves it. The group is stored as `group = "..."` on the `[[projects]]` entry; from the CLI, `project set-group`, `project rename-group`, `project ungroup` and `project move-group` manage it. The TUI lists projects ungrouped.

#### Stacked PRs

Tasks whose `base_branch` is another task's branch form a stack — the same relationship GitHub's stacked pull requests use (each PR's base is the previous branch in the chain). Showrunner detects these chains automatically and marks each member with its position, `⧉ 2/3`, in the TUI task list and in `showrunner list` (`stack=2/3`, or a `stack` object in `--json`). Stacked tasks are listed consecutively in chain order (root first), regardless of the order they were created in. To stack task B on task A, set B's base branch to A's branch with `B`. Creating a PR from a stacked task targets its base branch, so the PR lands stacked on GitHub.

#### Custom Keybindings

Create `~/.showrunner/keybindings.toml` to override any default keybinding. Only the keys you specify are overridden; everything else keeps its default. Example:

```toml
quit = "Q"
context_menu = "o"

[context_menu_keys]
delete = "x"
```

## Agent harnesses

Sessions can run any of the supported harnesses, chosen per creation (`--agent`, or the `T`/`S` picker keys) with `default_agent` as the fallback.

### <img src="https://github.com/anthropics.png" height="20" alt=""/> Claude Code

The default harness (`claude`).

- Launches with `--dangerously-skip-permissions`; the session briefing is passed via `--append-system-prompt`.
- The showrunner skills are loaded as a Claude Code plugin (`--plugin-dir`), so they're available as `/commit-push-task` and `/manage-sessions` slash commands.
- Claude Code reports its own status to hc (OSC 7501: working, blocked, done), which showrunner uses instead of reading the screen; permission prompts and question dialogs surface as **Needs you**.
- Dead sessions resume their own conversation (`--session-id` at creation, `--resume <id>` after); sessions from before that use `claude --continue`.

#### Claude mod

`claude-mod/` (the prompt band, `/ticket`, `/pr`, conversation sync) still finds its session through tmux, so it does nothing in hc sessions. It is to be replaced by Herdr mods.

### <img src="https://github.com/openai.png" height="20" alt=""/> Codex CLI

`codex` — must be logged in via `codex login`.

- Launches in yolo mode (`--dangerously-bypass-approvals-and-sandbox`). The work dir is pre-trusted via a `[projects]` entry in `~/.codex/config.toml`, since the first-launch trust dialog appears even in yolo mode.
- Codex has no system-prompt flag, so the session briefing is prepended to the first message.
- The showrunner skills are installed as plain SKILL.md folders under `.agents/skills/`.
- Dead sessions resume with `codex resume --last` (scoped to the work dir).

### <img src="https://pi.dev/logo.svg" height="20" alt=""/> Pi

`pi` — needs a provider and default model configured (`/login` inside pi, or `defaultProvider`/`defaultModel` in `~/.pi/agent/settings.json`).

- No per-command approvals by design. Launches with `--approve`, which pre-trusts the project-local files showrunner injects (`.agents/skills/`) so the one-time project-trust dialog never blocks a session; the briefing is passed via `--append-system-prompt`.
- The showrunner skills are installed under `.agents/skills/`, which pi discovers natively.
- Dead sessions resume with `pi --continue` (scoped to the work dir).

### Feature support

All showrunner features work with every harness — what differs is the mechanism:

| | Claude Code | Codex CLI | Pi |
|---|---|---|---|
| Session briefing | `--append-system-prompt` | prepended to first message | `--append-system-prompt` |
| Showrunner skills | plugin (slash commands) | `.agents/skills/` | `.agents/skills/` |
| Auto-approval | `--dangerously-skip-permissions` | yolo flag + pre-trusted work dir | yolo by design, `--approve` for project files |
| Attention dialogs | permission & question prompts | selectors (trust dialog etc.) | trust dialog & modal selectors |
| Resume | `claude --continue` | `codex resume --last` | `pi --continue` |
| Status detection | reported by Claude (OSC 7501) | screen heuristics | screen heuristics |
| Initial prompt, startup skills, `ask`/`send`/`output` | ✓ | ✓ | ✓ |

## In the Herdr app

Setting up a machine for it (and testing changes in a second Herdr): [herdr/README.md](herdr/README.md).

Sessions run in herdr-core terminals labeled for [Herdr](https://herdr.dev): each task is a Herdr space and each session a tab of it, named after them, with Herdr's live agent status, sounds and notifications. Showrunner also brings a Herdr layout that puts its project/task/session list in the sidebar:

```sh
showrunner herdr install        # writes the mods and the layout into ~/.config/herdr-app
```

Then switch layouts with `Cmd-Shift-L` (or from Settings) to **showrunner**. The sidebar lists projects, task groups, tasks and sessions like the TUI, with the same badges (status, ` ! ` needs you, 🔥, stack position, Linear id, PR/CI, diff) and the same keys: `j/k` move, `Enter` shows a session and puts the keyboard in its terminal (on a task: its main session), `Space` folds, `C` folds everything down to the projects, `a` opens the item's menu with the TUI's keys (`n`, `N`, `S`, `r`, `m`, `u`, `x`, `t`, `B`, `P`, `b`, `o`, `g`, `A`, `d`, …), `p` adds a project, `/` filters, `Z` shows archived tasks, `K/J` move items, `t` cycles Herdr's themes. `Ctrl-/` jumps between the list and the terminal, where detaching from the TUI got you back to the list. A click shows a session, a double click opens it, a right click opens its menu. The status bar shows the selection's branch → base, PR, Linear ticket and diff.

What works differently there:

- Forms instead of prompts: a new task asks name, branch, first prompt and agent in one dialog; base branch, group and checkout use fuzzy pickers; adding a project offers the system's folder picker.
- `t` (terminal) opens a shell beside the session in its tab; `x` (run) runs the project's command in a `▶ run` tab of the space; `r` (review) runs the review tool in a pane beside the session and sends the comments to it when it closes.
- A session whose tab was closed stays in the list as *stopped*; `Enter` starts it again, resuming its conversation.
- **Restart** (`s` in a running session's menu, a task's for its main session, the Coordinator's) ends the agent and resumes its conversation in a new terminal: changed agent config (settings, plugins, MCP servers, skills) applies. A working agent asks first.
- A project lists *adhoc* only when it has adhoc sessions; its menu (`a`, then `A`) starts one.
- Creating a task or session shows its tab; the keyboard stays in the list.
- **Other machines**: every machine Herdr reaches (`hc machine add`, or Settings > Machines) that runs showrunner gets a section below this machine's projects, with its own projects, tasks and sessions. They run in that machine's hc and show as its Herdr spaces; the menus, the right panels and `Cmd-K` work on them as here, by running showrunner there. Its saved sessions come back when Herdr first reaches it, and again after it was out of reach (a reboot). Setup: [herdr/README.md](herdr/README.md#another-machine). (The `[remote]` ssh host is the CLI's own way there, for `ec2:`-style refs.)
- The right panel (`Ctrl-'`) shows Files, Changes, the task's ideas, PR and Linear ticket, and **Activity**: what the selected session's Claude is doing, read from its conversation (`showrunner session activity`): its subagents nested under whoever started them, the call under way, task lists, shell commands with their last output lines, the turn's time and context fill.
- Under the tree, **For you** lists what agents of any session need you to do (`showrunner user-todo`, the `user-todos` skill), in order: agent-ranked first, then overdue and due soon, then priority; never before a todo it depends on. Click one for its details, a note, **Done** / **Won't do** (the agent that asked is told, with your note) and **Go to session**. `T` in the tree or the `Ctrl-'` menu hides or shows it.
- `Cmd-J` lists the same todos as `Cmd-K` lists sessions: type `/` to filter, `↑↓`/`j k` to move, `Enter` goes to the session that asked, `d` done, `w` won't do (`D` / `W` ask for a note to send along first, `n` only adds a note), `x` twice deletes (the agent isn't told). Delete is in the sidebar too.
- `Cmd-K` switches sessions: a fuzzy list of the running sessions (`project - task - session`) but the one on screen, those that need you first, then those done since you looked, then the most recently used.
- The **Coordinator** row on top is one Claude session above all projects: it keeps the overview across projects, tasks and sessions, starts and steers work through the `showrunner` CLI, and knows hc and Herdr (their `--skill` manuals are its skills). It runs in `~/.showrunner/coordinator`, starts with Herdr (`showrunner coordinator` starts it by hand) and resumes its conversation; `Ctrl-;` jumps to it from anywhere.
- **Routines**, the row under the Coordinator, run on a schedule: a shell command, or a prompt that each run starts in a new adhoc session of a project (like the Claude desktop app's routines). Its menu (`a`) adds a command or prompt routine (a project's menu, `R`, adds a prompt routine there); a routine's menu runs it now, edits, pauses or deletes it. Each row shows the schedule and the next run (`due` when one was missed). Each routine has its own space: a prompt routine's sessions sit under it (by start time, newest first) instead of under their project's adhoc, and clicking it shows the newest one; clicking a command routine shows what it printed (a run that succeeds without printing stays quiet). The Routines row shows the scheduler's terminal, where every routine reports. See [Routines](#routines).

`showrunner herdr install` adds `Ctrl-/`, `Ctrl-'`, `Ctrl-;`, `Cmd-K` and `Cmd-J` to `keys.json` (skip with `--no-keys`); Herdr stops updating the defaults of a `keys.json` once it's edited. Run it again after updating showrunner.

## CLI

Besides the TUI, the binary exposes the same task/session operations as commands. They act on the shared state in `~/.showrunner/`, so a running TUI picks the changes up on its next refresh. Agents running inside a session use these to manage each other (see [Agent skills](#agent-skills)), and they're handy from any shell.

```sh
showrunner list [--json] [--project <name>] [--stats]   # projects, tasks, live sessions + status (--stats: diffs, branches, PRs)
showrunner task create <project> <name> [--branch <b>] [--base <b>] [--pr <url|number>] [--group <g>] [--prompt <text>] [--agent claude|codex|pi]
showrunner task set-base <project> <task> <branch>   # 'main' resets to the default
showrunner task set-group <project> <task> [<group>] # omit the group to ungroup
showrunner task delete <project> <task> --yes
showrunner session create <project> <task> [--prompt <text>] [--no-worktree] [--agent claude|codex|pi]
showrunner session kill <session> --yes
showrunner session restart <session|coordinator>  # end the agent, resume its conversation in a new terminal (applies config changes)
showrunner ask <session> <question> [--timeout <secs>]
showrunner send <session> <text> [--no-submit]
showrunner output <session> [--lines <n>]
showrunner attach <session>                      # take over its terminal (Ctrl-\ detaches)
showrunner restore                               # recreate saved sessions that are no longer running (after a reboot)
showrunner herdr install                         # the Herdr app's Showrunner layout (see "In the Herdr app")
showrunner migrate                               # move idle sessions from tmux (older versions) into hc
```

### Routines

```sh
showrunner routine add "Slack check" "every 1m" --command ~/bin/slack-check
showrunner routine add "PR sweep" "weekdays 09:00" --project myapp --prompt "Check the open PRs for review comments" [--agent codex]
showrunner routine list [--json]
showrunner routine edit <name> [--name <n>] [--schedule <s>] [--command <cmd> | --project <p> --prompt <text> --agent <id>]
showrunner routine pause|resume|run <name>
showrunner routine output <name>               # a command routine's output, in its own terminal
showrunner routine delete <name> --yes
```

Schedules: `every 5m` (`m`, `h` or `d`), `daily 09:00`, `weekdays 09:00`, `weekends 10:00` or days like `mon,thu 09:00`, in local time. Routines live in `config.toml` (`[[routines]]`). A scheduler runs them from its own hc terminal (the *Routines* space in Herdr), started with the first routine and by `restore`; it restarts itself when the binary is updated. Commands run with `sh` in the home folder; what they print goes to the scheduler's terminal and to the routine's log (`~/.showrunner/routines/logs/`), which `routine output` follows. A prompt routine starts a new adhoc session (`<routine>-<MMDD-HHMM>`) on its prompt each time, shown in the routine's space; its three newest stay, older ones end. Runs missed while the machine slept come due once when it wakes; on macOS, nothing runs during the short dark wakes of a sleeping Mac (Power Nap). A resumed routine counts from when it was resumed.

Everything the TUI's menus do has a command too (`project`, `group`, `task archive|update|push|pr|…`, `session adhoc|merge|update|resume`, `run`, `review`): `showrunner --help` lists them.

Sessions are addressed by the refs `list` prints — `<project>/<task>/<session>` (e.g. `myapp/fix-auth/2`), `<project>/<task>` for that task's main session, or a raw `cm__…` name. `list` marks the session you're calling from as `(this session)`, and reports the same statuses as the TUI (`running`, `waiting_input`, `waiting_permission`, `finished`); for agents that don't report their status it samples each screen twice, so it takes a moment.

`task create` and `session create` mirror the TUI's flows exactly — branch, worktree, setup commands, startup skills and initial prompt included. `--base` sets the task's base branch so it joins a [stack](#stacked-prs); a newly created task branch then starts from that base instead of main. `task set-base` changes it later (the same thing the TUI's set-base-branch key does). `--group` puts the new task into a [task group](#task-groups-and-ordering), and `task set-group` moves an existing task into one (or out of its group, when the name is omitted). `task delete` and `session kill` are destructive (worktrees removed, branches deleted) and require `--yes`; a task's main session can only go away with its task.

**`ask`** sends a question to another session, waits until that agent finishes its turn, and prints its reply on stdout:

```sh
$ showrunner ask myapp/fix-auth/2 "which module owns token refresh?"
⏺ src/auth/refresh.ts — TokenRefresher. It's called from the interceptor in api/client.ts.
```

A busy session queues the question and answers when it gets there, so `ask` blocks for as long as that takes (default timeout 300s). On timeout, or when the target stops on a permission/question dialog, whatever it printed still goes to stdout and the exit status is non-zero. Use `send` to drop a message without waiting for a reply, and `output` to read a session's screen directly.

### Remote host

Showrunner on a second machine (a dev box, an EC2 instance behind a VPN) can be driven from the CLI by adding a `[remote]` block to `~/.showrunner/config.toml`:

```toml
[remote]
name = "ec2"                                  # prefix for its refs: ec2:myapp/fix-auth/2
ssh = "ben@box.internal"                      # any ssh destination or ~/.ssh/config alias
bin = "/home/ben/.cargo/bin/showrunner"       # non-interactive ssh shells rarely have the full PATH
# optional: run here once when the TUI starts, e.g. to start a stopped cloud instance
wake_command = "aws ec2 start-instances --instance-ids i-0123 && aws ec2 wait instance-running --instance-ids i-0123"
```

Any command whose project or session ref carries the `ec2:` prefix runs on that host through its own `showrunner` binary — `showrunner ask ec2:myapp/fix-auth "…"`, `showrunner session create ec2:myapp fix-auth --prompt "…"`, `showrunner session kill ec2:myapp/fix-auth/2 --yes`. `showrunner list` appends the remote's projects and sessions, refs already prefixed, so they can be pasted straight back into a command; `showrunner list ec2:` shows only the remote. The connection is shared (`ControlMaster`), so a polling `ask` costs one ssh handshake, not one per poll. Plain ssh with key auth is all that's needed; when the host is unreachable, `list` says so and other commands fail fast. When a host comes back (a rebooted instance, say), the TUI runs `showrunner restore` there first, so its saved sessions are recreated without anyone opening showrunner on the box.

The other direction needs no inbound route to your machine. While the TUI runs (or `showrunner link`, for a headless setup), it keeps an ssh connection to the remote that reverse-forwards a loopback port there to a loopback listener here, and writes `~/.showrunner/peer.json` on the remote. Sessions on the remote then address this machine as `mac:…` (`local_name`, defaulting to the hostname) with the same commands, and their `list` shows your sessions under `host mac`. The listener only executes `showrunner` subcommands from the CLI set above (`list`, `ask`, `send`, `output`, `task`, `session`). The link reconnects with backoff when the remote drops (VPN down, box asleep); commands addressed to a machine that isn't linked right now fail fast with "not linked".

#### In the TUI

With a `[remote]` configured, `P` opens a picker over the remote's projects; the one you choose joins your list as a remote project — a config entry like any other, just with a host-prefixed path:

```toml
[[projects]]
name = "Showrunner"
path = "ec2:/home/ben/code/showrunner"
```

It shows as `ec2:Showrunner` with the tasks and sessions the remote currently has and their live statuses (polled every few seconds; the header shows `⇅ ec2` in green while the host answers, `⇄` while the reverse link is up, and the project row says `unreachable` when it isn't). Enter on a remote session attaches over ssh. The action menu on remote items offers what the remote's CLI does: add task, new session, open PR, delete, "Move … here", and "Remove from list" on the project (nothing is deleted on the host). Local tasks and sessions gain "Move … to remote". A remote task is created with the same name/branch/prompt flow, from the remote project's own menu.

#### Moving a session between machines

```sh
showrunner session move myapp/fix-auth --to ec2        # laptop → remote
showrunner session move ec2:myapp/fix-auth --to local   # and back
```

`move` asks the session's agent for a handoff note, commits whatever is uncommitted in its worktree, pushes its branch, recreates the session on the destination (registering the task there if needed, checking the pushed branch out in a fresh worktree, and starting the agent with the handoff note as its first prompt), and finally removes the source session and worktree — keeping its branch, so a later move back just fast-forwards it. Origin is the source of truth: the destination refuses if its local copy of the branch has diverged or is checked out elsewhere. The project must be registered under the same name on both machines; ignored files (dependencies, `.env`) are not carried over — that's what `setup_commands` are for. `--no-handoff` skips the note (use it when the agent is stuck), `--note` supplies one instead of asking, and a session whose agent has died can still be moved. An agent can move its own session (`showrunner session move <its ref> --to ec2 --note "…"`): the note comes from the flag, and the session is released last, after the result has been printed, since that ends the process running the command.

## Agent skills

The repo ships two skills (`showrunner-plugin/`) that let an agent running inside a session drive Showrunner without leaving the worktree:

- **`commit-push-task`** — commit changes on the current branch, fast-forward them into the task branch (in whichever worktree has it checked out), and push the task branch. In the main session, where the current branch *is* the task branch, it just commits and pushes.
- **`manage-sessions`** — view, create and manage other tasks and sessions, and ask an agent in another session a question, via the [CLI](#cli) above. Session agents are told about this in their system prompt, so they can fan work out to new sessions or consult a sibling agent that holds context they don't.

They're installed into every session's worktree automatically, in whatever form the agent discovers: a Claude Code plugin for Claude sessions (`/commit-push-task`, `/manage-sessions`), plain SKILL.md folders under `.agents/skills/` — the cross-agent skills location — for everyone else.

## Development

### Git hooks

The repo ships a pre-commit hook (`.githooks/pre-commit`) that runs `rustfmt`
on staged Rust files and re-stages them, so commits always match the
`cargo fmt --check` step in CI. Enable it once after cloning:

```sh
git config core.hooksPath .githooks
```
