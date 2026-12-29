<div align="center">

<img src="assets/icons/orbit.svg" width="112" alt="Orbit logo">

# Orbit

**The native terminal for working with AI agents.**

Command blocks, splits, an editor, Git, and a live view of what your agents are doing, all in one fast Rust app.<br>
No Electron, no telemetry.

[![CI](https://github.com/cpracideli/orbit/actions/workflows/ci.yml/badge.svg)](https://github.com/cpracideli/orbit/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/cpracideli/orbit?label=release&color=5b8def)](https://github.com/cpracideli/orbit/releases/latest)
![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20Linux%20%7C%20macOS-8b7cf6)
![License](https://img.shields.io/badge/license-MIT-34d399)
![Stack](https://img.shields.io/badge/Rust-Iced%200.13-orange)
[![Sponsor](https://img.shields.io/badge/sponsor-%E2%99%A5-db61a2)](https://github.com/sponsors/cpracideli)

[**Website**](https://cpracideli.github.io/orbit/) · [**Download**](#download) · [Features](#features) · [Shortcuts](#keyboard-shortcuts) · [Build from source](#building-and-running) · [Docs](#documentation-and-releases)

<br>

<img src="docs/images/readme/workspace.png" alt="Orbit with a file explorer, a Claude Code agent and a shell split side by side, each command shown as a block with its duration and exit code" width="100%">

</div>

<br>

## Why Orbit

<table>
<tr>
<td width="33%" valign="top">

### Native and fast
100% Rust on **Iced 0.13**, **`alacritty_terminal`** and **`portable-pty`**. No Electron, no Tauri.

</td>
<td width="33%" valign="top">

### Made for agents
Launch Claude Code, Codex, Antigravity, GitHub Copilot, OpenCode or Qwen Code in a tab, see which one is waiting for you, and watch each step of a Claude run as a live graph.

</td>
<td width="33%" valign="top">

### Blocks, not a wall of text
Every command becomes a block with its folder, duration and exit code. Copy, rerun, filter or bookmark it, or hand a failed one to an agent.

</td>
</tr>
<tr>
<td width="33%" valign="top">

### One window for the whole project
File explorer, editor with previews and LSP, a full Git client, Obsidian notes, global search and a browser sit next to your terminals.

</td>
<td width="33%" valign="top">

### Your phone as a remote
Orbit Remote lets you follow sessions, answer agents and approve steps from your phone, end-to-end encrypted.

</td>
<td width="33%" valign="top">

### Private by default
Everything runs on your machine. No telemetry, no analytics, no crash reports. The optional relay never sees plaintext.

</td>
</tr>
</table>

## Download

| Platform | Get it | Notes |
| --- | --- | --- |
| **Windows** (x64) | [**Installer**](https://github.com/cpracideli/orbit/releases/latest/download/orbit-windows-x86_64-setup.exe) · [portable `.exe`](https://github.com/cpracideli/orbit/releases/latest/download/orbit-windows-x86_64.exe) | The installer needs no administrator rights and adds Orbit to the Start menu; the portable version is a single file. Both update themselves from inside the app and share the same settings |
| **Linux** (x86_64) | [`.AppImage`](https://github.com/cpracideli/orbit/releases/latest/download/orbit-linux-x86_64.AppImage) · [`.deb`](https://github.com/cpracideli/orbit/releases/latest/download/orbit-linux-x86_64.deb) · [`.rpm`](https://github.com/cpracideli/orbit/releases/latest/download/orbit-linux-x86_64.rpm) · [binary](https://github.com/cpracideli/orbit/releases/latest/download/orbit-linux-x86_64) | Pick the format your distribution uses; the AppImage and binary update themselves from inside the app |
| **macOS** (Apple Silicon) | [`.tar.gz`](https://github.com/cpracideli/orbit/releases/latest/download/orbit-macos-arm64.tar.gz) | Prebuilt `arm64` binary without the embedded browser (opens links in your system browser); unsigned, so remove quarantine on first run if Gatekeeper prompts |

```bash
# Debian / Ubuntu
sudo apt install ./orbit-linux-x86_64.deb

# Fedora
sudo dnf install ./orbit-linux-x86_64.rpm

# Any distribution
chmod +x orbit-linux-x86_64.AppImage && ./orbit-linux-x86_64.AppImage
```

All builds are on the [Releases](https://github.com/cpracideli/orbit/releases) page, together with the `orbit-relay` server and the headless 24/7 `orbit-server` daemon (`x86_64` and `arm64`) for Orbit Remote.

The Windows builds are not code signed yet, so SmartScreen may show "Windows protected your PC" the first time: choose **More info > Run anyway**. Uninstalling keeps your settings in `%APPDATA%\Orbit`; see [packaging/windows](packaging/windows/README.md).

On Windows, Orbit is also packaged for winget as `cpracideli.Orbit` (`winget install --id cpracideli.Orbit --exact`) once the package is accepted in winget-pkgs; see [packaging/winget](packaging/winget/README.md). On Fedora, an optional signed `dnf` repository configuration is in [packaging/orbit.repo](packaging/orbit.repo). Every release publishes `SHA256SUMS` and a detached GPG signature `SHA256SUMS.asc` verifiable with the public key in [docs/release-key.asc](docs/release-key.asc) (fingerprint `ABAF6722 3F22E2EA F7543702 F2D581D8 563F8510`).

### First steps

1. Open a project folder from the welcome screen, or start straight in a terminal with `Ctrl+T`.
2. Press `Ctrl+Shift+A` to start an agent. Orbit finds `claude`, `codex`, `agy`, `copilot`, `opencode` and `qwen` on your machine.
3. Press `Ctrl+K` for everything else: commands, files, themes, agents and project tasks.

## Features

### AI agents, in plain view

<img src="docs/images/readme/agent-flow.png" alt="Run flow of a Claude Code request: the request, a group of nine tools, a subagent with its own steps and the reply, laid out left to right" width="100%">

- **Claude can drive Orbit**: turn on the local API and MCP server, off by default, and Claude Code, Claude Desktop or your own scripts open terminals, run commands, read the output and use Git, notes, the request queue, worktrees and the rest of the app. See [docs/API.md](docs/API.md).
- **Agent launcher** (`Ctrl+Shift+A`) for Claude Code, Codex, Antigravity, GitHub Copilot CLI, OpenCode and Qwen Code, with an optional git worktree per agent.
- **Answer your agents from anywhere**: when Claude Code asks for permission, asks a question or wants a plan approved, the whole request shows up on a card, in the agent list and on your paired phones. The first answer wins. Other agents get a card that says they are waiting; GitHub Copilot and OpenCode also tell Orbit why, and you answer them in the tab.
- **Request queue**: write what comes next and each free agent takes the next request. It waits for open questions and for the Claude Code usage limit to reset. See [docs/QUEUE.md](docs/QUEUE.md).
- **Undo a request**: take the files back to how they were before one request to an agent, including changes made by commands. Later edits stay, and Git history is not touched. See [docs/UNDO.md](docs/UNDO.md).
- **Know who needs you**: agent tabs are named after the conversation, finished agents are listed apart from the ones waiting for you, and `Ctrl+Shift+J` jumps to the next one waiting. The sidebar counts the agents of each project.
- **The same task in several agents**: send one task to 2 to 5 agents, each in its own worktree, compare the results and bring one into your project. See [docs/SAME-TASK.md](docs/SAME-TASK.md).
- **Orbit map** (`Ctrl+Shift+Y`): the agents of every open project in one tab, as a map and as cards to answer requests, follow each one and send a new request. See [docs/AGENT-MAP.md](docs/AGENT-MAP.md).
- **Past conversations**: search the Claude Code, Codex, Antigravity, GitHub Copilot and Qwen Code conversations on this computer and resume one in a tab, also from your phone. See [docs/CONVERSATIONS.md](docs/CONVERSATIONS.md).
- **Skills and agents**: one screen with the skills, subagents, commands and instructions that Claude Code, Codex and Antigravity read from your project and home folder, to create, edit and trash them, also from your phone. MCP servers and hooks are view only. See [docs/LIBRARY.md](docs/LIBRARY.md).
- **Ready-to-run worktrees**: a new worktree gets your local files (`.env` and friends) and runs the setup command you choose for the project. One screen shows the pull request and checks of each worktree and cleans it up, and Orbit tells you when the checks finish. See [docs/WORKTREES.md](docs/WORKTREES.md).
- **Spend warning**: set an amount in dollars and Orbit warns before an agent tab goes over it. See [docs/COSTS.md](docs/COSTS.md).
- **Token economy and Continue clean**: Claude tabs show how long the prompt cache still lasts (`cache 42m`) in the status bar, a context card appears at 60% (or 250k tokens) and 80%, and **Continue clean** (`Ctrl+K` or from the card) opens a fresh tab of the same agent with a structured handover built locally from the transcript and Git while keeping the previous tab open. Compact only runs while the agent is idle. See [docs/COSTS.md](docs/COSTS.md).
- **While you were away**: coming back after a while, one screen shows the agents waiting for you, what finished and what it cost. See [docs/AWAY-SUMMARY.md](docs/AWAY-SUMMARY.md).
- **Live run flow** (`Ctrl+Shift+L`) for Claude tabs: the request, its tools, subagents and reply as a tree you can zoom, filter and open step by step, read live from the local transcript.
- **Timeline view** of the same run, so the slow step stands out.
- **Flow (model orchestrator)**: one screen for tasks, the step graph with its timeline, open agents, recent runs and a side inspector with attention items, prompt cache countdown, context health (**Compact** and **Continue clean**) and spend; opens by default on new installs and is one click away elsewhere (`Open Flow` in `Ctrl+K`, with an activity rail badge). AUTO mode splits a task into subtasks that run up to three at a time in isolated worktrees, with an optional advisor; Squad mode (`orchestrator_mode = "squad"`) spreads roles across installed agent CLIs with cross-CLI review, Flow budgets and a repository codebase map.
- **Autonomy levels**: choose what agents may do without asking: ask for everything (default), safe read-only, your own rules or full auto. Questions, plan approvals and leaving the sandbox always need you.
- **Fix, review and test with an agent**: send editor diagnostics to an agent, or ask for a review or tests from the editor, explorer and Git views.
- **Voice** (`Ctrl+Shift+M`): each agent's own voice mode where it has one, and dictation in any terminal and in the composer; named environment profiles, and Claude defaults for model, advisor and permissions.
- **Claude and Antigravity costs and usage**: on a subscription, the share used of the 5-hour and weekly windows and when each resets (for Claude and per model group in Antigravity `agy`); on the API (Anthropic, Microsoft Foundry, Bedrock, Vertex, or Antigravity with an API key), the cost per tab, day, 7 and 30 days, plus tokens and context usage. Shown in the tab status bar and in a "Costs and usage" screen with session history and CSV export.

<img src="docs/images/readme/agent-timeline.png" alt="Timeline of the same run, with one bar per tool and the subagent's steps nested under it" width="100%">

<details>
<summary><b>AI agents and orchestrator: every detail</b></summary>

- Local agent launcher (`Ctrl+Shift+A`) detects `claude`, `codex`, `agy`, `copilot`, `opencode`, and `qwen` on `PATH` and in the usual install folders (`~/.local/bin`, `~/.claude/local`, npm global prefix, nvm, Bun, Volta, `~/.opencode/bin`, `%APPDATA%\npm`), so agents are found even when Orbit is opened from the desktop menu, tracks `Running`, `WaitingInput`, `Idle`, and `Exited`, and surfaces waiting-for-input cards in the corner with an "Open" button.
- Model orchestrator (Flow screen, `Open Flow` in `Ctrl+K`, default tab on new installs and one click away on existing ones, with a side inspector that collapses behind **Details** on narrow panes): pick a provider, let AUTO mode plan a task into dependent subtasks with Light/Standard/Heavy tiers, assign tiers manually, or enable Squad mode (`orchestrator_mode = "squad"`) to assign step roles across installed agent CLIs, review code with another CLI (reopening steps and rerunning stale dependents on requested changes, up to two rounds by default), enforce step/token/cost Flow budgets before each step, and feed the planner a bounded structural codebase map cached by `HEAD`. Subtasks run headless, up to three in parallel, in isolated git worktrees when they change code (if a worktree cannot be created, the step fails instead of running in the project folder). Orbit commits each code step on its own branch—keeping local files such as `.env` out and blocking credentials or detected secrets—and hands a structured outcome (summary, verdict, changed files, tests, commit) to dependent steps, which start from the merged dependency commits; read-only steps (planning, advice, reviews) run with explicit read-only flags, and reviews run in a detached worktree at the reviewed commit. Follow-up messages sent while a run is active join a visible queue and execute automatically once the current run finishes.
- Advisor mode: a cheap executor plans and runs subtasks while an advisor reviews the plan, guides failing subtasks, and writes the final result, within a call limit; the graph and run history show advisor calls and per-role tokens and cost.
- Navigable execution graph (zoom, pan, node inspector), waterfall timeline, and a persisted, reopenable run history.
- Claude tab execution graph: click the token counter in the status bar (or `Ctrl+K` > "Show agent execution graph") to see the conversation as a live graph read from the local Claude Code transcript: request, parallel tool batches, subagents, and reply, with state colors, durations, timeline, and step input/output. Selecting a subagent opens its own inner steps (Claude Code 2.x per-subagent transcripts).
- Natural language at the prompt (Settings > Terminal > AI in the prompt, off by default): type `# what you want` at a shell prompt and press Enter; the line is cleared, the local agent CLI writes the command, and it goes back to the prompt for you to check and run. Type `#? <command>` (or `Ctrl+K` > "Explain command with AI") to explain what a command and its flags do, plus any risks, without running it.
- Environment profiles in Settings > Agents > Environment variables: named profiles (including a Microsoft Foundry template for Claude Code) applied to every terminal, agent tab, orchestrator run, and Block AI opened afterwards; switch with `Ctrl+K` > "Environment: ...". Secret values stay out of `config.toml` (Credential Manager, secret-tool, or a 0600 file) and are shown masked.
- Agent voice: a microphone in the status bar (`Ctrl+Shift+M`) holds to dictate in Claude Code, toggles `/voice` in Codex, and uses F6/F5 in Antigravity. GitHub Copilot, OpenCode and Qwen Code use the unified dictation command configured in Settings > Terminal (or Windows Voice Typing fallback).
- Claude and Antigravity costs and usage: read through the Claude Code and Antigravity (`agy --settings`) status lines (your own status line keeps showing); without it, cost is estimated from tokens with the price table (pricing 5-minute cache writes at 1.25x and 1-hour cache writes at 2x input), and Codex/Antigravity context bars use the window size reported by each CLI. Claude tabs also show remaining prompt cache lifetime (`cache 42m`) in the status bar, warn via a tab card at 60% (configurable in Settings > Agents > Costs and usage, or 250k tokens) and 80%, run Compact only while idle, and offer **Continue clean** with a local secret-masked handover into a fresh tab. Settings > Agents > "Costs and usage" picks Automatic, Subscription or API, or turns reading off. Open the screen from `Ctrl+K` or by clicking the status bar.
- Live flow panel beside Claude tabs (`Ctrl+Shift+L`): a left-to-right tree of each request, its tools, subagents, and answer in typed cards, plus the same tree as a timeline, with step details, Live/Errors filters, tool grouping, zoom, fit to screen, and full screen, read live from the local transcript.
- Claude defaults in Settings > Agents (`[claude_defaults]` in `config.toml`): skip permissions, default model, and `--advisor` model for new and restored Claude tabs; the per-tab model choice wins.

</details>

### A terminal that understands commands

- Full VT/ANSI emulation, truecolor, Kitty keyboard protocol and interactive TUIs such as `vim`, `htop` and agent CLIs.
- Shell integration for **Bash, Zsh, fish and PowerShell** turns each command into a block with folder, duration and exit code.
- **Output cards**: test runs (`cargo test`, pytest, Jest, Vitest) and JSON answers show up as a card below the command. Open the failing line, run only what failed or send the failures to the agent named on the button. See [docs/OUTPUT-CARDS.md](docs/OUTPUT-CARDS.md).
- Block actions: copy command or output, rerun, filter the output live, bookmark, analyze the output with AI, and "fix with agent" on failures.
- **Pipe to AI (`orbit ask`)**: pipe any command's output into `orbit ask [--format text|markdown|json] "<question>"` to mask secrets and ask your local agent CLI without opening a window.
- Quick Select (`Ctrl+Shift+Space`) to copy hashes, paths, URLs and IDs from the screen with two keystrokes.
- Safety guards: paste confirmation, close confirmation for running commands, and secrets hidden on screen and in copies.
- Optional prompt helpers: gray suggestions from your history, proactive typo corrections (`gti status` becomes `git status`) before and after Enter, `# describe it` to have an agent write the command, `#? <command>` to explain it without running it, and a Vim mode in the prompt composer.

<details>
<summary><b>Terminal and command blocks: every detail</b></summary>

- Full VT/ANSI emulation through `alacritty_terminal`: 16/256/truecolor, scrollback, selection, bracketed paste, Kitty keyboard protocol (`CSI u`, configurable in Settings > Terminal > Keyboard), explicit OSC 8 hyperlinks (hover destination tooltip, `Ctrl+click` open, `Shift+click` Peek, misleading-text/suspicious-link guard, workspace-scoped `file://`), dynamic PTY resizing, and interactive TUIs (`vim`, `htop`, `less`, agent CLIs; the mouse wheel is forwarded to TUIs that request mouse reporting).
- Shell integration for Bash, Zsh, fish, and PowerShell (OSC 133 / 633 / 7) turns each command into a borderless block with working directory, duration, and exit code. fish is loaded after `config.fish`, so prompts such as starship or tide keep working. On Windows, PowerShell 7 is discovered automatically across `PATH`, Microsoft Store/MSIX (`WindowsApps` and `Microsoft.PowerShell*` packages), `Program Files`, and `App Paths`, preferring PowerShell 7 over Windows PowerShell 5.1. A floating action bar offers Copy command, Copy output, and Rerun; failed blocks offer Fix with agent, Explain error, and Rerun, and running blocks offer Stop and Copy output. Its `…` menu holds the other block actions and opens the command palette for the block. Scrolling a long block keeps a sticky command header pinned at the top (click to jump back to the block start; configurable in Settings > Terminal > Scroll), and clicking inside an active prompt repositions the shell cursor.
- Drag and drop files from the OS or from Orbit's file explorer onto any terminal pane (including detached windows and floating panes) to insert shell-quoted paths at the prompt without executing them, with per-shell escaping (PowerShell, cmd, POSIX/ANSI-C, and automatic `/mnt/<drive>` / `\\wsl$` path conversion for WSL).
- Safety guards for everyday terminal work: multiline/escape paste confirmation (with single-line paste option and control-sequence sanitization) and close confirmation before closing a tab, pane, or window with a running command or live agent, both configurable in Settings > Terminal.
- Filter a block's output lines: **Filter output** in the `…` menu of the block action bar (or `Ctrl+K` > "Filter block output") opens the output with a live filter (case-insensitive text by default, with Regex, case-sensitive, and Invert toggles) and line numbers; `Enter` copies the matching lines and "Open in editor" puts them in an unsaved editor buffer.
- Blocks and raw mode toggle per session (`Ctrl+Shift+B`); pagers and other alt-screen programs take over the terminal automatically.
- Copy a block as Markdown with secrets masked (Azure DevOps PATs, `ghp_`/`sk-`/`AIza` tokens, `Bearer`, `password=`, URL credentials), ready to paste into Azure DevOps or Teams.
- Keyboard Quick Select (`Ctrl+Shift+Space`): overlays short 1-2 letter labels over visible git hashes, `path:line` references, URLs, IPs, GUIDs, and work items; typing a label copies the match, `Shift+label` pastes it directly into the prompt, and `Esc` cancels.
- Progress reported through OSC 9;4 is drawn as a thin line under the tab and block.
- Multiline prompt composer (`Ctrl+Shift+I`) with `@` file autocomplete, image paste, per-session drafts, and local `!cmd` execution inside agent sessions (runs in the workspace shell without calling the model, displays output in a card, and attaches it as context to the next message; `\!` sends a literal `!`). Optional Vim mode (Settings > Terminal, off by default): Esc switches to normal mode with `h j k l`, `w b e`, `0 ^ $`, `gg G`, `x X`, `dd dw db d$ d0`, `cw cc c$ C D`, `i a I A o O`, and `p` (pastes from the clipboard); undo (`u`) and yank (`y`) are not supported.
- Open terminal output or a selection in the editor, or save the scrollback to a file, from the palette.
- Process panel (`Ctrl+Shift+P`) with PID, CPU, memory, and safe terminate/kill.
- Hide secrets on screen (Settings > Terminal > Secrets, or **Hide or show secrets on screen** in the palette; off by default): the same token, password and URL-credential patterns show as dots in the terminal; copying a selection still copies the real value. A secret wrapped across two lines is not detected.
- Prompt suggestions (Settings > Terminal, off by default): gray text after the cursor completes the latest command from the workspace history that starts with what you typed, or, on an empty prompt, offers the command that usually follows the last one; the right arrow accepts it. Under fish, only the empty-prompt suggestion is shown, since fish completes as you type.
- Prompt context chips (Settings > Terminal > Prompt context, off by default): the shell folder and Git branch show at the right of the prompt line and hide when the typed command gets close.
- Bookmarked blocks: **Bookmark block** in the `…` menu of the block action bar (or the palette command "Bookmark or unbookmark the selected block") marks a block with a star; "Next bookmarked block" and "Previous bookmarked block" in the palette jump between them. Bookmarks are saved with the block history.
- Blocks in shells Orbit did not start (SSH sessions, `docker exec`, `kubectl exec`, a `bash` inside another shell): `Ctrl+K` > "Turn on blocks in this shell" types one line that installs the OSC 133 markers in the running bash or zsh, without writing any file on the other side.
- Command corrections (Settings > Terminal > Command not found, off by default): proactively suggests high-confidence typo fixes against `PATH` before Enter (accepted with the right arrow) and, after "command not found" (exit 127), writes the closest program name from `PATH` and your successful commands at the next prompt (`gti status` becomes `git status`) without running it; Enter runs it, `Ctrl+U` clears it. Agent tabs are left out.
- Block AI actions & `orbit ask` pipe CLI: explain any command and its flags before running it (`#? <command>` or `Ctrl+K` > "Explain command with AI"), analyze/summarize the output of any block (exit 0 or error) with `Ctrl+K` > "Analyze block output with AI" and optionally continue in an agent tab, or pipe output directly into `orbit ask [--format text|markdown|json] [--provider ...] [--no-stdin] "<question>"` (masks secrets before truncating, runs the local CLI read-only with no tools, and exits without opening a window).

</details>

<details>
<summary><b>Tabs, splits, and workspaces: every detail</b></summary>

- Native tabs and resizable splits (`Ctrl+Shift+Arrows` in 5% steps, `Home`/`End` for min/max, persisted); new tabs and splits inherit the current directory.
- MRU tab switcher with `Ctrl+Tab` (quick tap toggles the previous tab; holding opens a recent-tab list with agent status) and inline tab rename with `F2` (persisted in `state.json`).
- Workspaces, tabs, splits, open files, and block history persist across restarts with progressive startup: the window opens immediately while terminals restore one by one starting with the active tab, and agent detection, Git, notes, Orchestrator history, icons, and snippets load in the background (`ORBIT_STARTUP_TRACE=1` prints phase timings). The Welcome screen lists recent workspaces.
- Frameless window with a custom title bar and integrated tabs; each tab shows a kind icon and the folder, with the shell dimmed beside it (bash prompt titles such as `user@host:~/dir` become the folder); the focused split pane gets an accent ring; optional vertical tab bar (Settings > Appearance).
- Resizable side panels: drag the border of the left sidebar, the Context panel, the live agent flow or the Flow inspector; double-click it to restore the default width. Widths are kept in `state.json`.
- Floating panel: the palette command makes the active terminal tab float over the layout.
- Reopen a closed tab or pane with `Ctrl+Shift+T` (or the palette, "Reopen closed tab"): up to 20 per workspace; shells come back in the same folder with the previous screen and blocks, agent tabs resume the same conversation, panes return as a split of their tab.
- Close terminals and agents from the Sessions sidebar: hover shows a close button, middle-click closes, right-click opens a menu; running commands or agents ask for confirmation first.
- First-run guide: on a fresh install (no `config.toml` and no `state.json`) a welcome card shows the detected shell and agents, language, theme, and Claude defaults; reopen it from the palette ("First run: setup guide").
- Calm desktop chrome: the primary rail has Flow, Terminal, Files, Git and Activity, with Settings at the bottom. Notes, the browser and Remote access open from the command palette, show in the rail while active and can be pinned with a right-click. The status strip has four pills (Project, Agents, AI, System) with popovers that close on `Esc` or an outside click.
- Essential mode: fresh installs start with Notes, Docker, and Azure DevOps hidden from the activity bar and palette; turn each on in Settings > Appearance > Panels (`[panels]` in `config.toml`). Older configs without `[panels]` keep every panel visible.

</details>

### Everything you need beside the terminal

<img src="docs/images/readme/git-area.png" alt="Git area with branches in folders, remotes, tags and stashes on the left, a colored branch graph with branch and tag labels, and the selected commit's details below" width="100%">

- **Git area** (Git item in the side rail, or `Ctrl+K` > "Git area"): a full-screen Git view in its own tab with a colored branch graph, branches in folders, remotes, tags and stashes, commit details with the diff of every file and a browsable file tree at that commit, unified or side-by-side diffs, staging by file, hunk or single lines, fetch, pull (merge or rebase), push (force only with lease), stash, cherry-pick, revert, reset, interactive rebase (keep, reword, squash, fixup, drop and reorder commits by dragging, without an editor), drag a branch onto another to merge or rebase, file history and blame, favorite branches and a graph filtered to one branch or the favorites, submodules, worktrees and the repository's open GitHub pull requests in the sidebar, and conflict handling with Continue and Abort plus a three-column merge editor (mine, result, theirs) where the result can also be typed by hand. The commit button says what is missing while it is off, and the summary has a character counter. Anything that discards work asks first.
- **Git panel** (`Ctrl+Shift+G`): status, staging, commits, branches, worktrees, diffs against any branch, review of agent changes and a guard that warns before you commit a secret.
- **Diff comments**: click a line number in any diff, write what should change, and send every comment to an agent in a single message. See [docs/REVIEW.md](docs/REVIEW.md).
- **Editor** with syntax highlighting (Dark+ / Light+ style colors that follow the Orbit theme, also used in Git diffs, blame and conflicts), find and replace, protection against overwriting changes made outside Orbit (an agent, Git or another editor), Git Blame, LSP diagnostics (the language server only starts in a folder you trust, since it runs the project's own code) and previews for Markdown, JSON, CSV, SVG, images and PDF. It can also hand the file to VS Code or Cursor.
- **Notes** from your Obsidian vault, with wikilinks, backlinks and shell blocks you can run from the note.
- **Global search** (`Ctrl+Shift+F`) across files, notes and past command blocks.
- **Integrated browser** (`Ctrl+Shift+O`), an Azure DevOps sprint panel and smart links for work items, issues and PRs.

<details>
<summary><b>Editor and explorer: every detail</b></summary>

- Lazy-loaded file explorer (`Ctrl+B`) with CRUD, OS trash, per-file Git status, and inline create/rename.
- Explorer context menu: new file or folder, open in your external editor or file manager, mention in the agent prompt, and move to the OS trash.
- Files changed on disk: if you have unsaved edits, Orbit warns you and lets you view the disk version, keep either one or merge both.
- Integrated Git panel (`Ctrl+Shift+G`) with status, path filter, collapsible test and generated files (`*_test.*`, `*.test.*`, `*.spec.*`, `tests/`, lockfiles, `*.snap`, persisted via `git_collapse_generated`), diff scope selector (Changes, Staged, Uncommitted, and Against `<branch>` with automatic base branch resolution), staging, commits, branches, worktrees, agent diff review, and a pre-commit secret guard that scans staged added lines for PATs, tokens, passwords, and URL credentials with inline masked warnings ("Review" / "Commit anyway").
- Native editor in the same tab bar: syntax highlighting, line numbers, dirty state, find and replace (`Ctrl+F`, with a collapsible replace row, case sensitivity, Replace / Replace all with match count, and single-step `Ctrl+Z` undo), smart Markdown link paste (`Ctrl+V` with a URL over a single-line selection in `.md`/`.markdown` files creates `[text](url)` with one-step `Ctrl+Z` undo; `Ctrl+Shift+V` pastes plain text), on-demand Git Blame (`Ctrl+K` > "Toggle Git Blame", off by default; displays cursor-line author, relative age, short hash, and commit summary in the editor header with click-to-copy full hash), fuzzy open (`Ctrl+P`), file picker (`Ctrl+O`), Markdown/JSON/CSV previews, vector SVG preview (live buffer, zoom controls, light/dark backdrop), image viewer, read-only PDF preview with on-demand page rendering and zoom, and LSP diagnostics (`rust-analyzer`, `typescript-language-server`, `pyright`/`pylsp`, `gopls`) when the server is installed; the first time in a folder Orbit asks before starting it (Trust / Not now, saved in `lsp_trusted_folders` and valid for subfolders). Typing and find stay responsive in large files.
- Open in VS Code or Cursor: the palette has "Open folder in VS Code" / "Open folder in Cursor" for the current folder, the file submenu (`Tab` on a file in `Ctrl+K`) opens the file at its line, and the Files panel footer opens the selected item in the first one installed. Orbit uses the editor's `code` / `cursor` command when it finds it, and the `vscode://` / `cursor://` address otherwise.
- `Ctrl+click` on `path:line[:col]` in terminal output opens the file at that line.
- SSH connections (Settings > Terminal) connect in one click, never store passwords and can turn on command blocks on the remote shell, per host or for all of them.

</details>

<details>
<summary><b>Notes, links, and browser: every detail</b></summary>

- Obsidian vault panel (`Ctrl+Shift+N`): expandable folder tree, multiple vaults with quick switching in the sidebar, notes edited already formatted (the Markdown marks show only where the cursor is) and saved as you write, `Ctrl+V` of a URL over a selection to make a link, `[[wikilinks]]`, backlinks, quick note creation with a configurable default note template (`{{date}}`, `{{time}}`, `{{title}}`), vault-wide tag rename (frontmatter and inline `#tag`/`#tag/subtag` hierarchy, skipping code blocks), an "Obsidian" button in the note header that opens the note in Obsidian (`obsidian://open`), and optional per-workspace vault mapping for the Orchestrator, CLI agents, and Block AI.
- **Committable project config** ([`.orbit/project.toml`](docs/PROJECT-CONFIG.md)): a repository can share project links, `[azure_devops]` settings, link rules and proposed vault links. Links to an Obsidian vault, folder or single note are approved on each computer and exposed read-only to AI tools; `orbit-server` needs `trust_repo_vault_links = true` for repository links.
- **Local activity record**: the desktop app keeps commits, agent turns, lines changed and daily agent tokens in a local `activity.json` (nothing is sent anywhere; turn it off with `[activity] enabled = false`), which the desktop app and the web app show as Activity Insights. The Activity tab can export it as CSV or JSON, and **Clear activity** erases it.
- **Activity Insights on the desktop** (`Ctrl+K` > "Show activity"): the Usage & Activity overlay has **Activity** and **Costs** tabs with summary cards, a 52-week contribution heatmap, daily (14 or 30 days) and 12-month bar charts, and metric and workspace filters.
- Runnable notes: in a vault note, fenced shell blocks (`bash`, `sh`, `zsh`, `fish`, `console`, `powershell`, `cmd`, ...) have **Run** and **Insert at prompt** buttons; `{{variables}}` open the same form as snippets, and `console` blocks keep only the `$ `/`> ` lines.
- Smart links for URLs, explicit OSC 8 terminal hyperlinks, Azure DevOps work items (`AB#1234`), GitHub issues and PRs, file paths, and custom regex rules in `links.toml`, plus a per-workspace project links list.
- Azure DevOps sprint panel (`Ctrl+K` > "Azure DevOps: sprint items"): lists current iteration work items grouped by state with filtering and browser open; PAT is stored in Windows Credential Manager (or read from `AZURE_DEVOPS_EXT_PAT` on other platforms).
- Integrated browser (`Ctrl+Shift+O`), on by default: WebView2 on Windows and WebKitGTK on Linux, with sign-in pop-ups (for example Microsoft work accounts) kept in the same session and single sign-on with the primary Windows account; macOS uses the system browser.

</details>

### One palette for everything

<img src="docs/images/readme/command-palette.png" alt="Command palette grouped by section, with icons and keyboard shortcuts for each command" width="100%">

`Ctrl+K` lists every command by section with its shortcut, finds files with `@`, runs project tasks from `package.json`, `Cargo.toml`, `Makefile` and `justfile`, reopens named layouts and fills in snippets.

<details>
<summary><b>Command palette and search: every detail</b></summary>

- Command palette (`Ctrl+K`): opened empty, it lists every command by section (Agents first, System last) with per-command icons and key caps for shortcuts; actions (searchable in both English and Portuguese when using English UI), fuzzy workspace files (`@` filters files only; `Tab` opens a filterable file-actions submenu to open, copy relative/absolute path, reveal in explorer, insert `@path` into the agent composer, or open the diff in the Git panel), themes, agents, project links, and project tasks discovered from `package.json`, `Cargo.toml`, `Makefile`, and `justfile`.
- Scrollback search (`Ctrl+F` in the terminal) with highlighted matches, counter, and navigation across collapsed blocks.
- Global search (`Ctrl+Shift+F`): files (name and content, respecting `.gitignore`), vault notes, and command blocks of the workspace, grouped; Enter opens the file at the line, the note, or jumps to the block.
- Searchable command history (`Ctrl+R`).
- Named layouts (launch configurations) in `layouts.toml`: **Save tabs as layout** in the palette stores the workspace tabs with their split panes and folders; `Layout: <name>` reopens them, running each pane's `commands` or opening an `agent` (`claude`, `codex`, `agy`, `copilot`, `opencode`, `qwen`) in it.
- Snippets with `{{name}}` / `{{name:default}}` variables from `snippets.toml`, run from the palette with a preview form.
- Visual shortcut editor in Settings > Shortcuts, with conflict warnings.

</details>

### Make it yours

<table>
<tr>
<td width="50%"><img src="docs/images/readme/theme-preview.png" alt="Hovering a theme in the palette previews it on the whole window" width="100%"></td>
<td width="50%"><img src="docs/images/readme/settings.png" alt="Settings with cards for theme, accent color and fonts" width="100%"></td>
</tr>
<tr>
<td valign="top">Hover a theme to preview it on the whole window, or build one from any image.</td>
<td valign="top">Settings apply live and are saved to a plain <code>config.toml</code>.</td>
</tr>
</table>

- Seven built-in themes with WCAG AA text contrast, a theme editor, TOML themes with hot reload, and a System mode that follows your OS.
- Accent colors, comfortable or compact density, font ligatures, window opacity and a background image.
- Interface in **English** or **Portuguese**, switched live.

<details>
<summary><b>Themes and appearance: every detail</b></summary>

- Built-in themes include Orbit Obsidian, Orbit Paper and Orbit Aurora; the workspace sits on a floating canvas with borderless pill tabs.
- TOML themes with live hover preview, temporary comparison by holding `Alt` or the Compare button, hot reload, WCAG AA (>= 4.5:1) text contrast across built-in themes, a theme editor, import, and a "System" mode that follows the OS light/dark setting. See [docs/THEMES.md](docs/THEMES.md) and [docs/CONTRAST-AA.md](docs/CONTRAST-AA.md).
- Interface language selector in Settings > Appearance (`Automatic`, `Português`, `English`; `language = "system" | "pt" | "en"` in `config.toml`; desktop starts in English and `Automatic` defaults to English when the system locale cannot be detected, while `pt*` locales use Portuguese), with full English translation of the UI (Settings, main window chrome, welcome screen, Command Palette with bilingual search and context status, panels including explorer/Git/processes/Docker/Azure DevOps/notes/browser, Project Links, agents, Orchestrator, terminal blocks and Block AI, "fix with agent" prompt, paste/close guards, detached and floating windows, snippet runner, editor and Git Blame, previews, quick open, global search, command history, notifications, Orbit Remote notices, and in-app updater), switching live without restart; core error messages (Git, Azure DevOps, `config.toml`, notes, themes, language servers, Orchestrator) follow the interface language. See [docs/I18N.md](docs/I18N.md).
- Keyboard `Tab` / `Shift+Tab` field navigation across Settings, snippet forms, and Project Links.
- Theme from an image: Settings > Appearance > Background image > "Create theme from these colors", or the palette command "Create theme from an image...", builds a new light or dark theme from the image's main and most vivid colors (text kept at WCAG AA contrast), saves it in `themes/` and applies it.
- Window opacity: Settings > Appearance > Transparency > "Window opacity" (50% to 100%, `window_opacity` in `config.toml`, default opaque) lets the desktop show through behind Orbit. On Windows it applies immediately to the whole window, text included. On Linux, going from opaque to transparent needs a restart and a window compositor.
- Optional font ligatures in the terminal (Settings > Appearance > Fonts > Ligatures, off by default): with a ligature font such as the embedded JetBrains Mono, Fira Code, or Cascadia Code, sequences like `=>`, `<=`, and `===` are drawn as one glyph while keeping the cell grid.
- `config.toml` is reloaded automatically; an invalid file keeps the previous configuration.
- Comfortable or compact density, embedded Inter and JetBrains Mono fonts, vector icons, and no emojis.

</details>

<details>
<summary><b>Notifications: every detail</b></summary>

- Native OS notifications when a long command finishes (with exit status and duration), when an agent starts waiting for input or exits (both configurable in Settings), when a terminal prompt asks for a password or confirmation (`sudo`, `ssh`, passphrase, `(yes/no)`, `[Y/n]`, `gh auth login`, also surfaced in the tab indicator and attention inbox), and when terminal programs emit `OSC 9` or `OSC 777;notify` sequences while the tab is not in view (sanitized, 512-byte payload limit, deduplicated and rate-limited per session).
- Terminal bell (`BEL`), off by default: "Terminal bell" in Settings, under Notifications, can mark the tab that rang out of view with a bell icon until you look at it, or also send one native notification per unseen tab (`terminal_bell = "off" | "mark" | "notify"` in `config.toml`).
- Update check against GitHub Releases (also available in Settings > About alongside version, platform, license, and project links), with in-app download and install on Windows and on Linux for the AppImage and standalone binary (disable with `ORBIT_NO_UPDATE_CHECK`). Before installing, Orbit checks both the SHA-256 published by GitHub and the GPG signature of `SHA256SUMS.asc` against the embedded public key.
- `orbit://` addresses for Raycast, Alfred, PowerToys Run, Flow Launcher, and other launchers (off by default; Settings > Terminal > Window > "Open orbit:// addresses" registers Orbit as the handler on Windows and Linux): `orbit://open?path=<folder>` opens or creates the workspace for that folder, `orbit://new-tab?cwd=<folder>&text=<command>` opens a tab there and types the command at the prompt without running it, and `orbit://palette` opens the command palette. A second `orbit` launch hands the address to the running window over a local, token-protected socket; `orbit <folder>` also opens that folder.

</details>

### Orbit Remote & Orbit Server

Pair your phone or another computer with a QR code or link and keep working away from the desk: follow terminals, answer and approve agents, browse project files, review Git diffs and the branch graph, edit Obsidian notes, queue orchestrator tasks, check agent usage/quotas, start a new terminal or agent in any project, and get push notifications. On wide screens (`>= 900px`), the web app expands into a desktop layout with a sidebar, tabs, and an interactive `xterm.js` terminal. Run `orbit-server` on a Linux machine to keep terminals and agents running 24/7 with no open TCP ports, and connect the Orbit desktop app to one or more servers as native remote tabs. Traffic is end-to-end encrypted (X25519, ChaCha20-Poly1305) and you host the relay yourself. You can also share one tab by link, read-only, for up to 8 hours. See [docs/REMOTE.md](docs/REMOTE.md) and [docs/SERVER.md](docs/SERVER.md).

- **Flow view on your phone and browser**: paired devices connected to a host with the `flow` capability open a live Flow screen showing pending attention items, Orchestrator runs with parallel step grouping and read-only step inspection, open agents with live context, prompt-cache and cost metrics, and the request queue. Flow is the default home on new installs and one tap away on existing installs.
- **Notifications that say why**: your phone tells you which agent stopped and what it needs. The text is end-to-end encrypted, goes straight from your computer, and tapping it opens the tab.
- **Your agents' queue on your phone**: see what is running and what comes next, add a request, pause and resume. On an Orbit Server the queue keeps going with your computer off.
- **Chat with your agents on your phone**: agent tabs open the conversation as messages, with what the agent did summed up in one line and the permission request right below. The terminal is one tap away. Numbered lists, tables and links render in the conversation. Works with Claude Code, Codex and Qwen Code. See [docs/REMOTE.md](docs/REMOTE.md).
- **A terminal that fits your phone**: opening a tab on your phone resizes it to the phone's columns and rows, and it goes back to the computer's size when you leave or use it there again. See [docs/REMOTE.md](docs/REMOTE.md).
- **Update from your phone**: paired owners can check for and install a new release of the desktop app or Orbit Server from another device (*Settings > Versions* in the web app). Downloads are verified against the signed `SHA256SUMS`. Releases up to v0.108.0 cannot apply remote updates, so update `orbit-server` by hand once; existing installs add the systemd helper with `install-server.sh --update-helper-only`.
- **Flow control from your phone**: hosts with the `flow_control` capability let paired devices start a run with an optional budget, approve its plan, stop it, rerun a step and read step details and patches. Runs started from a device always wait for plan approval; share links are refused.
- **Activity Insights on your phone**: paired owners of a host with the `activity_metrics` capability see a 52-week contribution heatmap and daily and monthly charts of contributions, lines, tokens and cost, filtered by project.
- **Review from your phone**: tap a line of a diff to comment on it, see the checks of each pull request and ask the agent for a fix.
- **Show it instead of describing it**: attach photos and files from your phone or browser to any agent or terminal. Claude Code receives photos as images.
- **English or Portuguese**: the web app follows your browser's language, and you can pick one in its settings.

<details>
<summary><b>Orbit Remote & Orbit Server: every detail</b></summary>

- Follow and control sessions from a phone or browser through an end-to-end encrypted relay (X25519, HKDF-SHA256, ChaCha20-Poly1305; protocol v2 with capability negotiation, unified Flow view and per-agent session metrics for paired devices—never sent to share links—and full v1 backwards compatibility). Hosts only make outbound connections, over `ws://` or TLS `wss://` (rustls, no OpenSSL).
- Installable web app served by `orbit-relay` (defaulting to English for the page, web app manifest and web notifications, with Portuguese selectable in Settings): live Flow screen on hosts with the `flow` capability (pending attention items, Orchestrator runs with parallel step grouping and read-only step inspection, open agents with live context/prompt-cache/cost metrics via `session_metrics`, and the request queue; default home on new installs and one tap away on existing installs, keeping the previous interface on older hosts), clean mobile UI mirroring the desktop workspace with grouped lists, Auto/Dark/Light theme selector, the 6 Orbit accent colors in Settings, Desktop/Server/Relay version display with GitHub release update checks (`GET /api/version`, `ORBIT_RELAY_UPDATE_URL`, `ORBIT_RELAY_DISABLE_UPDATE_CHECK=1`), active-session orbital ring, QR pairing (live camera via jsQR, works on iPhone Safari, or a photo of the QR) or code pairing, quick host switcher and quick-start (`+`) in the header, terminal tab switcher, terminal menu (Blocks/Full screen toggle, `A-`/`A+` font zoom, copy output, `Ctrl+C`), touch keys (`Enter`/`y`/`n`), editable one-tap snippets, multiline long-message composer, smart auto-scroll with jump-to-bottom button, draft preservation during live output, approvals, agent start with a choice of model (and, with the desktop app, an own worktree), past conversations to resume, 5 tabs per project (`Sessions · Files · Git · Graph · Notes`) with a syntax-highlighted file explorer/viewer, full Git client (stage/unstage, colored line-by-line diffs, commit with secret guard, fetch/pull/push, SVG branch graph, commit details, and branch/stash/tag checkout), orchestrator graph and message queue, Obsidian vault notes (list, read, save), a dedicated Usage/Quotas screen (Claude Code and Antigravity 5h/7d quotas and costs), Web Push notifications, and automatic PWA updates (with `no-cache` headers, network-first Service Worker, and a manual update button in Settings). On screens `>= 900px`, switches to a desktop layout with a projects/sessions sidebar, tabs, interactive `xterm.js` terminal (colors, cursor, automatic fit `Resize`), capability-gated actions (close session, create workspace, agent skip-permissions, access log), keyboard shortcuts (`Alt+T`, `Alt+W`, `Alt+[`, `Alt+]`, `Alt+K`), and an optional local browser lock (PBKDF2 password or Passkey). See [docs/REMOTE.md](docs/REMOTE.md).
- Headless 24/7 server (`orbit-server`, Linux `x86_64` and `arm64`, with an English CLI for help, errors and logs): keeps terminals and agents (Claude Code, Codex, Antigravity, GitHub Copilot, OpenCode, Qwen Code) alive continuously behind `orbit-relay` without exposing any TCP port; provides `run`, `pair` (Unicode QR + URL via `0600` Unix socket), `devices`, `revoke`, `status` (with `--json`), `check-config`, and `log` (with `--follow`), refuses to run as root (`UID 0`), enforces `0600` identity permissions, persists sessions and scrollbacks every 30s and on `SIGTERM`, serves protocol v2 plus remote Files, Git, and Notes, and ships with a hardened systemd unit (`packaging/orbit-server.service`), an installer that verifies the release signature (`packaging/install-server.sh`), an uninstaller with `--purge` (`packaging/uninstall-server.sh`), an optional `Dockerfile`, and an Oracle Cloud guide in [docs/SERVER.md](docs/SERVER.md).
- Desktop as a client for multiple `orbit-server` hosts: Settings > Remote > Servers pairs the desktop with one or more servers via `orbit-server pair` links (saved in `servers.json` with `0600` permissions) with automatic reconnection; remote projects appear in the sidebar with a cloud icon, server name, and status, and open as regular desktop terminal tabs (full colors/cursor/keyboard, automatic `Resize`, `+` to open a remote shell, and "Close on server").
- Share one tab by link, read only: Command Palette > "Share this tab by link (read-only)" copies a one-time pairing link (same end-to-end encryption) that opens the mobile web app on just that tab. The guest can watch but not type, cannot see other tabs or agents, and loses access after 8 hours, when the tab closes, or with "Stop sharing this tab". Needs Orbit Remote connected. See [docs/REMOTE.md](docs/REMOTE.md#share-a-tab-by-link).

</details>

## Keyboard shortcuts

| Area | Shortcuts |
| --- | --- |
| Tabs | `Ctrl+T` new tab · `Ctrl+W` close pane · `Ctrl+Shift+T` reopen closed tab or pane · `Ctrl+Tab` / `Ctrl+Shift+Tab` recent tabs · `F2` rename tab · `Ctrl+1..9` select tab |
| Agents | `Ctrl+Shift+J` next agent waiting for you |
| Splits | `Ctrl+Shift+D` / `Ctrl+Shift+E` split pane (auto side-by-side / stacked) · `Ctrl+Shift+Arrows` (`Home`/`End`) resize split |
| Everywhere | `Ctrl+K` command palette · `Ctrl+,` settings |
| Blocks | `Ctrl+Shift+B` toggle blocks/raw · `Ctrl+Up` / `Ctrl+Down` navigate blocks · `Ctrl+Shift+C` copy · `Ctrl+Shift+Space` quick select |
| Search | `Ctrl+F` find (terminal) / find and replace (editor) · `Ctrl+Shift+F` global search · `Ctrl+R` command history |
| Files | `Ctrl+P` quick open · `Ctrl+O` open file · `Ctrl+S` save |
| Panels | `Ctrl+B` explorer · `Ctrl+Shift+G` Git panel · `Ctrl+I` inspector · `Ctrl+Shift+N` notes · `Ctrl+Shift+O` browser · `Ctrl+Shift+P` processes |
| Agents | `Ctrl+Shift+A` agent launcher · `Ctrl+Shift+M` agent voice · `Ctrl+Shift+L` live flow (Claude) · `Ctrl+Shift+I` prompt composer |

Shortcuts can be changed in Settings > Shortcuts, which warns about conflicts.

## Known limitations

<details>
<summary>What Orbit can't do yet, and why</summary>

- **Editor cursor placement**: Iced 0.13 cannot position the cursor by absolute offset, so find and path navigation scroll to any line but only place the cursor within the first 4,000 lines; beyond that the target line is highlighted in the gutter.
- **Links in the editor**: Iced's `text_editor` cannot underline inline alongside syntax highlighting; `Ctrl+click` at the cursor still opens links. Underlines appear in the terminal.
- **Integrated browser**: on Linux (WebKitGTK) it is a dedicated window rather than an embedded view; macOS uses the OS default browser. Linux builds need `libwebkit2gtk-4.1-dev` and `libgtk-3-dev`.
- **Notes**: images, footnotes and embedded notes show as text. The open note follows changes made outside Orbit, but the note tree refreshes on open, save, or manual refresh rather than through a file watcher.
- **Auto-update**: in-app install covers Windows and the Linux AppImage/binary and only installs a download whose SHA-256 matches both GitHub's release asset digest and a GPG-verified `SHA256SUMS` (`SHA256SUMS.asc`); Linux system-package installs (such as `/usr/bin/orbit` or read-only folders) skip the download and either copy `sudo dnf upgrade --refresh orbit` (when the dnf repo is configured) or open the release page.
- **Window opacity**: on Windows it applies to the whole window, text included; on Linux it needs a window compositor.
- **Font ligatures**: Iced 0.13 splits text at Unicode line-break opportunities before shaping, so `=>`, `<=`, `>=`, `==`, and `===` join, but `!=`, `->`, and `|>` stay separate.
- **Agent execution graph**: available for Claude tabs only; with older Claude Code transcripts (no per-subagent files) a subagent shows as one step.
- **Orbit Remote & Server**: relay state is held in memory only; in desktop tabs connected to an `orbit-server`, local file links, the file explorer, and local block actions are disabled with a short notice. See [docs/REMOTE.md](docs/REMOTE.md) and [docs/SERVER.md](docs/SERVER.md).

</details>

## Workspace layout

<details>
<summary>How the repository is organized</summary>

```text
orbit/
├── Cargo.toml                  # Cargo workspace and shared dependencies
├── CHANGELOG.md                # Release history (Keep a Changelog)
├── PRIVACY.md                  # Privacy policy (local storage, optional E2EE relay, controls)
├── assets/
│   ├── brands/                 # Official provider brand icons (Claude, OpenAI, Antigravity, Copilot, OpenCode, Qwen)
│   ├── fonts/                  # Embedded Inter and JetBrains Mono + OFL licenses
│   └── icons/                  # Logo, Windows .ico, and window icons
├── crates/
│   ├── orbit-core/             # Domain model, Git and history, themes, links, notes, orchestrator, LSP client, storage
│   ├── orbit-host/             # Headless PTY/session lifecycle manager (SessionHost), orchestrator runner, and remote protocol state
│   ├── orbit-pty/              # PTY manager, shell integration scripts, Windows PowerShell/MSIX discovery, OSC 133 parser
│   ├── orbit-term/             # alacritty_terminal wrapper, palettes, input encoder, blocks, search
│   ├── orbit-api/              # Local HTTP API and MCP server (`orbit mcp`) for programs outside Orbit
│   ├── orbit-update/           # Shared release download and signature verification for self-update
│   ├── orbit-remote-client/    # Orbit Remote E2EE crypto, wire protocol v2, desktop/device clients
│   └── orbit-relay/            # Orbit Remote WebSocket relay, web push, and mobile/widescreen web app (+ Dockerfile)
├── apps/
│   ├── orbit/                  # Native Iced desktop app (WebView2/WebKitGTK browser feature, on by default)
│   └── orbit-server/           # Headless 24/7 Linux server binary (orbit-server) (+ Dockerfile)
├── docs/
│   ├── AGENT-MAP.md            # Orbit map: agents of every project
│   ├── API.md                  # Local API and MCP: setup, tools, security
│   ├── ARCHITECTURE.md         # Architecture overview and crate boundaries
│   ├── AWAY-SUMMARY.md         # While you were away summary screen
│   ├── CODE-SIGNING.md         # Code signing analysis and checklist
│   ├── CONTRAST-AA.md          # WCAG AA contrast study and applied tokens
│   ├── CONVERSATIONS.md        # Finding and resuming past agent conversations
│   ├── COSTS.md                # Agent costs, prompt cache, context radar, Continue clean and spend warning
│   ├── I18N.md                 # Interface language configuration and coverage
│   ├── images/                 # Screenshots used in this README and the docs
│   ├── LIBRARY.md              # Skills, agents and instructions screen
│   ├── OUTPUT-CARDS.md         # Structured test and JSON output cards
│   ├── PROJECT-CONFIG.md       # Committable .orbit/project.toml and vault links
│   ├── QUEUE.md                # Request queue for agents, on the desktop and on Orbit Server
│   ├── README.md               # Documentation index
│   ├── release-key.asc         # Public GPG key for verifying releases
│   ├── REMOTE.md               # Orbit Remote: security model, relay deploy, pairing
│   ├── REVIEW.md               # Commenting on a diff and sending it to an agent
│   ├── SAME-TASK.md            # The same task in several agents
│   ├── SERVER.md               # Orbit Server: headless 24/7 setup, systemd, Oracle Cloud guide
│   ├── THEMES.md               # TOML theme format and hot-reload guide
│   ├── UNDO.md                 # Undoing what a request changed
│   └── WORKTREES.md            # Worktree setup, pull requests, checks and cleanup
├── packaging/                  # Windows installer, Linux AppImage, dnf repository, orbit-server.service, and winget manifest scripts
├── scripts/                    # Reproducible benchmark and release helper scripts
├── site/                       # Public website (GitHub Pages)
├── vendor/                     # Patched iced crates (software renderer fixes, via [patch.crates-io]); see vendor/README.md
└── .github/workflows/          # CI (format, Clippy, tests, builds, releases) and winget
```

</details>

## Building and running

### Prerequisites

- Rust stable toolchain (`rustup`, `rustc`, `cargo`)
- On Linux (Debian/Ubuntu), install the windowing and font headers:

```bash
sudo apt-get update
sudo apt-get install -y pkg-config libfontconfig1-dev libxkbcommon-dev \
  libwayland-dev libx11-dev libxcursor-dev libxrandr-dev libxi-dev
```

### Checks and tests

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

### Run the desktop app

```bash
cargo run --package orbit
```

### Build a release binary

```bash
cargo build --release --package orbit
```

The integrated browser (`browser` feature) is on by default. To build without it (no WebView2/WebKitGTK dependency):

```bash
cargo build --release --package orbit --no-default-features
```

The executable is written to `target/release/orbit` (or `orbit.exe` on Windows).

## Documentation and releases

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): crate boundaries and design
- [docs/API.md](docs/API.md): local API and MCP server, how to connect Claude Code and Claude Desktop
- [docs/REMOTE.md](docs/REMOTE.md): Orbit Remote security model, relay deployment, pairing
- [docs/SERVER.md](docs/SERVER.md): Orbit Server headless 24/7 setup, systemd unit, and Oracle Cloud guide
- [docs/THEMES.md](docs/THEMES.md): custom theme specification
- [CHANGELOG.md](CHANGELOG.md): full release notes
- [docs/CODE-SIGNING.md](docs/CODE-SIGNING.md): code signing analysis and checklist
- [docs/release-key.asc](docs/release-key.asc): public GPG key for verifying releases
- [packaging/windows](packaging/windows/README.md): Windows installer (Inno Setup)
- [packaging/winget](packaging/winget/README.md): winget package `cpracideli.Orbit`
- [PRIVACY.md](PRIVACY.md): full privacy policy (local storage, optional E2EE relay/Web Push, retention, and controls)
- [Releases](https://github.com/cpracideli/orbit/releases): downloadable builds for Windows (installer and portable `.exe`), Linux (binary, `.deb`, `.rpm`, `.AppImage`), macOS (`arm64` `.tar.gz`), `orbit-relay`, and `orbit-server` (`x86_64`, `arm64`)

## Support Orbit

Orbit is free and open source. If it helps you, consider [sponsoring the project on GitHub](https://github.com/sponsors/cpracideli).

Donations support ongoing development and two goals:

1. **A public relay**, so Orbit Remote works without hosting your own. Self-hosting will remain available.
2. **Native iOS and Android apps** in the App Store and Google Play.

## License

Orbit is released under the [MIT License](LICENSE).

## Code signing policy

Free code signing provided by [SignPath.io](https://signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

### Team roles

- **Authors, Committers, and Reviewers:** [Caio Pracideli (@cpracideli)](https://github.com/cpracideli)
- **Approvers:** [Caio Pracideli (@cpracideli)](https://github.com/cpracideli)

Release binaries are built transparently from source via GitHub Actions and require manual approval before signing.

### Privacy policy

This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it.

Orbit collects no telemetry, analytics, or crash reports. Network requests only occur for:

- **Update checks** against GitHub Releases (can be disabled with `ORBIT_NO_UPDATE_CHECK=1`, or `ORBIT_RELAY_DISABLE_UPDATE_CHECK=1` on `orbit-relay`).
- **Orbit Remote & Server** only when explicitly paired by the user with a self-hosted relay or `orbit-server` (end-to-end encrypted).
- **Link previews** only when explicitly triggered by the user (`Shift+click`).
- **Pull request checks** through your own `gh`, for projects on GitHub (to turn it off, use "Notify PR checks" in Settings, under Notifications).
- **Web push** straight to your browser's push service, only if you turn on notifications on a paired phone (encrypted text).
- **Azure DevOps sprint panel** only when explicitly opened by the user with a configured organization/project and PAT (never written to disk).

See [PRIVACY.md](PRIVACY.md) for the full privacy policy.
