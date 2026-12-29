# Changelog

All notable changes to **Orbit** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- **Mermaid diagrams in the Markdown preview**: `mermaid` code blocks in a Markdown file are drawn as diagrams, in the light and dark themes, for flowchart, sequence, class, state, ER, Gantt, pie, mindmap, git graph, journey and timeline. Other diagram types show the code with a note that they are not supported yet.
- **Hide projects you are not using**: point at a project in the sidebar and click the crossed-out eye, use its right-click menu, or run **Hide current project** from the Command Palette. The folder, tabs, links, vaults, queue and history all stay. Hidden projects wait in a closed **Hidden** section at the end of the list, and in the palette as **Hidden project: name**; opening one, or adding its folder again, brings back the same project. One with something running, waiting for you or just finished stays in sight under **Hidden**. The welcome screen, the agent list and the Orbit map leave idle hidden projects out, the phone app groups them the same way, and Orbit Server projects can be hidden per computer. See [docs/HIDDEN-PROJECTS.md](docs/HIDDEN-PROJECTS.md).
- **Resizable side panels**: drag the border of the left sidebar, the Context panel, the live agent flow or the Flow inspector to change its width, and double-click the border to go back to the default. The left sidebar keeps one width for everything it shows. Widths are saved in `state.json` and give room back to the main pane when the window shrinks.
- **Customize the Orbit map**: agents can be a ball, a planet or the picture of their provider, and each project gets its own planet, with nine ready-made textures (bands, rings, storm, ocean, craters, dunes, ice, volcano and smooth), eleven colors or a picture of yours. **Customize**, at the top of the map, shows every choice live; the same options are in *Settings > Appearance*.
- **Picture of each agent**: replace the official mark of an agent with a planet, a ball or a picture of yours in the tabs, cards and lists of the desktop app. The phone app keeps the official marks.
- **Notes edited already formatted**: a vault note no longer has separate edit and view modes. You write in the formatted text, as in Obsidian's live preview, and the Markdown marks show only where the cursor is. Headings, lists, tasks you can check with a click, quotes, callouts, tables, code blocks, properties, tags and links are drawn in place. `Enter` continues a list, `Tab` indents it, and a link to `[[note#section]]` goes to the section.
- **Notes save themselves** about a second after you stop writing, and when you leave the note, the window or the app. If Obsidian, Git or an agent changes the open note, Orbit shows the change, joins it with yours when they are in different lines, and asks which one to keep when they are not.

### Changed

- **Vault links in the notes tree**: a linked item now shows an icon with its state in a tooltip, and the link, link in repo and unlink actions appear as icons while the pointer is over the row.

### Fixed

- Saving a note keeps its line endings and file permissions.
- The notes tree shows the names of folders and notes again. Since 0.111.0 the link buttons of each row took all the space of the sidebar, and the header lost its last button.
- With the vertical tab bar on, screens that adapt to the width of the main pane no longer count the tab column as free space.

## [0.115.0] - 2026-12-29

### Changed

- Refined Flow graph canvas: a soft dot grid with faint orbital arcs, neutral cards with a state accent bar on the left, a typed border only on the selected card, a calmer running aura and thinner edges with a travelling dot on running steps.
- Desktop v3 primary rail: Flow, Terminal, Files, Git and Activity, with Settings at the bottom. Notes, the browser and Remote access moved to the command palette; each one appears in the rail while active, and can be pinned with a right-click or the "Pin or unpin" palette commands.
- Desktop v3 status strip: four calm pills (Project, Agents, AI, System) with popovers that close on Esc or an outside click. Dictation, broadcast and focus mode indicators stay visible while active. With only queued work, the Agents pill shows a hollow ring and the queued count.

## [0.114.0] - 2026-12-29

### Added
- **Desktop Activity export and clear**: the Activity tab can export the recorded history as CSV (one row per day and workspace) or JSON, and **Clear activity** erases it after a confirmation.
- **Orbit Aurora theme**: a new built-in dark theme with indigo surfaces and a violet accent, available in Settings next to Obsidian and Paper. Existing theme folders are not rewritten to add it.

### Changed
- **Shorter block action bar**: a terminal block now shows up to three actions for its state (failed: Fix with agent, Explain error, Rerun; running: Stop, Copy output; succeeded: Copy command, Copy output, Rerun) and a **…** menu with all the others, including **More commands…** for the command palette. The menu works with the arrow keys, Enter and Esc, and the bar now fits narrower panes.
- **Desktop shell refresh**: the workspace is now a floating canvas with a thin outline and a small gap above and below it, and tabs are borderless pills without the accent line.
- **Orbit Dark is now Orbit Obsidian and Orbit Light is now Orbit Paper**, with new palettes whose text, accent and status colors meet WCAG AA. Saved selections keep working; theme files you edited are kept as they are, and untouched ones are upgraded.

## [0.113.0] - 2026-12-29

### Added
- **Desktop Activity Insights**: the Usage & Activity overlay now has **Activity** and **Costs** tabs plus a **Show activity** palette command. Activity data loads off the UI thread and displays 4 summary KPIs (Today, 30-day Total, Current Streak, Best Day), metric and workspace switching (Contributions, Lines, Tokens, Cost), a cached 52-week heatmap canvas with hover/click day inspection, and explicit loading, empty, and error states.
- **Desktop Activity Insights bar charts**: the Activity tab now shows daily bars (14 or 30 days, with the daily average) and monthly bars for the last 12 months, with the current month striped as partial. They follow the selected metric and workspace, show exact values on hover, and draw lines added above and removed below the baseline.

## [0.112.0] - 2026-12-29

### Added
- **Activity Insights screen in the Relay web app**: paired owners connected to a host with the `activity_metrics` capability can view a 52-week contribution heatmap, 14-day/30-day daily bars, 12-month monthly bars, metric switching (Contributions, Lines, Tokens, Cost), and project filtering, with host-clock dates and explicit empty, loading, and unsupported states.

### Fixed
- A `.orbit/project.toml` that cannot be loaded (invalid TOML, symlink, newer `schema_version`, size or read error), or whose `[[vault_links]]` are all rejected, no longer makes remote notes and `orbit-server` fall back to every configured vault (#356).

## [0.111.0] - 2026-12-29

### Added
- **Committable project config (`.orbit/project.toml`)**: repositories can now commit project links (`https://`, `http://`, `obsidian://open`, `obsidian://search`), `[azure_devops]` settings, repository-scoped `[[link_rules]]`, and proposed `[[vault_links]]`. Orbit loads the file automatically in the background on open, activation, and file changes, preserves comments on edits via `toml_edit`, and badges legacy local-only links with a **Move to repository** action.
- **Layered Obsidian vault links (Vault, Folder, File)**: link an entire vault, a single folder, or a single Markdown note from the Notes sidebar (either only on this computer or in `.orbit/project.toml`), with **Linked**, **Included**, **Pending**, **Not found**, and **Ambiguous** badges plus a per-computer approval and disambiguation banner.
- **Multi-provider read-only vault exposure**: agent tabs, Flow runs (planner, advisor, and worktree/code nodes), and `orbit-server` share one `VaultExposure` pipeline exporting `ORBIT_PROJECT_VAULTS`, `ORBIT_PROJECT_VAULT_FOLDERS`, and `ORBIT_PROJECT_VAULT_FILES`, using private read-only staging copies under `<config_dir>/vault-refs/<workspace_id>/` for single-file links on Copilot, OpenCode, Qwen Code, and Antigravity, merged `--settings` read/deny rules for Claude Code, and `OPENCODE_CONFIG_CONTENT` rules for OpenCode V1/V2.
- **Server opt-in for repo vault links**: `orbit-server` supports `trust_repo_vault_links = true` per `[[workspace]]` (default `false`) and enforces folder/file scope on remote note listing, reading, and saving.
- **Activity record (engine for Activity Insights)**: the desktop app now keeps a local `activity.json` with commits made in the Git panel, the Git area (including amends) and from your phone, agent turns, lines changed by editor saves, commits and agent requests, commits agents make in the terminal (with request undo on), Flow commits, and daily agent tokens with an estimated cost. Lines edited and then committed are counted once. Desktop hosts answer a new `activity_metrics` remote capability. Nothing is sent anywhere and there is no screen for it yet; `[activity] enabled = false` in `config.toml` turns it off.

### Fixed
- Files saved by **Save all** on close and by **Save as** are now marked as saved by you, so undoing an agent request no longer treats them as the agent's changes.

### Security
- **Untrusted repository protection**: `.orbit/project.toml` enforces strict URL allowlists (rechecked after link-rule expansion), file/entry size caps, regex size limits, and symlink refusal. Repository `[[vault_links]]` require per-computer approval before exposing local notes to AI tools, disable the all-vaults fallback even while pending, and never grant directory access to parent folders when linking a single file.

## [0.110.0] - 2026-12-28

### Added
- **Flow and Squad control from your phone**: on hosts with the `flow_control` capability, paired owners can start a run in a project with an optional budget, approve its plan, stop it, rerun a step and read the details and diff of each step from the web app. Runs started this way always wait for plan approval and never skip agent permissions.

### Changed
- On `flow_control` hosts, the task field in the web app's Graph tab opens the new run form, so the phone no longer queues a follow-up while a run is active. Older hosts keep the previous behavior.

## [0.109.0] - 2026-12-28

### Added
- **Remote self-update for the desktop app and Orbit Server**: paired owners can check for and install a new release from another device. Downloads are verified against the signed `SHA256SUMS`, including the release version. On Linux, `orbit-server` applies the update through a root systemd helper (`orbit-server-update.path` and `.service`) and restores the previous binary if the new version does not run; existing installs add the helper with `install-server.sh --update-helper-only`. No published release up to v0.108.0 includes `apply-update`, so on those versions update the `orbit-server` binary first: restarting an older published build does not enable remote updates and only closes active sessions. Once the binary supports it, the helper is detected without a restart.
- **Remote self-update in the Relay web app** (*Settings > Versions*): paired owners connected to a host with the `remote_update` capability can check for updates, confirm before restarting, review active agent/command counts with an explicit interruption opt-in, see a hard block when files have unsaved changes, follow live downloading/verifying/restarting progress with automatic completion detection on reconnect, copy manual update commands for unsupported installs, and view clear error/disabled states. Guest share sessions hide and block all remote update controls.
- **Flow control over Remote**: a host with the `flow_control` capability lets paired devices start a run in a project with an optional budget, approve its plan, stop it, rerun a step and read the details and patch of each step. Runs started from a device always wait for plan approval and never skip agent permissions, and share links are refused.
- **Flow and Squad control in the Relay web app**: with a host that announces `flow_control`, paired owners can start a run (project, task, mode, planning agent and optional budget caps), approve its plan, stop it after a confirmation, rerun a finished step and read each step's details and unified diff from the phone. Runs started there always wait for plan approval and never skip agent permissions. On these hosts the Graph tab task field opens the same form instead of sending `send_orchestrator_task`, so it no longer queues a follow-up while a run is active. Share links and hosts without the capability stay read-only.

## [0.108.0] - 2026-12-28

### Added
- **Flow on desktop**: the Orchestrator tab is now **Flow**, one screen with the task input, the step graph with its timeline, open agents and recent runs, and a side inspector with what needs you, the prompt cache countdown, context health (with **Compact** and **Continue clean**), spend and the selected step. It opens by default on new installs and is one click away on existing ones, without changing your open tabs. On narrow windows the inspector moves behind **Details** and the controls wrap, and a request is only approved from a card that shows it whole.
- **Squad mode (engine)**: set `orchestrator_mode = "squad"` to give each Flow step a role, spread the steps over the installed agent CLIs and have another CLI review the code. A review that asks for changes reopens the step and reruns stale dependents (up to two rounds by default). Includes Flow budgets (steps, tokens and cost) enforced before each step and a bounded structural index of the repository cached by `HEAD` for the planner. Screens to configure it come later.

### Changed
- **Flow icon and name**: the activity rail icon shows a badge when something needs you or a run is active, and the command palette entry is now **Open Flow**.

### Fixed
- **Website**: prevented sunrise glare from washing out text in the download section.

### Changed
- **English cleanup (first pass of the remaining leftovers)**: the Orchestrator run summary and follow-up context, the server install and uninstall scripts, the `orbit-server` systemd unit and Dockerfile, the sample snippets and layout headers, and several error messages are now in English. `packaging/uninstall-server.sh --purge` asks you to type `DELETE` (it was `APAGAR`), and the regular confirmation takes `y`/`yes` (it was `s`/`sim`).

## [0.107.0] - 2026-12-28

### Added
- **Flow view in the Relay web app** (read-only): paired devices connected to a host with the `flow` capability now show the live Flow screen with pending attention items, Orchestrator runs with parallel step grouping and read-only step inspection, open agents with live context/prompt-cache/cost metrics (`session_metrics`), and the request queue. Flow is the default home on new installs and one tap away on existing installs; hosts without the `flow` capability keep the previous interface.

### Changed
- **Remaining Portuguese strings**: core messages (Git, Azure DevOps, agents, notes and remote replies) are now English until a language is chosen, and the whole `orbit-server` command line (help, errors, logs) is in English, so Orbit Server no longer answers in Portuguese; the web app manifest, the release version check and the WinGet workflow messages are in English too.

### Fixed
- An agent status added by a newer host no longer makes an older client fail to read the whole Flow view; it shows as idle.

## [0.106.0] - 2026-12-28

### Added
- **Flow over Remote** (protocol only, no new screen yet): paired devices can follow one view of what needs you, the Orchestrator runs, the open agents and the queue, updated at most once per second. The desktop also reports the context, prompt cache and cost of each agent. Older clients and hosts keep working, and share links never receive it.

### Changed
- **English everywhere else**: the changelog history is now in English, and web notifications, the web app page and the desktop app before the language preference is applied default to English.

## [0.105.0] - 2026-12-28

### Added
- **Continue clean** (`Ctrl+K`, or the context card): opens a new tab of the same agent, in the same folder and with the same model, that starts from a short handover with the goal, files touched, key decisions, remaining steps and Git state. Works with Claude Code, Codex, Antigravity, Copilot, OpenCode and Qwen Code. The previous tab stays open.
- **Prompt cache in the status bar**: Claude tabs show how long the cache still lasts (`cache 42m`) and when it is cold. Orbit never sends anything to keep it alive.

### Changed
- **Compact agent context** only runs while the agent is idle. With the agent working, asking something or holding unsent text, Orbit says why instead of typing the command.
- **Context notice**: now a card on the agent's tab, shown at 60% of the context window (or 250k tokens on larger windows) and again at 80%. *Settings > Agents > Costs and usage* changes the first level.
- **English defaults and documentation**: automatic language detection now falls back to English when the system locale cannot be determined (Portuguese locales and explicit Portuguese selection are unchanged), internal planner, advisor and block AI prompts are written in English while replying in the task or interface language, and project documentation and packaging READMEs are standardized in English.

### Fixed
- **Claude cost estimate**: cache writes kept for 1 hour are priced at 2 times the input, not 1.25. The estimate is used when the Orbit status line is off or blocked, and was too low for those sessions.

## [0.104.0] - 2026-12-28

Update the relay (`orbit-relay`) as well to see Desktop, Server, and Relay versions with update checks in the web app.

### Added
- **Versions in the Relay web app**: Settings lists the Desktop, Server and Relay versions and whether each one is up to date, has an update (with a link to the release) or is unknown.
- **Relay version endpoint**: `GET /api/version` reports the relay version and whether a newer release exists, checking GitHub at most once every 30 minutes (`?refresh=1` allows one check per minute). `ORBIT_RELAY_UPDATE_URL` changes the address and `ORBIT_RELAY_DISABLE_UPDATE_CHECK=1` turns the check off.
- **Host version in Remote**: desktop and server now send their version and kind to paired devices.
- **Orchestrator steps build on each other**: Orbit commits what a code step changed on the step's own branch, and a dependent step starts from that commit. With several code dependencies, their commits are merged first; a conflict puts the step in **Needs attention** with the list of files, and it can run again once solved. A review runs in a detached worktree at the reviewed commit.
- **Step outcomes**: each step hands over a short result (summary, verdict, changed files, tests, commit) to the steps that depend on it, as delimited data and never as raw logs. Outcomes are saved in the run history; older runs still open.

### Changed
- **Orchestrator permissions**: steps that change code may edit files, and planning, advice, reviews and other read-only steps may not, with explicit flags for Claude Code, Codex, Antigravity, Copilot, OpenCode and Qwen Code.
- **Orchestrator isolation**: a step whose git worktree cannot be created now fails with the reason instead of running in the project folder. Outside a git repository, code steps run only in plans with a single step.
- The orchestrator runner moved to `orbit-host`, without a user interface, so that `orbit-server` can drive it too.
- **Faster startup**: the window appears before the tabs are reopened. Terminals then come back one at a time, starting with the tab on screen; agent detection, Git, notes, Orchestrator history, icons and snippets are loaded in the background. `ORBIT_STARTUP_TRACE=1` prints the timing of each phase in the terminal.

### Security
- **Orchestrator commits**: local files copied into the worktree (such as `.env`) stay out of the commit, and a credential file or a detected secret blocks it.

### Fixed
- **Orchestrator**: a task sent from the phone to a project that no longer exists is rejected instead of running in the folder of the project on screen.
- **Agent notes**: a reopened agent receives the notes linked to its own project, not those of the project on screen.

## [0.103.0] - 2026-12-26

Also update the relay (`orbit-relay`) to get the new true-color terminal and the **Conversation | Terminal** flow for all agents on your phone and in the web version.

### Added
- **True-color mobile terminal (`orbit-relay`)**: full support for ANSI 16 colors (+ bright), 256 colors, 24-bit TrueColor and text styles (`bold`, `dim`, `italic`, `underline`, `strikethrough`, `inverse`, `hidden`), with XSS-safe escaping and `screen` mode as the default.
- **Universal Conversation | Terminal flow (`orbit-relay`)**: automatic fallback built from the terminal output for providers without a structured history on disk (Antigravity `agy`, Copilot, OpenCode and custom agents), while native transcripts keep priority.
- **Status bar and shortcuts in the desktop terminal (`orbit-relay`)**: live dimensions (`cols×rows`), `A-`/`A+` controls, Snippets, Clear and `^C`, the `Ctrl+Shift+C/V` shortcuts and `Ctrl+/-/0` zoom, plus the agent icon on tabs.

### Fixed
- **Line reflow on the phone (`orbit-relay`)**: width measurement now accounts for box-drawing characters (`─`) with a safety margin, `phoneFit` is invalidated when the font/mode/rotation/webfont changes, and `white-space: pre` in `screen` mode was adjusted to avoid orphaned wraps of `────` dividers.

## [0.102.0] - 2026-12-26

To see the official Copilot, OpenCode and Qwen Code icons on your phone, also update the relay (`orbit-relay`).

### Added
- **Official provider icons**: GitHub Copilot, OpenCode and Qwen Code now show their official icons in the app, on the website and in the `orbit-relay` PWA, adapted to the light and dark themes.

### Fixed
- **Agent comparison**: saved races with Gemini CLI no longer prevent the others from loading.

## [0.101.0] - 2026-12-26

To see the new official icon and the updated list of agents on your phone, also update the relay (`orbit-relay`).

### Changed
- **Unified official icon**: the official Orbit icon is now used consistently in the app, in `README.md`, on the website (`favicon.svg`) and in the `orbit-relay` PWA.

### Removed
- **Gemini CLI**: removed from the app, `orbit-server`, the PWA and the website (including the orbital map). Old settings and state that reference Gemini still open without errors.

## [0.100.0] - 2026-12-26

### Changed
- **Orbit map** with a new look: spherical planets with bands, atmosphere and glow, orbits with depth, a starry sky instead of the dot grid, glowing agents and a pulsing ring on whoever is waiting for you. The position of each project and agent doesn't change.
- **Split terminal** now alternates on its own between side by side and stacked. `Ctrl+Shift+D` and `Ctrl+Shift+E` do the same thing.

### Added
- **macOS build (Apple Silicon / `arm64`)**: `orbit-macos-arm64.tar.gz` package included in CI and in releases (signed in `SHA256SUMS`; opens links in the system browser, with no embedded browser).
- **Support the project**: option in *Settings > About*, a badge and `.github/FUNDING.yml` pointing to GitHub Sponsors.
- **Project icon**: right-click the project in the sidebar, or use *Project icon* in the palette, to use an Orbit icon or an image (PNG, JPEG, WebP).
- **AI provider icon** on terminals, in the sidebar and on tabs, also for `claude-personal` and custom agents.
- **Reorder tabs**: drag one tab over another, in the top bar or the vertical one; a line shows where it will drop. The order is kept when you reopen Orbit.
- **Per-project environment variables**: in *Settings > Agents > Environment variables*, each project can use the active profile, its own profile or none. It applies to terminals, agents, the Orchestrator and block AI; if the profile sets `CLAUDE_CONFIG_DIR`, the usage, stream and resume of Claude tabs read that folder.
- **Claude defaults for custom agents**: a command such as `claude-personal` can be marked with *This is Claude Code* and open with the configured model, advisor and permissions.

### Fixed
- **Accents in the terminal (Windows)**: dead keys no longer send the accent before the letter (`avi~ão` now comes out as `avião`), and `~` + space types `~`.
- **PowerShell (Windows)**: opening a terminal no longer fills the screen with blocks of old commands or makes the tab title flicker. With PSReadLine 2.2 or earlier, the integration treated each line of the history file as an executed command.

## [0.99.0] - 2026-12-26

To see Qwen Code with its name and the Conversation view on your phone, also update the relay (`orbit-relay`).

### Added
- **Qwen Code CLI (`qwen`)**: automatic detection, agent launcher (`Ctrl+Shift+A`), command palette, model (`--model`), headless orchestrator (`-p`), session resume (`--session-id` / `--resume`), search of past conversations (`~/.qwen/projects/*/chats/*.jsonl`), Conversation view on the phone, `orbit-server` and mobile PWA (neutral icon).

### Changed
- Website: Qwen Code added to the list of agents, the orbital map (7 planets framed, including in "Know who needs you") and the frequently asked questions, plus the news about AI blocks, autonomy, SSH, diagnostics/review/tests and voice dictation.

### Known Limitations
- Orbit doesn't inject per-tab hooks into Qwen Code via the command line, nor does it change `~/.qwen/settings.json`; so tab state is still read from the screen (as with Codex, Gemini and Antigravity), and switching conversations inside an open tab (`/clear`, `/new`, `/reset`, `/resume`) doesn't update the id followed on reopen or in the phone's Conversation view. Cost/usage and Skills and agents don't read Qwen Code yet.

## [0.98.0] - 2026-12-26

### Added
- **Agent autonomy levels**: ask all (default), safe read-only, custom rules or full auto, with a history of auto-approved requests in the agent inbox. Questions, plan approval and requests to leave the sandbox always require confirmation.
- **SSH with automatic blocks**: per-server or global option in Settings > Terminal > SSH connections to turn on blocks in the remote shell after login, without storing passwords.
- **Fix diagnostics with agent**: button in the editor's diagnostics popup and command in the palette.
- **Review and generate tests**: actions in the Git panel and area, in the palette and in the Explorer menu.
- **Voice dictation**: card in Settings > Terminal, available in any terminal, agent and in the Composer, with no automatic Enter.

## [0.97.0] - 2026-12-25

### Added
- **Explain command with AI**: type `#? <command>` at the prompt (with AI in the prompt turned on) or open `Ctrl+K` > "Explain command with AI" to see what the command and its flags do and the possible risks, without running anything.
- **Analyze block output with AI**: action on the block bar and in the palette (`Ctrl+K` > "Analyze block output with AI") to summarize the output of any block (successful or failed), highlight warnings and suggest the next step, with the option to continue in an agent tab.
- **`orbit ask` in the terminal (pipes)**: CLI subcommand `orbit ask [--format text|markdown|json] [--provider ...] [--no-stdin] "<question>"` that reads input from the pipe, masks secrets before sending it to the local AI CLI (without opening a window or running tools) and prints the answer.
- **Proactive correction at the prompt**: suggests high-confidence fixes for command typos (such as `gti status` -> `git status`) even before Enter, accepted with the right arrow, in addition to the correction after "command not found".

### Changed
- Website: GitHub Copilot CLI and OpenCode added to the list of agents, the orbital map and the frequently asked questions.

## [0.96.0] - 2026-12-25

To see the two new agents by name on your phone, also update the relay (`orbit-relay`).

### Added
- GitHub Copilot CLI and OpenCode in the agent launcher, the palette, the queue, the orchestrator, `orbit-server` and on the phone, with a neutral icon.
- Tab state for both: working, asking for permission, with a question or finished. You answer in the tab's terminal. Applies to Copilot 1.0.51 and later and OpenCode 1.19.6 and later (line 1) or 2.6.7 and later (line 2); on other versions the state is read from the screen. Details in [docs/REMOTE.md](docs/REMOTE.md#agent-requests).
- Tabs for both go back to the conversation they were in. Copilot conversations also show up in the past conversations search.

### Changed
- Settings > Agents > Costs and usage: "Claude Code requests" is now called "Agent requests", because it also turns the Copilot and OpenCode notices on and off.

### Known Limitations
- Copilot and OpenCode don't yet have a card for answering requests, a message-style conversation on the phone, or cost and usage, and they aren't part of Skills and agents. Past OpenCode conversations aren't listed.
- Model and effort can be chosen in Copilot, but not in OpenCode, which uses the one from its own configuration.

## [0.95.0] - 2026-12-25

### Added
- `orbit-server check-config`: validates the configuration file without starting the server.
- `orbit-server log --follow` (or `-f`): keeps printing new log lines.
- Dedicated `--help` for each `orbit-server` command. Details in [docs/SERVER.md](docs/SERVER.md).

### Changed
- Updated dependencies (vte 0.15, tokio 1.55, tokio-tungstenite 0.30 and minor fixes).

## [0.94.0] - 2026-12-25

### Added
- `orbit-server status --json`: server state as JSON (`schema_version` 1), without secrets, for scripts and monitoring.
- `packaging/uninstall-server.sh`: uninstalls `orbit-server`; with `--purge` it also removes configuration and state. Details in [docs/SERVER.md](docs/SERVER.md).

## [0.93.1] - 2026-12-25

For the new phone features, also update the relay (`orbit-relay`).

### Fixed
- Phone and web: icon-only or glyph-only buttons and status indicators got labels for screen readers.

### Changed
- Documentation: contributing guide, security policy, `docs/` index and a section on common server problems.
- More tests in the relay, the server, the remote client and the terminal.

## [0.93.0] - 2026-12-24

For the new phone features, also update the relay (`orbit-relay`).

### Changed
- Phone: agent messages in the Conversation view now safely render numbered lists, tables (with their own horizontal scrolling) and `http`/`https` links.

### Fixed
- Phone: after sending `/clear` followed by another message in the Conversation view, the pending `/clear` bubble disappears as soon as the new message enters the history.

## [0.92.0] - 2026-12-24

For the new phone features, also update the relay (`orbit-relay`).

### Added
- **Conversation on the phone**: on agent tabs, the phone opens the conversation as messages, with what the agent did summarized in one line and the permission request right below. The terminal is one tap away. Applies to Claude Code, Codex and Gemini. Details in [docs/REMOTE.md](docs/REMOTE.md#conversation-with-the-agent-on-the-phone).

### Changed
- Phone: an agent's message field grows with the text, and Enter on the device keyboard inserts a line break; the button sends.

### Fixed
- Phone: tapping the terminal output no longer opens the tab again.
- Editing the background image in `config.toml` while Orbit is open now takes effect immediately, without restarting (fix by @GabrielMachado20160609).

## [0.91.0] - 2026-12-24

For the new phone features, also update the relay (`orbit-relay`).

### Added
- **Phone-sized terminal**: when you open a tab on the phone, the terminal takes on the columns and rows of its screen, and goes back to the computer's size when you leave or return to using the tab on the computer. Details in [docs/REMOTE.md](docs/REMOTE.md#terminal-size-on-the-phone).
- The `orbit-server` startup log and the access log's `start` record show the server version.

### Changed
- Phone: Esc, Tab, the arrows and Enter are always visible above the message field; swipe the row to get the other keys.

## [0.90.0] - 2026-12-24

### Added
- **Orbit Server installer for Linux**: `sudo bash packaging/install-server.sh` downloads the binary (`x86_64` or `arm64`), checks the signature and the SHA-256, and creates the user, the sample configuration and the systemd unit. Details in [docs/SERVER.md](docs/SERVER.md).

### Fixed
- On Windows, terminal cards stay in the right place after the window is resized.

## [0.89.0] - 2026-12-23

### Added
- **Output cards**: tests (`cargo test`, pytest, Jest and Vitest) show how many passed and failed, the file of each failure, and buttons to send the failures to the agent or rerun only what failed; JSON responses become a table. Details in [docs/OUTPUT-CARDS.md](docs/OUTPUT-CARDS.md).
- **While you were away**: a summary when you come back with who is waiting for you, what finished and what was spent. Details in [docs/AWAY-SUMMARY.md](docs/AWAY-SUMMARY.md).

## [0.88.0] - 2026-12-23

For the new phone features, also update the relay (`orbit-relay`).

### Added
- **Orbit map**: a tab with the agents of all open projects, on a map and on cards to answer requests, see what each one is doing and send a new request (`Ctrl+Shift+Y`). Details in [docs/AGENT-MAP.md](docs/AGENT-MAP.md).
- **Past conversations on the phone**: search and continue Claude Code, Codex, Gemini and Antigravity conversations, on the computer or on Orbit Server.
- **Model and worktree on the phone**: choose the model when opening an agent and, on the computer, open it in its own worktree.

## [0.87.0] - 2026-12-23

For the new phone features, also update the relay (`orbit-relay`).

### Added
- **Skills and agents**: a screen with what Claude Code, Codex, Gemini and Antigravity read from the project and from your user folder, to create, edit in Orbit and send to the trash. MCP servers and hooks appear without any values. Details in [docs/LIBRARY.md](docs/LIBRARY.md).
- **Skills on the phone**: list, read, create, edit and delete, from the computer or from Orbit Server.
- Phone: close a computer terminal, and Shift Tab, left and right keys.
- **Sidebar by project**: how many agents are waiting for you, have finished or are running.

### Changed
- Read, Glob and Grep requests show the file or the search on one line.
- Output is only collapsed when it hides three lines or more.

### Fixed
- Command blocks, images and search follow the text when the terminal is resized, without losing the history.
- Single-line texts end with an ellipsis instead of breaking letter by letter.
- Phone: an agent opened with a request now starts on its own, and a note that has changed is not overwritten.
- Sharing a tab by link copies the link again.
- Linux: the process list no longer counts each thread as a process.

## [0.86.0] - 2026-12-23

### Added
- **Explorer menu**: new file or folder, open in the external editor or in the system, mention in the request to the agent and move to the trash.
- **File changed outside Orbit**: with unsaved changes, Orbit warns you and lets you view the disk version, choose one of the two or merge both.
- **Agent tabs named after the conversation topic**, also on the phone, and a shortcut to the next agent waiting for you (`Ctrl+Shift+J`). Finished agents are listed apart from those that need you.
- **What's new** after updating, also from the palette.
- Official Claude, Codex, Gemini CLI and Antigravity icons; a dedicated Notifications page in Settings.
- Select and copy more than fits on the terminal screen, and mouse events passed through to the program that asks for them.
- Phone: a notice when the connection drops, with the time of the data on screen.

### Changed
- Request cards collapsed into one line.
- Smaller binaries.

### Fixed
- Editor: undo and redo, scrolling, keyboard focus and notices outside the text.
- Window buttons and search always on screen, even with many tabs.
- Without a graphics card: full text and correct line numbers.
- Windows: the cursor's line number is readable.
- Settings: each page opens at the top and search finds every option.

## [0.85.0] - 2026-12-23

For the new phone features, also update the relay (`orbit-relay`), because it is what delivers the app. If you use Orbit Server, follow "Updating an installed server" in [docs/SERVER.md](docs/SERVER.md).

### Added

**Agents**
- **Answer Claude Code requests**: when it asks for permission, asks a question or wants a plan approved, the whole request appears on a card, in the agent list and on the paired phone, with buttons to answer. The first answer counts everywhere, and the terminal dialog keeps working. Requires Claude Code 2.1.80 or newer; the other agents still only notify you that they are waiting.
- **Request queue**: write what comes next and each free agent picks up the next one. The queue waits for permissions, questions and text you haven't sent yet, and pauses if a request stops midway. If Claude Code hits the usage limit, the queue carries on by itself when it comes back. Details in [docs/QUEUE.md](docs/QUEUE.md).
- **Undo a request**: restores the files to how they were before a request to an agent, including what it changed via commands. What you changed afterwards stays, the Git history doesn't change and you can undo the undo. The copies stay only on the computer, for 7 days. Details in [docs/UNDO.md](docs/UNDO.md).
- **The same task in several agents**: 2 to 5 agents get the same request, each in its own worktree, and you compare the results and bring one into the project. Orbit confirms first, because each agent spends on its own. Details in [docs/SAME-TASK.md](docs/SAME-TASK.md).
- **Past conversations**: searches the Claude Code, Codex, Gemini and Antigravity conversations on this computer and continues one of them in a tab. Codex, Gemini and Antigravity also return to the conversation when you reopen Orbit. Details in [docs/CONVERSATIONS.md](docs/CONVERSATIONS.md).
- **Spend warning**: with an amount set in *Settings > Agents > Costs and usage*, each tab warns you when it reaches 80% of it and when it goes over, with a button to interrupt the agent. On a subscription, the warning says the amount is the API equivalent. Details in [docs/COSTS.md](docs/COSTS.md).

**Git and worktrees**
- **Comment on diff lines**: click a line number, write what to change and send all the comments to an agent in a single message. Details in [docs/REVIEW.md](docs/REVIEW.md).
- **Ready-to-use worktrees**: a new worktree gets the `.env` and the other local files that Git ignores, and runs the setup command you choose for the project. It also applies to the Orchestrator and to the agents you registered. Details in [docs/WORKTREES.md](docs/WORKTREES.md).
- **Project worktrees**: commits, PR and checks of each worktree on one screen, with buttons to ask for the commit, create the PR, ask for the fix and clean up the folder and the branch without losing commits.
- **PR check notices**: Orbit tells you when they finish and, if they failed, asks the agent for a fix in one click. Uses `gh`; to turn it off, *Settings > Terminal > Notifications > Notify PR checks*.
- **Queue and worktrees in the local API and MCP**: eight new tools, and `start_agent` accepts the folder the agent opens in. Details in [docs/API.md](docs/API.md).

**Phone and browser**
- **Notifications that say why**: the phone shows which agent stopped and what it needs, and a tap opens the tab. The text is sent encrypted, straight from the computer, and the subscription isn't lost when the relay restarts.
- **Queue, diff comments and worktrees on the phone**: follow and pause the queue, add requests, comment on diff lines and ask for a PR's checks to be fixed.
- **Photos and files**: attach from the phone, or drop and paste on the browser's wide screen. The upload is encrypted and resumes where it left off if the connection drops.
- **App in English**: it follows the browser language, and *Settings > Language* pins one of the two.

**Orbit Server**
- **Request queue on the server**: agents keep working through the requests with your computer off. After a restart it comes back paused; `resume_queue_after_restart = true` makes it carry on by itself. A request that stopped midway stays visible and is never sent again on its own.
- The guide gained the steps to update an installed server and to go back to the previous version.

### Changed
- **Windows without a graphics card** (remote access, virtual machine): a keystroke appears in the same time as in PowerShell opened directly, instead of 160 to 290 ms later.
- **Orbit Server**: the `systemd` service sets `CLAUDE_CONFIG_DIR`, so Claude Code can save its responses, and it starts even without the Codex and Gemini folders.
- Opus 5.6 and Sonnet 5.6 are added to the price table used for cost estimates.

### Fixed

**Windows**
- The terminal no longer freezes for 0.2 to 0.4 s the first time an icon or emoji appears.
- Orbit notices when a tab's shell or agent exits.
- Updating portable Orbit works in a folder with an accented character in the path.
- Creating a note from the phone or through the API no longer answers "Path outside the vault".

**Git and editor**
- Staging hunks and lines works on files with CRLF, in Latin-1, and on new, deleted and renamed files.
- Commit messages keep lines that start with `#`, and changing the title during a rebase keeps the description.
- "Use my version" keeps your version during a rebase too, and you can choose the side that deleted the file.
- The editor keeps the blank lines at the end of the file, and the Git panel no longer stops refreshing on its own.

**Tabs and agents**
- Commands whose screen lives in the sidebar open the sidebar when it is collapsed.
- With a server tab in front, shortcuts no longer act on the local tab hidden behind it.
- A queued Orchestrator message runs in the project it was sent from.
- Text waiting for a new agent to open no longer answers the trust-this-folder question.
- After a `/clear` in Claude Code, Orbit reopens the new conversation.
- Without a graphics card, windows and menus with shadows no longer turn black, and single-stroke icons show up.

**Phone, relay and Orbit Server**
- Heavy terminal output no longer disappears or freezes the phone screen.
- A very large file, note or diff no longer drops the connection, and a note that arrived truncated can't be saved over the full one.
- A dead connection to the relay is detected and reestablished within a minute.
- Git, Files and Notes show the project you are in, and sent texts don't come back to the field.
- On Orbit Server, Enter reaches the agents, exited shells leave the list and sessions aren't lost when a folder is unavailable at startup.

### Security
- A permission request only has the allow button when the whole request can be seen, and a second click right after doesn't answer the next request.

## [0.84.0] - 2026-12-22

### Added
- **Local API and MCP server**: Claude Code, Claude Desktop and other programs on the computer can now operate Orbit: create, organize and close groups and terminals, run commands and receive output and exit code, type, wait for a command or agent to finish, open agents, read files, use Git, notes, search, the Orchestrator and the palette commands. It is off by default; turn it on in *Settings > Remote > Local API and MCP*, as read only or full control, and copy the Claude configuration from there. It only listens on the computer itself, requires a code that changes on every launch, rejects web pages, doesn't type passwords and masks the vault secrets. The `orbit mcp` command is the MCP server; scripts can use the HTTP API directly. Details in [docs/API.md](docs/API.md).

## [0.83.0] - 2026-12-22

### Added
- **Windows installer**: each release now includes `orbit-windows-x86_64-setup.exe`, which installs without asking for administrator rights, creates the Start menu shortcut and appears in Installed apps. Installed Orbit updates itself through the installer, silently; `orbit-windows-x86_64.exe` remains the portable version and updates as before. Settings are the same for both and remain after uninstalling.

### Fixed
- Windows: Orbit opens on machines without the "Visual C++ Redistributable", because the runtime is now inside the executable.

## [0.82.0] - 2026-12-22

### Added

- **Window opacity on Windows**: *Settings > Appearance > Transparency* now works on Windows, in the main window and in detached ones, and takes effect immediately, without restarting. On Windows the text also becomes translucent.

### Fixed

- **No more terminal stutters at the end of commands (Windows)**: state and costs are written off the UI thread, and the screen is only redrawn when `config.toml` or `themes/` change.

## [0.81.1] - 2026-12-20

### Fixed

- Linux: when Orbit is installed from a system package (`/usr/bin/orbit`) or its folder is not writable, the updater no longer downloads first; it copies `sudo dnf upgrade --refresh orbit` (if the dnf repo is present) or opens the release page, and a failed install no longer leaves the button stuck on "Restart to update". Detection is cached once per process and restricted to Linux so macOS is unaffected.

## [0.81.0] - 2026-12-20

### Added
- **Orbit Server (Phase 2b — remote tabs)**: the sessions of the server's projects appear in the sidebar and open as tabs on the desktop, with the same terminal (colors, cursor, keyboard): screen snapshot on open, input via `Input`, ordered output with `Ack`, automatic `Resize` when the server announces the capability, and resubscription on reconnect. The project's `+` opens a new shell on the server (`OpenShell`), *End on server* closes the session there (`close_session`). Writing and resizing go through the `SessionTransport` trait (local PTY or server); file links, the explorer and local block actions are disabled in remote tabs with a short notice.
- **Orbit Server (Phase 2a — desktop as client)**: Settings › Remote gains the *Servers* card: paste the link from `orbit-server pair` to pair the desktop with one or more servers at the same time. The desktop identity and the servers are stored in `servers.json` (0600, permissions tightened back if they are open); each server reconnects on its own and its projects appear in the sidebar with a cloud icon, the server name and status.
- **Orbit Server (`apps/orbit-server`, Phases 1a, 3 and 4)**: new headless Linux binary `orbit-server` that keeps terminals and agents (Claude Code, Codex, Antigravity, Gemini) running 24h, accessible via the encrypted `orbit-relay` without opening TCP ports; supports `run`, `pair` (Unicode QR + URL over a `0600` Unix socket), `devices`, `revoke`, `status` and `log`, refuses to run as root (`UID 0`), requires a `0600` identity, persists sessions/scrollbacks every 30s and on `SIGTERM`, serves the full v2 protocol + remote Files, Git and Notes, builds `aarch64` and `x86_64` binaries in CI, and includes the hardened unit `packaging/orbit-server.service`, an optional `Dockerfile` and an Oracle Cloud guide in `docs/SERVER.md`.
- **Orbit Server (Phase 1b — Remote protocol v2)**: bumps `PROTOCOL_VERSION` to `2` while keeping full backward compatibility with v1 clients; `Hello` now announces optional `capabilities` (`server`, `resize`, `open_shell`, `close_session`, `create_workspace`, `agent_permissions`, `access_log`), adds `Resize` (`20..=500` x `5..=200` with a `CSI 8;rows;cols t` broadcast to other clients), `OpenShell`/`SessionOpened`, `CloseSession`, `CreateWorkspace` (with `canonicalize` validation against `allowed_roots`), `AccessLog`/`AccessLogResult` and a `skip_permissions` option in `StartAgent`. Read-only guests are still blocked with `read_only`.
- **Orbit Server (Phase 1c — wide-screen PWA)**: on screens 900px and wider, Orbit Remote becomes a desktop layout with a projects/sessions sidebar, tabs and an interactive xterm.js terminal (colors, cursor, automatic `Resize` via the fit addon; files in `vendor/`, MIT); the close session, new project, agent permissions and access log buttons only appear when the host announces the capability; Alt+T/W/[/]/K shortcuts; optional local browser lock (PBKDF2 password or Passkey); service worker cache `v18`.

### Changed
- **Orbit Server (Phase 0b — `orbit-host::remote`)**: the pure remote protocol logic (`RemoteProtocolState`, `HostBackend`, `dispatch`/`dispatch_or_passthrough`, credit windows, input/prompt validation and isolation of read-only guests) was extracted from `app.rs` and `remote.rs` into `crates/orbit-host`, without Iced and without tokio.

## [0.80.0] - 2026-12-19

### Added
- **Notes, Orchestrator queue and Usage/Quotas in the mobile app**: new optional messages in the remote protocol (`list_notes`/`read_note`/`save_note` with vault path validation, `get_orchestrator_state`/`send_orchestrator_task` integrated with the Orchestrator message queue, and `get_agent_usage` exposing the 5h/7d quotas of Claude Code and Antigravity + cost totals); projects on the phone now mirror the 5 desktop tabs (`Sessions · Files · Git · Graph · Notes`) and navigation gains the `Usage` screen.
- **Full Git and branch graph in the mobile app**: new optional messages in the remote protocol (`git_status`, `git_diff`, `git_log`, `git_commit_files`, `git_stage`, `git_commit`, `git_sync`, `git_refs` and `git_checkout`) run in the background on the desktop with secret detection before commit; new `Git` tab inside each project on the phone with Changes (stage/unstage, line-by-line colored diff, commit with secret warning, Fetch/Pull/Push), History with an SVG branch graph like the desktop's, commit details and a Branches/Stashes/Tags panel with branch switching.
- **File explorer and viewer in the mobile app (mirroring Orbit desktop)**: new optional messages in the remote protocol (`list_dir`/`dir_listing` and `read_file`/`file_content`) with path validation through `canonicalize`, a 256 KiB limit and binary detection; new `Files` tab inside each project on the phone with folder navigation, breadcrumb, indication of files modified in Git, a code viewer with syntax highlighting in the desktop palette and a picker for Orbit's 6 accents in Settings.
- **Message queue in the Orchestrator**: lets you send new messages while the Orchestrator is running; each message joins the queue shown in the interface and is processed automatically at the end of the current run.

### Changed
- **New `orbit-host` crate (Orbit Server, Phase 0a)**: the life cycle of terminals and agents (opening a shell, a built-in or custom agent, writing, resizing, closing and collecting the output) moved out of `app.rs` into `SessionHost`, without Iced and without tokio, along with building each session's folder, shell, environment variables, resume arguments and initial size. No change for app users; it is the foundation of the future `orbit-server`.

### Fixed
- **Automatic update on Windows**: fixes the executable replacement by replacing `timeout` (which failed without a console) with a `ping` wait, normalizing paths with the verbatim prefix (`\\?\`), clearing `.old` before moving, checking write permission before closing the app, starting the updater via `ComSpec` with `CREATE_NO_WINDOW` and null stdio, and logging failures to `%TEMP%\orbit-update.log`.

## [0.79.0] - 2026-12-19

### Changed
- **Redesigned mobile remote app with new controls**: cleaner look with iOS-style grouped lists, selectable theme (Auto/Dark/Light) and an orbital ring on active sessions. New control features on the phone: quick computer switching and quick start (`+`) at the top, tab selector in the terminal header, terminal menu with a Blocks/Full screen toggle, font zoom (`A-/A+`), copy output and `Ctrl+C`, editable 1-tap quick snippets, multi-line long message editor, `Enter`/`y`/`n` keys, smart auto-scroll with a scroll-down button, preservation of typed text during live output and an update app button in Settings.

### Fixed
- **Automatic PWA update on iOS (web relay)**: `orbit-relay` now sends `Cache-Control: no-cache` for `sw.js`, `index.html` and the app scripts, the Service Worker (`v14`) uses network-first for app files with a cache-bypassing reload on `install`, and `app.js` checks for updates when returning to the foreground and reloads automatically on `controllerchange`.

## [0.78.0] - 2026-12-19

### Added
- **Antigravity (agy) usage like Claude's**: `agy` tabs open with Orbit's status line (`--settings`), which reads the JSON Antigravity passes to it. The status bar shows the 5-hour and weekly quota of the model group in use (Gemini, or Claude and GPT), or the cost for those who sign in with an API key, and the tokens with the context used. The "Costs and usage" screen gains the "Antigravity: quota" card and lists agy sessions. The user's status line in Antigravity still appears, and without it agy's default line stays on screen.
- **About screen in Settings**: new "About" section in Settings with the current version, platform, MIT license, a button to check for updates and project links (GitHub, Releases, Privacy policy and License).
- **dnf repository on GitHub Pages**: optional CI job (enabled by `DNF_REPO`) that signs the release RPM, generates signed metadata with `createrepo_c` and publishes to `cpracideli.github.io/orbit/rpm/` (`packaging/orbit.repo`) so you can install with `dnf install orbit`. The `.rpm` package now depends on `libwayland-client` instead of `wayland-devel`.

### Security
- **GPG signature on `SHA256SUMS` verified by the updater**: CI generates `SHA256SUMS` for all release files and signs it with the project's GPG key (`SHA256SUMS.asc`, fingerprint `ABAF67223F22E2EAF7543702F2D581D8563F8510`). The automatic updater now requires `SHA256SUMS` and `SHA256SUMS.asc`, validates the signature with the embedded public key and checks the hash before installing (failures delete the downloaded file).

### Changed
- **Faster CI**: Cargo cache saved only on `main`, cancellation of old runs and removal of the duplicate build on Windows.

### Fixed
- **Codex context** uses the window that Codex itself reports, instead of the estimate made for Claude.
- **Build without the `browser` feature**: removed a duplicate `#[allow(dead_code)]` on `WEBVIEW2_BROWSER_ARGS` that failed in Clippy.

## [0.77.0] - 2026-12-19

### Added
- **Ready for winget**: manifest for the `cpracideli.Orbit` package (portable type, `orbit` command), validated in CI on a clean Windows and sent to winget-pkgs on every new release once the first version is accepted. When Orbit runs from a winget folder, automatic update does not replace the executable: it copies `winget upgrade --id cpracideli.Orbit --exact` and says so in the status bar.
- **Public GPG key for releases** in `docs/release-key.asc` (fingerprint `ABAF67223F22E2EAF7543702F2D581D8563F8510`), to verify downloaded files.

### Changed
- **More faithful syntax colors in the editor and the Git area**: our own highlighting with the two-face languages (TypeScript, TSX, TOML, PowerShell, SCSS and others) and a Dark+ / Light+ style theme that takes string, number and comment colors from the Orbit theme. Variables, calls, types and modules that the grammar left uncolored (Rust, Python, Go...) get color based on their shape. Diffs (unified and side by side), file tree, blame and conflicts use the same colors.

## [0.76.0] - 2026-12-19

### Security
- **Language servers only start in trusted folders**: opening a file in a new folder no longer immediately starts rust-analyzer, typescript-language-server, pyright and the like, which run code from the project itself. The editor bar asks "Turn on code analysis in this folder?" with Trust and Not now; the trust is stored in `lsp_trusted_folders` in `config.toml` and applies to subfolders. The first time after updating, each folder asks once.

### Changed
- **Faster editor on large files**: checking whether the tab has changes no longer rebuilds the whole text on every keystroke, and search (`Ctrl+F`) uses the lines straight from the editor, with an allocation-free fast path for text without accents.

## [0.75.0] - 2026-12-19

### Added
- **Submodules, worktrees and pull requests in the Git area**: the sidebar shows submodules (with a label when they have not been downloaded, are on another commit or have a conflict, and "Download or update"), worktrees (open terminal, copy path, remove with confirmation) and open GitHub pull requests (via `gh` or the REST API), with open on GitHub, checkout and graph filter. PRs are read-only.

### Security
- **Automatic update checks the SHA-256**: Orbit computes the SHA-256 of the downloaded file and only installs it if it matches the hash GitHub publishes for the release file; if it does not match, it deletes the file and warns you. A release without that hash does not install itself: the notice takes you to the release page.

## [0.74.0] - 2026-12-19

### Added
- **File history and blame in the Git area**: in the file header (local changes, commit and file tree), one button opens the commits that touched that file and another shows who wrote each line; one click takes you to the commit in the history.
- **Favorite branches**: mark them from the branch menu; they sit in a starred section at the top of the sidebar and are saved in the repository's `.git/config`.
- **Single-branch graph**: "Show only this one in the graph" or only the favorites, with a button in the history header to show all of them again.
- **Drag a branch to merge or rebase**: drop a branch (local or remote) onto a local branch and choose between merge and rebase; if the target is not the current branch, Orbit checks it out first.
- **Reorder the interactive rebase by dragging**: each commit gets a handle to move it; the arrows still work.

### Fixed
- Side-by-side diff: when a long line wraps on only one side, the other side follows its height.

## [0.73.0] - 2026-12-19

### Added
- **Diff in the commit details in the Git area**: the Commit tab shows, after the message, the diff of each file one below the other; clicking the header collapses or opens the file. Very large commits show the first 60 files (or about 6 thousand lines) and tell you the rest is in Changes.
- **Commit file tree**: new tab with all repository files at that version, with the changed ones highlighted; clicking a file shows its contents at that version, with line numbers. Open folders and the selected file are kept when switching commits.
- **Side-by-side diff**: a button in the diff header switches between unified and side by side, in local changes, in the Changes tab and in the Commit tab; in local changes you can still pick lines to stage, unstage or discard.

### Changed
- The commit header is now shorter (SHA and parents on the same line) to leave more room for the diff.

### Fixed
- Agents installed through npm on Windows (Claude, Codex, Gemini) open without going through `cmd /C`: the status line in `--settings`, prompts with line breaks and file names with `&` or `%` no longer break the tab or turn into commands.

### Security
- `orbit://` addresses with a network folder (`\\server\folder`) are refused, so that a link on a page cannot make Windows connect to the server and hand over the NTLM hash.

## [0.72.0] - 2026-12-19

### Added
- **Editable conflict result in the Git area**: in the three-column conflict view, "Edit" opens the result in an editor, starting from the choice already made or from both versions together. The typed text counts as resolved and is what goes into the file; picking a side afterwards replaces the text with that choice.
- **The commit button explains what is missing**: when disabled, it turns gray with a border and says the reason below (stage files, write the summary or finish the rebase). The summary gets a character counter (warning above 50, danger above 72).

### Changed
- Git area: fetch is called "Fetch" in Portuguese too, every button in the top bar has a hover tooltip and the history box becomes "Filter by message, author or hash".
- Flow panel labels no longer in all caps.

### Fixed
- **The editor no longer overwrites changes made outside Orbit**: on save, if the file changed on disk (agent, Git or another editor), Orbit warns you and only writes on the second `Ctrl+S`. A tab with no changes of its own reloads the new file by itself.
- Orbit no longer closes when switching or opening tabs on machines without a graphics card (remote access, virtual machine): the software renderer was sorting invalid redraw regions and panicking.

## [0.71.0] - 2026-12-19

### Added
- **Claude costs and usage**: Orbit records the cost of each Claude Code session and shows, for those on a subscription (Pro, Max, Ultra), the percentage used of the 5-hour and weekly windows, with the time each one resets; for those using the Anthropic API, Microsoft Foundry, Bedrock or Vertex, it shows the cost of the tab, the day, 7 days and 30 days. The data is the same as `/usage`, read from the Claude Code status line (a status line of your own keeps showing up); without it, the cost is estimated from tokens using the price table. It lives in the status bar of the Claude tab and on the "Costs and usage" screen (palette or click on the bar), with session history, CSV export and clear. Settings > Agents > "Costs and usage" picks Automatic, Subscription or API and turns the reading off.

### Fixed
- Git area in English: the fetch button said "Search" and the reload button said "Update"; they are now "Fetch" and "Reload", next to "Pull" and "Push". In Portuguese the reload button is now called "Recarregar".

## [0.70.0] - 2026-12-18

### Added
- **Three-column conflicts in the Git area**: a conflicted file opens with my version, the result and their version side by side. Each conflict has "Use mine", "Use theirs", "Both" and "Theirs then mine", or everything at once; identical lines are summarized. "Save and mark resolved" writes the file and stages it, keeping CRLF line endings and the end of the file as they were.
- **Interactive rebase in the Git area**: in the details of a commit on the current branch, "Interactive rebase" opens the list of commits after it. Each one can be kept, have its message changed, be squashed into the previous one (with or without the message) or be removed, and the arrows change the order. The list warns you before starting when something does not add up, and the rebase only runs with a clean tree; conflicts land in the same Continue and Abort banner.

## [0.69.0] - 2026-12-18

### Added
- **Git area in the side menu, Fork style**: a new item in the activity bar opens Git in full screen. The sidebar shows local changes, all commits, branches in folders, remotes, tags and stashes, with a filter. The history has the colored branch graph, branch and tag labels, author, hash and date; the commit details have Commit and Changes tabs, with new branch, tag, cherry-pick, revert, reset and checkout actions. In local changes you can stage by file, by hunk or only the selected lines, discard, amend the last commit and write a summary and description. The top bar fetches, pulls (merge or rebase), pushes (forcing only with lease), stashes and creates a branch. Merge, rebase and cherry-pick with conflicts show a banner with Continue and Abort, and each file can keep your version or theirs. Double-clicking a branch checks it out. Anything that deletes or overwrites work asks for confirmation. Also in the palette: "Git area: history and branches".
### Fixed
- English interface: the token count in the status bar and the usage tooltip show up in English (12.4k, 3.1M), and the footer of the home screen says "commands".

## [0.68.0] - 2026-12-18

### Added
- **In-app update on Linux**: the updater picks the platform asset (AppImage or binary), validates the executable, swaps it in place and reopens Orbit. Without write permission, it tells you to download manually.

### Changed
- README with a new look and real screenshots of the app.

### Fixed
- Window icon on Linux: `application_id` and `StartupWMClass` in the `.desktop` file, so the system panel shows the Orbit icon.
- **Enter from the phone**: in Orbit Remote, the Enter of a message sent from the phone now submits in Claude Code and the other agents, instead of just breaking the line. The computer waits a moment between the text and the Enter, even when both arrive together over the network.
- **Terminal on the phone**: output now goes through a terminal emulator at the desktop width, so Claude Code and other agents look like they do on the PC (no stray "(B", no one spinner frame per line and no words stuck together). When you open the session, the desktop sends the current screen and the recent history.

## [0.67.0] - 2026-12-18

### Added
- **Run flow in the Agent Control model**: the flow panel of Claude tabs becomes a left-to-right tree (request, tools, subagents and answer) in cards colored by type, with the same tree on a timeline, step details, filters (Live, Errors), tool grouping, zoom, fit to screen and full screen.

### Changed
- Settings in cards: each group sits in a card with a sentence-case title; the side list gets icons and the open section is in the accent color; selectors and size buttons with background and border.
- Palette (`Ctrl+K`) without a search query is organized by section (Agents, Tabs and panels, Files and editor, Terminal, Notes and links, Settings and themes, System); its own icon per command, shortcuts as keys and the selected row in an accent color tint. With a query, the ranking does not change.

## [0.66.0] - 2026-12-17

### Added
- **New terminal and new agent from the phone**: the Orbit Remote Home always shows the project list, and the project screen gets "New terminal" and "New agent", opened in the project folder; the phone opens the new tab. Link guests still have no access.

### Changed
- Tabs with a type icon and the folder, with the shell dimmed beside it; bash prompt titles (`user@machine:~/dir`) become just the folder. The active tab gets a thin ring and an accent line.
- The focused split pane gets a visible accent border.
- The agent waiting notice becomes a card in the corner with "Open", instead of the yellow strip.
- The status bar says "1 running" and shows icons on Flow and AI; the sidebar highlights the open section.
- Fixed accents in Portuguese texts (Arvore, Memoria, "em execucao", update messages).

## [0.65.1] - 2026-12-17

### Changed
- Section labels no longer in all caps on every screen.
- "Ctrl K" appears only once: in the top bar search; the status bar only shows the shortcut in focus mode, when the search disappears.

## [0.65.0] - 2026-12-17

### Added
- **Environment variable profiles**: Settings > Agents > "Environment variables" creates named profiles (with a ready-made template for Microsoft Foundry in Claude Code). The active profile applies to every terminal, agent tab, orchestrator and block AI opened afterwards; quick switching via `Ctrl+K` > "Environment: ...". Values marked as secret stay out of `config.toml` (Credential Manager, secret-tool or a 0600 file) and appear masked.
- **Voice in agent tabs**: microphone in the status bar and `Ctrl+Shift+M`. In Claude Code, hold to dictate (turns on `/voice` the first time); in Codex, one click starts or ends the voice call; in Antigravity it uses F6/F5. Gemini has no voice.
- **Live flow in Claude tabs**: panel next to the terminal (`Ctrl+Shift+L`) with state, tools, errors, changed files and each step with its duration, read from the local transcript.
- **Terminals by project on the phone**: the Orbit Remote Home groups terminals by project, with a "By project / All" selector.

### Changed
- A single text scale (10 to 28 px in whole steps) on every screen, with a test that prevents sizes outside it.
- The home screen shows "Orbit" instead of the greeting with the system account name.

## [0.64.0] - 2026-12-16

### Added
- **Suggest command correction**: with the option turned on in Settings > Terminal > Command not found, after "command not found" (code 127) Orbit writes the most similar program at the next prompt (`gti status` becomes `git status`), without running it. Enter runs it, `Ctrl+U` erases it. Off by default; agent tabs are excluded.
- **Vim mode in the prompt composer**: with "Vim mode in the composer" turned on in Settings > Terminal, Esc in the composer (`Ctrl+Shift+I`) goes to normal mode, with `h j k l`, `w b e`, `0 ^ $`, `gg G`, `x X`, `dd dw db d$ d0`, `cw cc c$ C D`, `i a I A o O` and `p` (pastes from the clipboard). The hint line shows NORMAL or INSERT. Undo (`u`) and copy (`y`) were left out. Off by default.

## [0.63.0] - 2026-12-16

### Added
- **Blocks in SSH, docker and subshells**: `Ctrl+K` > "Turn on blocks in this shell" types one line that installs the OSC 133 markers in the running bash or zsh (SSH session, `docker exec`, `kubectl exec`, subshell), without writing any file on the other side. Remote fish and PowerShell get a notice.
- **Share a tab by link (read-only)**: with Orbit Remote connected, "Share this tab by link (read-only)" in the palette copies a single-use link, with the same end-to-end encryption. The guest sees only that tab, cannot type or see other tabs or agents, and loses access after 8 hours, when the tab closes or with "Stop sharing this tab".

## [0.62.0] - 2026-12-16

### Added
- **orbit:// addresses for launchers**: with Settings > Terminal > Window > "Open orbit:// addresses" turned on (off by default), Raycast, Alfred, PowerToys Run and Flow Launcher open Orbit with `orbit://open?path=FOLDER`, `orbit://new-tab?cwd=FOLDER&text=COMMAND` (the command is only typed, not run) and `orbit://palette`. A second run of `orbit` hands the address to the already open window through a token-protected local socket.
- **Font ligatures in the terminal**: Settings > Appearance > Fonts > Ligatures (off by default) draws `=>`, `<=` and `===` as a single glyph, without leaving the column grid. `!=`, `->` and `|>` still stay separate due to an Iced 0.13 limitation.

## [0.61.0] - 2026-12-16

### Added
- **Window opacity**: Settings > Appearance > Transparency > "Window opacity" (50% to 100%, `window_opacity` in `config.toml`, opaque by default) lets the desktop show through behind Orbit. Going from opaque to transparent requires a restart; on Linux it needs a compositor. Not yet available on Windows.
- **Bookmarked blocks**: the star in the block action bar bookmarks the block; in the palette, "Next bookmarked block" and "Previous bookmarked block" jump between them. The bookmark is saved with the block history.

## [0.60.0] - 2026-12-16

### Added
- **Context chips in the prompt**: with Settings > Terminal > "Prompt context" turned on (off by default), the shell folder and the Git branch appear on the right of the prompt line and disappear when the typed command gets close.
- **Theme from an image**: in Settings > Appearance > Background image > More options, "Create theme from these colors" (or the palette command "Create theme from an image...") generates a light or dark theme with the dominant and the most vivid color of the image, with text at AA contrast, saves it to `themes/` and applies it right away.

## [0.59.0] - 2026-12-16

### Added
- **Named layouts**: the palette gets "Save tabs as layout", which writes the workspace tabs with split panes and folders to `layouts.toml`; `Layout: <name>` reopens everything, running the `commands` of each pane or opening an `agent` (`claude`, `codex`, `gemini`, `agy`).
- **Hide secrets on screen**: with Settings > Terminal > Secrets turned on (off by default) or from the palette ("Hide or show secrets on screen"), tokens, passwords and credentials in URLs appear as dots in the terminal, in the command and in the output, using the same patterns as the Markdown masking. Copying a selection still copies the real value; a secret split across two lines is not recognized.

## [0.58.0] - 2026-12-16

### Added
- **Next command suggestion**: with Settings > Terminal > "Prompt suggestions" turned on (off by default), gray text after the cursor completes the latest command in the workspace history that starts with what was typed, or, with an empty prompt, suggests the command that usually comes after the last one; the right arrow accepts it. In fish only the empty-prompt suggestion appears.
- **Notebooks in Notes**: in reading mode, fenced shell blocks (`bash`, `sh`, `zsh`, `fish`, `console`, `powershell`, `cmd` and the like) become cells with **Run** and **Insert into prompt**; `{{like_this}}` variables open the snippet form and, in `console` blocks, only the lines with `$ `/`> ` are used.

## [0.57.0] - 2026-12-16

### Added
- **Ask AI for a command with #**: with Settings > Terminal > "AI in the prompt" turned on (off by default), typing `# what I want to do` at the prompt and pressing Enter erases the line and sends the request to the local AI CLI; the generated command comes back to the prompt so you can check it before running. `#!` and a lone `#` go on to the shell.
- **Open in VS Code or Cursor**: the palette opens the current folder in VS Code or Cursor, the file submenu (`Tab` in `Ctrl+K`) opens the file at the line and the footer of the Files panel opens the selected item in the first installed editor (`code`/`cursor` command or `vscode://`/`cursor://` address).

## [0.56.0] - 2026-12-16

### Added
- **Filter a block's output**: the funnel in the block bar (or `Ctrl+K` > "Filter block output") opens the output with live filtering (case-insensitive text by default, with Regex, Aa and Invert) and line numbers; `Enter` copies the matching lines and "Open in editor" takes the result to an unsaved buffer.
- **Blocks in fish**: fish gets the same integration as Bash, Zsh and PowerShell (folder, duration and exit code per block). The script loads after `config.fish`, so prompts such as starship and tide stay the same; fish 4's own OSC 133 marks do not produce duplicate blocks.

## [0.55.0] - 2026-12-16

### Added
- **Reopen closed tab**: `Ctrl+Shift+T` (or the palette, "Reopen closed tab") brings back the last closed tab or pane of the workspace, up to 20 kept in memory. The shell returns in the same folder with the previous screen and blocks, the agent tab resumes the same conversation and the pane comes back as a split of its original tab.
- **Terminal bell**: Settings > Notifications > "Terminal bell" with Ignore (default), Mark the tab and Mark and notify (`terminal_bell` in `config.toml`). The mark goes away when the tab is seen; the system notification fires once per tab until it is seen.

## [0.54.0] - 2026-12-15

### Added
- **Built-in browser on Linux**: WebKitGTK window with the same routing and pop-up policy as Windows (Microsoft login). The browser is now enabled by default (WebView2 on Windows, WebKitGTK on Linux); the `.deb`/`.rpm` packages depend on WebKitGTK 4.1 and GTK 3.

### Fixed
- **Agent status**: key echo, scroll, focus and resize no longer mark the agent as Running.
- **Orbit Remote (web)**: the terminal Enter is sent separately (`\r`), so commands typed on the phone are submitted in TUIs such as Claude Code.

## [0.53.0] - 2026-12-15

### Added
- **Essential mode**: new installs start with Notes, Docker and Azure DevOps hidden (out of the activity bar and the palette). Settings > Appearance > Panels has a switch for each one (`[panels]` in `config.toml`); the first run tells you where to turn them on. Old configs, without `[panels]`, keep showing all of them.

### Changed
- **Panels**: Azure DevOps uses the same header as Git, Docker and Processes; the side headers of the Orchestrator and the inspector follow Notes and Browser; empty states with icon and title of the same size.

## [0.52.0] - 2026-12-15

### Added
- **Agents**: in the Claude run graph, a subagent's details get "See the N steps", which opens its inner steps in the same graph (request, tool batches, answer), read from `<session>/subagents/agent-<id>.jsonl`; "Session" goes back to the conversation graph.

### Changed
- **Language**: core error messages (Git, Azure DevOps, `config.toml`, link rules, snippets, agents, notes, themes, language servers and Orchestrator) follow the interface language.

## [0.51.0] - 2026-12-15

### Added
- **First run**: without `config.toml` and `state.json`, Orbit opens a welcome card with the detected shell and agents, language, theme and the Claude defaults. Skip or Start writes `config.toml`; the palette reopens the guide.
- **Sessions**: close terminals and agents from the sidebar. Hovering shows the close button, the middle button closes and the right button opens a menu with "Close"; with a command or agent running, a confirmation appears.

## [0.50.0] - 2026-12-15

### Added
- **Notes**: "Obsidian" button in the note header opens the same note in Obsidian, in the vault where it lives (`obsidian://open`, with spaces and accents encoded).

### Fixed
- **Terminal (Windows)**: the tab title no longer flickers when the shell opens; OSC titles only appear after being stable for 400 ms and the ConPTY `.exe` path is ignored.

## [0.49.0] - 2026-12-15

### Added
- **Agents**: run graph of the Claude tab. Clicking the token counter in the status bar (or "Show agent execution graph" in the palette) opens a panel with the request, the parallel tool batches, the subagents and the answer, with state by color, duration, timeline and input and result details; it refreshes every second from the local Claude Code transcript.
- **Agents**: "Claude defaults" card in Settings > Agents (`[claude_defaults]` in `config.toml`): skip permissions, default model and advisor model for new and restored Claude tabs; the model chosen in the tab beats the default.

## [0.48.1] - 2026-12-15

### Fixed
- **Terminal**: the mouse wheel becomes a mouse event in TUIs that request the mouse (e.g., agent CLIs), scrolling the conversation instead of the terminal history.
- **Remote access**: the relay client connects over `wss://` (rustls with webpki roots, no OpenSSL); before, `https://` relays stayed in error with "TLS support not compiled in".

## [0.48.0] - 2026-12-15

### Added
- **Agents**: detection of `claude`, `codex`, `gemini` and `agy` also in the usual install folders (`~/.local/bin`, `~/.claude/local`, npm global prefix, nvm with the newest version first, Bun, Volta, pnpm, `%APPDATA%\npm`), to find the agent when Orbit is opened from the system menu on Linux; the agent folder is added to the session `PATH` so the CLI finds the `node` installed alongside it.

### Fixed
- **Agents**: the waiting-for-reply notification is sent only once, without repeating when a new session opens.

## [0.47.0] - 2026-12-15

### Added
- **Built-in browser (Windows)**: web page pop-ups (`window.open`, `target=_blank`) open in the WebView2 pop-up window in the same session, which makes it possible to complete corporate Microsoft logins; WebView2 starts with SSO from the Windows primary account. Non-web schemes (`mailto:`, `ms-teams://`) are still refused.
- **Orbit Remote (mobile web)**: pairing QR code read with jsQR, working on iPhone Safari, and an option to take a photo of the QR code.

## [0.46.0] - 2026-12-14

### Added
- **Language (i18n)**: English translation of link messages (opening and errors), embedded browser (states and missing WebView2 notice), remote access (connection states and read/write errors), system notifications, the warning when closing with active work (`CloseGuard`), terminal blocks (actions, password/confirmation requests, "Show N more lines" and "running") and Git Blame relative times in the editor.
- **Language (i18n)**: completion of the English translation of the interface with standalone windows and floating panel, the warning when pasting multiple lines (`PasteGuard`), snippets window, automatic update states and errors, the "fix with agent" request, exported Markdown block caption, greeting and relative times on the home screen and palette context state (`Ctrl+K`).

## [0.45.0] - 2026-12-14

### Added
- **Language (i18n)**: English translation of the main window notices (copy, terminal, updates, saved/exported themes, Git Blame and `origin` remote), the project links modal (remote suggestions and Azure DevOps fields), the built-in browser panel (WebView2), the new note template and the open/save file dialog titles.
- **Language (i18n)**: complete English translation of the Git panel (diff groups and scopes, empty list texts, commit/branch/worktree/discard operation notices, branch and worktree tabs, commit box, possible secrets alert, review actions, diff texts, path filter and collapsing of tests/generated files).

## [0.44.0] - 2026-12-14

### Added
- **Language (i18n)**: English translation of the agent screens (agent views, inbox of requests and actions, model and effort selector and missing-agent-in-PATH notice), the orchestrator (subtask states, levels, plan status, Advisor mode points and roles, effort labels and plan screens) and the terminal AI (interface texts and prompts sent to the agent to answer in the chosen language).
- **Language (i18n)**: English translation of the editor (errors when opening and saving, find and replace bar, replacement count and file picker), quick file open (`Ctrl+P`), global search (`Ctrl+Shift+F`), command history (`Ctrl+R`, including relative times), previews (JSON/CSV/SVG files, image viewer, PDF and link preview), local commands with `!` (state labels and context block) and main window notices (compacted lines, copy as Markdown and file not found).

## [0.43.0] - 2026-12-13

### Added
- **Language (i18n)**: English translation of the file explorer, processes (termination labels and kill confirmation), Docker (states, start/stop/restart actions, notices, container count and logs), Azure DevOps (credential screens, state groups and sprint range with months in English) and notes (notices, errors, tag renaming and panel screens) panels, plus test coverage for qualified `crate::i18n::tr` calls.
- **Git**: collapsing of test files (`*_test.*`, `*.test.*`, `*.spec.*`, `tests/`) and generated files (lockfiles and `*.snap`) under an expandable "Tests and generated (N)" row in the Git panel, keeping code at the top of each group, with the preference persisted in `config.toml` (`git_collapse_generated`, on by default) and a path filter that also finds collapsed files.

## [0.42.0] - 2026-12-13

### Added
- **Language (i18n)**: English translation of the main window (activity bar, sidebar, status bar, top bar, panel header, scrollback search, suspicious link and unsaved changes dialogs, empty state, tool tabs and theme texts) and the command palette (`Ctrl+K`, including groups, file actions, open agent/file/theme and keyboard hints); the palette rebuilds the list when the language changes and keeps the Portuguese titles as keywords for bilingual search.
- **Editor / Notes**: pasting an `http://`/`https://` URL with `Ctrl+V` over a single-line selection in `.md`/`.markdown` files or in the notes editor creates `[text](url)` with brackets and parentheses escaped, undoable with a single `Ctrl+Z` (`Ctrl+Shift+V` pastes plain text; non-Markdown files and selections that are already a URL are unchanged).

## [0.41.0] - 2026-12-13

### Added
- **Git**: scope selector at the top of the Git panel diff to switch between Changes, Staged (`git diff --cached`), Uncommitted (`git diff HEAD` + untracked) and Against `<branch>` (`git diff <base>...HEAD`, resolving bases via `origin/HEAD`, `main`, `master` and `develop`, with a selector when there is more than one); read-only scopes hide Approve and Discard.
- **Notes (Obsidian)**: rename a tag in all vault notes (via the tag filter or the `Ctrl+K` palette), updating `#tag` and `tags:` in the frontmatter including `#tag/x` hierarchies without touching code blocks, with a count preview, atomic writes and reindexing.
- **Notes (Obsidian)**: default template for new notes in Settings > Notes (any `.md` in the vault with `{{date}}`, `{{time}}` and `{{title}}` substitution).
- **Language (i18n)**: initial support for the interface language (`language = "system" | "pt" | "en"` in `config.toml`), automatic detection of the system locale, live selector in Settings > Appearance and complete English translation of the Settings screen.
- **Themes / Accessibility**: WCAG AA contrast (>= 4.5:1) in all built-in themes (migrating unedited seeded themes), temporary theme comparison by holding `Alt` or the Compare button in Settings (without saving or overwriting the draft) and `Tab`/`Shift+Tab` navigation between fields in Settings, snippets and Project Links.
- **Tabs and Splits**: recent tab switcher with `Ctrl+Tab` (a quick tap returns to the previous tab; holding 150 ms opens a list in order of use with agent state), split resizing from the keyboard (`Ctrl+Shift+arrows` in 5% steps, `Home`/`End` for minimum/maximum) and inline tab renaming with `F2` (persisted in `state.json`).
- **Agents**: the `!cmd` command in the agent session composer runs locally in the workspace shell without going to the model, showing the output in a card above the composer and including it as context in the next message (`\!` sends a literal `!`).
- **Terminal / Notifications**: detection of password or confirmation requests (`sudo`, `ssh`, passphrase, `(yes/no)`, `[Y/n]`, `Username for`, `gh auth login`), marking the block as waiting for input, lighting the attention indicator on the tab, adding the session to the inbox and firing a native notification when out of focus.
- **Palette (`Ctrl+K`)**: fuzzy search of workspace files (`@` filters files only) and a filterable actions submenu with `Tab` (open in editor, copy relative/absolute path, reveal in explorer, insert `@path` into the agent composer and open the diff in the Git panel when changed).
- **Editor**: vector SVG preview in the native editor (switching between XML and a drawing read from the live buffer, with stepped zoom, Fit, 100%, light/dark background with adapted `currentColor`, 2 MB limit and a notice for invalid XML).

## [0.40.0] - 2026-12-13

### Added
- **Editor**: find and replace in the search bar (`Ctrl+F`) with a collapsible replace row, "Replace" (current occurrence, moving to the next) and "Replace all" actions with a count, case sensitivity and single-step undo with `Ctrl+Z` (as long as nothing is edited afterwards).
- **Editor / Git**: on-demand Git Blame via the palette (`Ctrl+K` > "Toggle Git Blame", off by default), running `git blame --line-porcelain` in its own thread with a cache by path + mtime and discarding of old generations; shows author, relative date, short hash and commit summary of the cursor line in the editor header (click copies the full hash), shows "Uncommitted" for lines without a commit yet and does not clutter files outside a Git repository.

## [0.39.0] - 2026-12-13

### Added
- **Terminal**: keyboard quick select (`Ctrl+Shift+Space`, remappable in Settings > Shortcuts), overlaying short 1 to 2 letter labels on git hashes, `path:line` paths, URLs, IPs, GUIDs and work items (`#1234` / `AB#1234`) visible on screen; typing the label copies the target to the clipboard, `Shift+label` pastes it straight into the prompt and `Esc` cancels.
- **Git**: secret alert on staged lines (`git diff --cached`) before committing in the Git panel (`orbit-core::secrets` shared with block masking), covering Azure DevOps PATs (52/84 chars), `gh*_`/`sk-`/`AIza` tokens, `Bearer`, `password=` and credentials in URLs; clean commits go straight through, while suspicious ones show an inline notice with `file:line` and an already masked snippet (clickable to open the staged diff) and the "Review" and "Commit anyway" actions.

## [0.38.0] - 2026-12-13

### Added
- **Terminal**: dragging and dropping files from the operating system onto the window, or from Orbit's file explorer onto any terminal pane (including detached windows and the floating panel), types the quoted paths at the prompt, separated by spaces and without sending Enter, respecting bracketed paste and the escaping rules of the tab's shell (PowerShell with doubled single/typographic quotes, cmd with double quotes, bash/zsh/sh/fish with single quotes or ANSI-C `$'...'` for control characters, and automatic `C:\...` -> `/mnt/c/...` and `\\wsl$\<distro>\...` conversion in WSL).
- **Windows / Shell**: automatic discovery of PowerShell 7 installed via Microsoft Store/MSIX (`%LOCALAPPDATA%\Microsoft\WindowsApps\pwsh.exe` and `Microsoft.PowerShell*` packages), `%ProgramFiles%\PowerShell\*` and the registry's `App Paths` keys in addition to `PATH`, validating the binary, deduplicating by canonical path and preferring PowerShell 7 over Windows PowerShell 5.1 as the default shell and in the `pwsh.exe` preset in Settings.

## [0.37.0] - 2026-12-13

### Added
- **Terminal**: sticky block header while scrolling (Sticky Command Header), keeping a thin strip at the top of the terminal with the truncated command, duration/exit code and block actions on hover while long output is scrolled; clicking the strip scrolls back to the start of the block, and the strip disappears when the real header comes back into view or in alt-screen; configurable in Settings > Terminal > Scrolling ("Sticky block header while scrolling", on by default).
- **Terminal / Notifications**: support for native notifications triggered by programs in the terminal via `OSC 9` (`ESC]9;msg`) and `OSC 777;notify` (`ESC]777;notify;title;body`), delivered only when the tab is not focused/in view, with the tab name, with control character sanitization, a 512-byte payload limit, 5 s deduplication for the same text and a minimum interval of 1 s per session.

## [0.36.0] - 2026-12-13

### Added
- **Terminal**: support for the Kitty keyboard protocol (`CSI u`), encoding modified keys (`Shift+Enter`, `Ctrl+Enter`, `Ctrl+I` distinct from `Tab`, `Ctrl+Backspace`, etc.) when the program requests `DISAMBIGUATE_ESC_CODES` or `REPORT_ALL_KEYS_AS_ESC`, without interfering with AltGr/ABNT2 or dead keys; configurable in Settings > Terminal > Keyboard ("Kitty keyboard protocol", on by default).
- **Terminal**: support for explicit hyperlinks via OSC 8 (`ESC ]8;;URI`), with a subtle underline, a tooltip showing the real URI on hover, opening with `Ctrl+click` and a quick preview (Peek) with `Shift+click`; links with misleading text (`SuspiciousLink::MisleadingText`), a suspicious host or a non-http scheme ask for confirmation, and `file://` links open in the native editor only for existing files inside the active workspace.

## [0.35.0] - 2026-12-13

### Added
- **Terminal**: protection when pasting multiline commands or text with escapes (`PasteGuard`), with a truncated preview, line count and the options Paste (`Enter`), Paste as one line and Cancel (`Esc`); configurable in Settings > Terminal ("Confirm when pasting multiple lines": Without bracketed paste, Always or Never), plus escape/control sanitization in `encode_paste`.
- **Terminal**: confirmation when closing a tab, pane (`Ctrl+W`, button or middle click) or the window while there is a live agent or a running command (`CloseGuard`), listing the affected titles with Close anyway (`Enter`) or Cancel (`Esc`); configurable in Settings > Terminal > Window ("Confirm on close": Active agent or command, Multiple tabs or Never).

## [0.34.0] - 2026-12-13

### Added
- **Notes (Obsidian)**: vault view as an expandable folder structure (explorer style), linking and quick filtering of multiple vaults right in the sidebar, and optional mapping of vaults per project/workspace to feed the Orchestrator, CLI agents (`ORBIT_PROJECT_VAULTS`, `--add-dir` and `--append-system-prompt` in Claude), Block AI and "Fix with agent".
- **Terminal**: clicking on the active prompt (via OSC 133) moves the shell cursor to the clicked position, with guards for the alternate screen, scrollback, a running command and mouse mode.
- **Project**: dedicated privacy policy published in `PRIVACY.md` (coverage required by Winget and SignPath).

## [0.33.0] - 2026-12-13

### Added
- **Azure DevOps**: "Azure DevOps: sprint items" panel in the palette (`Ctrl+K`) with the current iteration's work items grouped by state, filtering by title/#id/person/state and opening in the browser; PAT saved in the Windows Credential Manager (or read from `AZURE_DEVOPS_EXT_PAT` outside Windows).
- **Editor**: read-only PDF preview in editor tabs, with on-demand page rendering on a separate thread (pure Rust via `hayro`) and zoom controls.
- **Linux**: `.AppImage` package generated in the release, in addition to the `.deb` and `.rpm` packages.
- **Project**: code signing policy (SignPath Foundation) and privacy policy added to the README.

## [0.32.0] - 2026-12-13

### Added
- **Orchestrator**: Advisor mode (cheap executor and advisor at 3 points), advisor node in the graph and usage per role.
- **Palette**: snippets with variables run from the palette; floating panel over the layout.
- **Settings**: visual shortcut editor; optional vertical tab bar.
- **Remote**: rename paired devices and saved computers.
- **Browser** inside Orbit.

## [0.31.1] - 2026-12-12

### Added
- **Linux**: `.deb` and `.rpm` packages in the release, with a menu shortcut and icon.

### Fixed
- **Linux**: the binary was compiled on a recent base and required glibc 2.43; it now runs on glibc 2.35 or later (current Fedora, Debian and Ubuntu).

## [0.31.0] - 2026-12-12

### Added
- **Agents**: model and effort per tab, model selector with search, agents side by side in a grid, active agent icon, attention inbox, custom CLI agents, Claude Code and Codex token usage.
- **Orchestrator**: stop and rerun a graph step.
- **Terminal**: images via the Kitty graphics protocol, configurable cursor, focus follows mouse (optional), restore tabs on reopen, compacted scrollback, move a tab to another window, quick link preview (Shift+click).
- **Editor**: Markdown, JSON and CSV preview; image viewer.
- **Search**: accent-insensitive and ranked by relevance, search in Settings, Ctrl+R across closed tabs.
- **Connections**: saved SSH connections in the palette and in Settings, Docker panel, safety number in Orbit Remote, automatic reconnection on mobile.
- **Project**: LICENSE file (MIT); studies on code signing and AA contrast.

## [0.30.0] - 2026-12-12

### Added
- **Global search (Duet)**: Ctrl+Shift+F searches files (name and content, respecting .gitignore), vault notes and command blocks, with grouped results.
- **Searchable command history**: Ctrl+R.

## [0.29.0] - 2026-12-12

### Added
- **Git panel (Duet)**: status and diff, stage and unstage, commit with Ctrl+Enter, Branches tab (switch, create, worktrees) and open a terminal in the worktree.
- **Diff reviewer**: approve or discard per file, with a second click to discard.
- **Agent in an isolated worktree**: "Isolate in a worktree" option (W key) in the agent launcher.
- **Resume agent session**: Claude Code tabs reopen with `--resume` when the transcript exists.
- **Focus mode and zoom of the focused pane (Muse)**.
- **Confirmation before opening a suspicious or non-http link**.
- **Keep Windows awake**: while an agent is working or a command has been running for 10 s or more, Orbit prevents idle sleep (the screen may still turn off). Option in Settings > Terminal > Power: when plugged in (default), always or never; subtle icon in the status bar when active. No effect outside Windows.

### Changed
- Input broadcast no longer sends to agent panes.

## [0.28.0] - 2026-12-12

### Added
- **Native notification (slice 44)**: Orbit notifies you through the system when a long command finishes and when an agent is waiting or exits.
- **Broadcast input to the tab's panes (Muse)**: what you type can be sent to all of the tab's panes at once.

### Fixed
- **Token in a URL without a colon**: when copying a block as Markdown, `https://TOKEN@host` also has its token masked.

## [0.27.1] - 2026-12-12

### Fixed
- **Azure DevOps PAT masked in URLs (slice 43)**: when copying a block as Markdown, the token is still masked when it appears inside a URL (`https://user:PAT@dev.azure.com/...` or `https://dev.azure.com/org/PAT`), because `@` and `/` now count as token boundaries. URL credentials now also cover `http`/`https`, without altering `host:port` addresses.
- **84-character PAT (slice 42)**: secret masking recognizes the new Azure DevOps PAT format (52 or 84 characters) and requires an uppercase letter, a lowercase letter and a digit to reduce false positives.

## [0.27.0] - 2026-12-12

### Added
- **Copy block as Markdown (slice 40)**: the block menu and the palette actions (with and without masking) copy the command and output as a valid `console` block, with cwd, duration and exit code in the caption, ready to paste into Azure DevOps or Teams. Before copying, common secrets are masked: Azure DevOps PAT, `ghp_`/`sk-`/`AIza` tokens, `Bearer`, `password=` and URL credentials. `Ctrl+Shift+C` copies the focused block when there is no selection.
- **`Ctrl+Shift+P` shortcut for the processes panel (slice 41)**: the Processes panel opens directly from the keyboard, and the shortcut appears in the Ctrl+K palette next to the command.

## [0.26.0] - 2026-12-12

### Added
- **Download and install the new version (slice 38)**: when there is a newer release, the status bar notice gains an accent button that downloads the `orbit-windows-x86_64.exe` asset with progress, validates size and PE header and swaps the executable via a detached `.cmd` script, with a subtle progress and failure notice. Installation does not interrupt the running app prematurely and restores the old executable if something goes wrong.

### Fixed
- **Update script waits for the exe to unlock (slice 39)**: the swap `.cmd` no longer looks for the PID in `tasklist` and instead waits for the executable to release its write lock before renaming it to `.old`, with no risk of matching digits from other processes. It keeps the limit of 60 attempts of 1 s; if the exe is not released, it relaunches the current version without updating.

## [0.25.0] - 2026-12-12

### Added
- **New version notice and update check (slice 37)**: on launch, the app queries the GitHub Releases API on its own thread (short timeout, without freezing the UI) and, when there is a newer version, shows a subtle text notice in the accent color in the status bar; clicking it opens the release page in the browser. The "Check for updates" command, in the Ctrl+K palette, runs the same check on demand and shows the result for a few seconds. No automatic download or installation in this version; it can be turned off with `ORBIT_NO_UPDATE_CHECK`.
- **Command progress via OSC 9;4 (slice 36)**: the terminal interprets the progress sequence emitted by winget, cargo, Claude Code and scripts (normal, error, indeterminate and paused states, with optional percentage) and draws a thin 2px line under the tab and at the bottom of the running block, without changing the layout.

## [0.24.0] - 2026-12-12

### Added
- **Automatically reload config.toml and themes (slice 34)**: the app watches the configuration file and themes on disk and reapplies changes without restarting; an invalid TOML does not crash the app and keeps the previous configuration, with a subtle notice in the footer.

### Fixed
- **Misaligned blocks after `clear` (slice 35)**: when the shell erases the scrollback (`ESC[3J`) or the history shrinks, existing blocks cleanly lose their grid anchors (the output already captured remains) and subsequent blocks start out aligned. The alternate screen of pagers and editors (`less`, `vim`, `htop`) is no longer mistaken for a `clear`.

## [0.23.0] - 2026-12-11

### Added
- **Processes panel in the Ctrl+K palette (slice 32)**: the "Processes" command shows the process tree of each PTY (PID, name, CPU, RSS memory, time and source tab) with search and sorting by CPU/memory; collection runs on its own thread only while the panel is open; "End" sends Ctrl+C and, after 3 s, offers Kill with confirmation.
- **Save terminal output to a file (slice 33)**: the "Save output to file..." command in the Ctrl+K palette writes scrollback + screen as plain text via the native dialog, writing off the UI thread and showing a subtle notice on error.

## [0.22.0] - 2026-12-11

### Added
- **File autocomplete with @ in the composer (slice 30)**: typing `@` in the prompt composer opens a list with up to 6 workspace paths; Up/Down navigate (with wrap), Enter/Tab insert `@path ` and Esc closes only the list. Synchronous collection with limits of 5000 entries and 200 files.
- **Paste image and persistent draft in the composer (slice 31)**: Ctrl+V/Shift+Insert with an image on the clipboard writes a uniquely named PNG to `temp_dir` and inserts its quoted absolute path; the draft is now saved to `<config>/drafts/<id>.txt` (atomic write) and removed on send or when emptied.

### Fixed
- Dark vertical stripe on the right edge of the composer's suggestion list: the list card's shadow was removed and the list once again aligns with the editor card.
## [0.21.0] - 2026-12-11

### Added
- **New tab/split inherits the current folder (slice 29)**: when opening a tab or split, the shell starts in the active session's live directory (OSC 7), falling back to the process cwd on Linux when the shell has not yet emitted the mark. Two new options in Settings > Terminal: "New tab inherits the current folder" and "New split inherits the current folder", both on by default.
- **Multiline prompt composer (slice 28)**: Ctrl+Shift+I opens a multiline overlay anchored to the terminal pane; Ctrl+Enter sends the whole text as a bracketed paste followed by Enter, in a single submission. Esc closes it, keeping the draft per session.

## [0.20.0] - 2026-12-11

### Added
- **Open terminal output/selection in the editor (slice 27)**: the Ctrl+K palette gains "Open output in editor" and "Open selection in editor", which create a virtual buffer in the native editor titled "Output — <command>", with no file on disk, the language inferred from the content and clickable `path:line` links/URLs. Ctrl+S opens the native dialog to save.
- **LSP diagnostics in the editor (slice 26)**: compact diagnostic underlines via an overlay on the editor canvas, error and warning color tokens with no backgrounds, and an "N problems" counter in the header that opens the list and jumps to the line on click. One `LspManager` per workspace with a 500 ms tick and document closing on shutdown.

## [0.19.0] - 2026-12-11

### Added
- **LSP client core in the editor (slice 25)**: `crates/orbit-core/lsp.rs` implements a lightweight LSP client over JSON-RPC on stdio, with no new dependencies. `initialize`/`initialized` handshake, `didOpen`/`didChange` with a 300 ms debounce and `didClose`, receiving `publishDiagnostics` and keeping diagnostics per URI in memory. Each language (`rust-analyzer`, `typescript-language-server`, `pyright`/`pylsp`, `gopls`) has its own server, started on demand when the first file of that language is opened and reused across files, with `shutdown`+`exit` on close. Server requests (`workspace/configuration` and others) are answered. Without an LSP server installed, the editor behaves as before.
- **Orchestrator graph in mobile Orbit Remote (slice 24)**: the remote view gains the orchestrator -> subtasks -> runs graph with live status, model/provider, duration and a node inspection panel.

## [0.18.1] - 2026-12-11

### Fixed
- **Project tasks with colons (slice 22)**: `package.json` scripts with `:` and scope (`test:unit`, `db:migrate`, `@app/build`) show up in the palette again, with a dedicated validation rule for npm that still rejects spaces, `;`, `$` and backticks. The command run follows the lockfile's package manager (`npm run`/`yarn`).
- **Search by source in the palette (slice 23)**: when the Ctrl+K query contains the exact label of a task source (`npm`, `make`, `just`, `cargo`, case-insensitive), the Tasks group shows only the tasks from that source. Actions, files and agents are not affected; without a source token the previous behavior remains.

## [0.18.0] - 2026-12-11

### Added
- **Project tasks in the Ctrl+K palette (slice 20)**: the palette gains the "Tasks" group with the active project's runnable scripts discovered in `package.json` (npm), `Cargo.toml` (cargo), `Makefile` and `justfile`. Each task shows its source and full command and runs in the active shell, opening a new shell tab when the focused pane is not a shell.

### Fixed
- **Project tasks in the palette, hardening (slice 21)**: `package.json` script names go through the same identifier validation used for Makefile/justfile, discarding invalid names instead of injecting them into the command. Tasks with the same name in different sources (e.g. `build` in npm and in make) can be told apart in search through keywords containing the source label and the full command. The decision to open a new tab was extracted into `needs_new_shell_tab`, covered by tests.


## [0.17.0] - 2026-12-11

### Added
- **Settings, "System" theme (slice 19)**: the third theme thumbnail is no longer a placeholder and now follows the operating system's light/dark theme. The `system` mode is persisted in the same `theme` field of `config.toml` and resolved live: light maps to `orbit-light`, dark to `orbit-dark`. Detection on Windows via the `AppsUseLightTheme` registry value and on Linux via the portal/gsettings, with a safe fallback to dark on any failure or in an environment without a desktop. While System mode is active, detection runs periodically outside the `update` cycle. The state label shows "System: <tema>" when the mode is active.

## [0.16.0] - 2026-12-11

### Added
- **Terminal scrollback search (slice 18)**: `Ctrl+F` opens a subtle search bar over the terminal grid (below the pane tabs), searching the session's entire scrollback with all matches highlighted (the current one in a nearly opaque accent, the others on a subtle neutral background), a `3/17` counter, Enter/Shift+Enter navigating and scrolling to the line (expanding collapsed blocks in block mode) and Esc restoring the original scroll position. Search is lightweight enough for 5 thousand lines in under 100 ms. On alternate screens (vim, less) search opens with `Ctrl+Shift+F`.

### Fixed
- **Orchestrator, waterfall (slice 17)**: waterfall timeline drawn in its own widget, with vertical scrolling and a fixed 16 px pitch.

## [0.15.0] - 2026-12-11

### Added
- **Orchestrator, Manual mode (slice 15)**: profile per task tier (light/standard/heavy) persisted in `orchestrator_manual_profile`, with a per-subtask override in a review phase before running; resolution is override > profile > default. The header counter now counts only completed steps.
- **Orchestrator, navigable graph (slice 16)**: zoom, pan and fit in the Orchestrator graph with a "Center" button; waterfall timeline with proportional bars and label columns; short model label on the node (no parentheses or date suffix); "Restore default" button with button styling.

## [0.14.0] - 2026-12-11

### Added
- **AUTO mode, subtask execution (slice 13b, part 2)**: the "Plan and run" engine dispatches headless subtasks with dependencies and parallelism of up to 3, isolates them in a git worktree when the subtask changes code, consolidates the result and shows the §4.7 graph in the Orchestrator tab (196x60 nodes, Bézier edges, 300px inspector with status, provider, model, tier, duration, reason and last output, with Stop/Rerun).
- **Persisted, reopenable run history (slice 13c)**: each Orchestrator run is written to disk (pruning the oldest, limit of 100) and the "Runs" sidebar lists the history, allowing you to reopen the graph and rerun. Writing happens on a separate thread, without blocking the interface.

## [0.13.0] - 2026-12-11

### Added
- **Model orchestrator (slice 13)**: registration and detection of providers on the PATH (Claude, OpenAI/Codex, Gemini, Antigravity), active provider selector on the Orchestrator screen and `orchestrator_provider` preference persisted in `config.toml`.
- **AUTO mode, planning core (slice 13b, part 1)**: Light/Standard/Heavy tiers with model and effort mapping per provider, headless command assembly without execution, JSON planning prompt and parser with validation of ids, dependencies and cycles.

## [0.12.0] - 2026-12-11

### Added
- **Web remote control (minimalist v2)**: new remote frontend with code pairing (250x250 viewfinder and camera fallback), home screen with a "Needs you" block and a terminal with 44px keys and a 52px composer; dark/light tokens and safe areas.
- **Settings › Appearance (minimalist v2)**: Comfortable/Compact density segmented control with immediate effect on blocks, explorer and lists, and a "Block actions always visible" toggle; preferences persisted in `config.toml` with backward compatibility.

## [0.11.0] - 2026-12-11

### Added
- **Settings › Appearance (minimalist v2)**: 220px vertical column navigation with the current item on a `sel` background and the others in secondary text, a hairline separating nav and body, sections in rows, 112x72 theme thumbnails with a ring on the active theme, accent circles, font selection and size stepper in the new style.
- **Editor (minimalist v2)**: breadcrumb with chevrons, gutter in a subtle tone with current line highlight and `Ln X, Col Y` indicator.

## [0.10.0] - 2026-12-11

### Added
- **File explorer (minimalist v2)**: 244px panel with no background of its own and no "FILES" header; tree with fixed 28 row height, 16 indentation and 24x24 actions visible only on hover. Git status becomes a 5px dot per file, and create/rename happens inline, without a card.
- **"Show less" in expanded blocks**: label with an up chevron below the last line of expanded long output, collapsing the block on click, with the same style as "Show more".

## [0.9.0] - 2026-12-11

### Added
- **Ctrl K command palette (minimalist v2)**: 56px search field with an `Esc` indicator, 40px rows, shortcuts shown as text, footer with hints and theme preview on hover. Opens as a layer over the interface, without pills or counters.

### Fixed
- **Pager in block mode**: programs that switch to the alternate screen (pager, `less`, `git log`) now take over the raw terminal instead of turning into a giant gray block with `...skipping N line`. Block markers are ignored during the alternate screen and the raw grid is rendered until the return to blocks.
- `LESSCHARSET=utf-8` applied when the locale does not announce UTF-8, and `PAGER`/`GIT_PAGER=cat` when there is no `less` on the PATH, without overwriting what the user has already set.

## [0.8.0] - 2026-12-10

### Changed
- **New Orbit logo**: planet with a chevron and orbital ring, vectorized from the approved artwork and drawn in the theme color (title bar and welcome screen, dark and light themes). Also exported as `assets/icons/orbit-logo.svg` with `currentColor`.

## [0.7.0] - 2026-12-10

### Changed
- **Minimalist layout v2 (slices 3 and 5)**:
  - Activity bar and status bar in the minimalist style: 36x36 buttons with the active state in `sel`, status as text without backgrounds and the agent only when there is a count.
  - Welcome screen in rows: 520px column with the brand ring, time-of-day greeting, "Start" with keyboard focus (arrows + Enter) and "Recent" with `~/...` path and relative age.

### Added
- `last_opened_at` per workspace in the persisted state (orders the welcome screen's recents).

## [0.6.0] - 2026-12-10

### Changed
- **Minimalist layout v2 (slices 1 and 2)**:
  - New theme tokens (graphite, one accent) and an undecorated window with its own 40px title bar and integrated tabs.
  - Terminal blocks without boxes: gutter, subtle meta (command, folder, duration; errors with `exit N` and a side stripe), long output collapsed with "Show N more lines".
  - Floating action bar on block hover/focus: Copy command, Copy output, Rerun, More; "Fix with agent" on blocks with errors and "Stop" on running blocks.

### Fixed
- `less` and other pagers use the alternate screen in shell sessions, opening full screen instead of becoming a block.

## [0.5.0] - 2026-12-10

### Added
- **Orbit Remote in the browser (Phase B)**:
  - Installable mobile PWA (manifest, 192/512 icons and service worker with an offline shell) served by `orbit-relay`.
  - E2EE cryptography parity in the browser with deterministic Rust/JS vectors, pairing via QR/URL or manual data, reconnection and desktops saved in IndexedDB.
  - Mobile terminal with contiguous sequence Ack, approvals and agent launch.
  - **Web Push (VAPID)**: generic notification on the phone when a session is waiting for input or finishes (`GET /push/public-key`, ES256 JWT, in-memory subscriptions, no payload, rate limit of 1 push every 5s per device), `push_notifications` preference in Settings > Remote and documentation in [docs/REMOTE.md](docs/REMOTE.md).

## [0.4.0] - 2026-12-10

### Added
- **Orbit Remote (Phase A)**: E2EE relay between desktop and devices, pairing and remote control of sessions.
- **Terminal**: command cards with a real 12px gap and durations measured via OSC 133 (sub-millisecond shown as `<1ms`).

### Fixed
- The theme editor/Settings footer stays visible and usable in short windows.

## [0.3.0] - 2026-12-10

### Added
- **Custom TOML Themes & Hot-Reload (M8)**:
  - Custom TOML theme schema (`orbit-core::theme`) with 6 built-in themes seeded automatically to Orbit's `themes/` directory, `mtime`-based hot-reload watcher, live hover preview in Settings (`Ctrl+,`), and `Theme: <name>` Command Palette (`Ctrl+K`) entries.
  - Documentation in [docs/THEMES.md](docs/THEMES.md).
- **Workspace File Explorer (M9)**:
  - Lazy-loaded workspace file tree panel (`Ctrl+B`) with file/folder CRUD, OS trash deletion (`trash`), Git status indicators, and `dunce::canonicalize` path normalization on Windows to avoid `\\?\` verbatim path issues.
- **Native File Editor & Navigation (M10)**:
  - Mixed file and terminal tabs sharing the tab bar; Iced `text_editor` with syntax highlighting, line numbers, dirty indicators, save/close confirmation, `Ctrl+S`, `Ctrl+F`, `.gitignore`-aware fuzzy workspace search (`Ctrl+P`), native file picker (`Ctrl+O`), Command Palette path opening (`Ctrl+K`), and `Ctrl+click` terminal `path:line[:col]` links.
  - Open file tabs are persisted with workspace state in `state.json`.
- **Notes & Obsidian Vault Integration (M11)**:
  - Recursive Obsidian vault indexer (`orbit-core::notes`, ignoring `.git`, `.obsidian`, `.trash`, `node_modules`) with Markdown notes side panel (`Ctrl+Shift+N`), preview/edit views, `[[wikilink]]` resolution (including `[[note#section]]` indicators), backlinks list, quick note creation, and UTF-8 safe extension handling.
- **Smart Links & Project Links (M12)**:
  - Configurable regex rules in `links.toml` (auto-seeded with commented examples in Orbit's config directory) supporting `{0}`/`{1}`.. capture groups and `{org}`, `{project}`, `{owner}`, `{repo}` placeholders, plus live reload via Command Palette (`Ctrl+K`).
  - Built-in link detection for HTTP(S) URLs, Azure DevOps work items (`AB#1234`, with per-workspace `org`/`project`), GitHub issues/PRs (`#123` and `owner/repo#123`, auto-detecting `git remote get-url origin` over HTTPS and SSH), file paths with `:line[:col]` / `(line,col)`, and `[[note]]` wikilinks.
  - Automatic link underlining in the terminal viewport and `Ctrl+click` opening in both terminal and editor, routed through a centralized `open_url(url, external)` helper.
  - Per-workspace **Project links** sidebar section and management modal (editable name+URL list, automatic GitHub remote suggestions, Azure DevOps `org`/`project` settings, persisted in `state.json`, and searchable in `Ctrl+K`).
- **Optional Integrated Browser Window (M13)**:
  - Optional `browser` Cargo feature (`tao` + `wry` on Windows / WebView2, built in Windows CI with `--features browser`) providing an Orbit-managed native browser window with synchronized address bar, Back/Forward/Reload controls, and history in the **Browser** panel (`Ctrl+Shift+O`).
  - Smart Links (`open_url`) route to the integrated browser when enabled (`Shift+click` opens the system browser). On Linux (or when built without `--features browser`), links fall back seamlessly to the OS default browser with zero `webkit2gtk` dependency.

### Known Limitations
- **Compact layout (1280x800)**: opening Explorer, Editor, and Notes simultaneously at 1280x800 narrows the central editor pane and can degrade modal rendering; command-block `Ctrl+C` / `Rerun` buttons wrap text vertically when placed beside the Notes panel.
- **Editor cursor navigation**: Iced 0.13 does not expose absolute cursor positioning, so navigation scrolls to any line but only positions/selects the cursor within the first 4,000 lines (above that limit, the target line is highlighted in the gutter).
- **Smart Links in editor**: Iced 0.13's `text_editor` does not support arbitrary inline underlines alongside syntax highlighting; `Ctrl+click` on a link at the cursor position still opens it.
- **Notes panel**: `[[note#section]]` displays a target section indicator in the header (Iced's Markdown widget does not expose heading scroll anchors), and vaults refresh on panel open, save/create, or manual refresh rather than via a continuous file watcher.
- **Browser window**: uses a dedicated Orbit-managed WebView2 window on Windows rather than an embedded child view to avoid Iced/winit event-loop and overlay z-order conflicts; Linux intentionally uses the system browser fallback.

## [0.2.0] - 2026-12-10

### Added
- **Real terminal emulator (`orbit-term`)**: powered by `alacritty_terminal` with full grid emulation, 16/256/truecolor ANSI palettes, bold/italic/underline attributes, cursor rendering, scrollback, mouse selection, clipboard copy/paste (`Ctrl+Shift+C` / `Ctrl+Shift+V`), bracketed paste, dynamic PTY resizing, and full keyboard passthrough for interactive TUIs (`vim`, `htop`, `claude` CLI).
- **Warp-style command blocks & shell integration**: automatic OSC 133 / OSC 633 / OSC 7 shell integration for Bash, Zsh, and PowerShell tracking prompt boundaries, command text, exit status, duration, and working directory; per-session `BLOCKS` / `RAW` toggle (`Ctrl+Shift+B`), automatic alt-screen bypass, block navigation (`Ctrl+Up` / `Ctrl+Down`), and one-click Copy Cmd / Copy Output / Rerun actions.
- **Tabs, split panes & Command Palette**: native tab bar and resizable `pane_grid` splits (`Ctrl+T`, `Ctrl+W`, `Ctrl+Shift+D`, `Ctrl+Shift+E`, `Ctrl+Tab`, `Ctrl+Shift+Tab`, `Ctrl+1..9`), clean PTY teardown on close, and fuzzy-searchable Command Palette (`Ctrl+K`).
- **Local AI Agent Launcher**: cross-platform `PATH` discovery for local CLI agents (`claude`, `codex`, `gemini`, `agy`), dedicated agent picker (`Ctrl+Shift+A`) and palette launchers, live status inference (`Running`, `WaitingInput`, `Idle`, `Exited`), pulsing indicators, and actionable waiting-for-input notification banners.
- **Persistence & Settings modal (`Ctrl+,`)**: atomic `config.toml` preferences (dark/light theme, terminal font family & size with live preview, OS default shell override) and `state.json` session persistence restoring workspaces, tabs, split layouts, and command block history across restarts.
- **Refined native visual design & branding**:
  - Deep graphite dark theme (`#0d0e13`) with sober violet/indigo Orbit accent (`#7c6df2`) plus high-contrast light theme (`#f8f9fc` / `#5b4ce0`), WCAG AA contrast tokens, and consistent spacing/radius/hover/pressed states.
  - Embedded **Inter** UI typography and **JetBrains Mono** terminal font (SIL OFL 1.1) with zero system font dependency.
  - Native canvas vector icon catalog (zero emojis), refined sidebar, tab bar, status bar, empty states, and Welcome screen with essential keyboard shortcuts.
  - Dynamic window title, embedded multi-resolution `orbit.ico` for Windows (`winresource`), runtime window icon, and `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` in release builds.

### Changed
- Upgraded GitHub Actions CI workflows to Node 24-native action releases and added strict `cargo clippy --workspace --all-targets -- -D warnings` enforcement.

## [0.1.0] - 2026-12-09

### Added
- Initial 100% Rust local-first workspace architecture (`orbit-core`, `orbit-pty`, `apps/orbit`) built on Iced 0.13 and `portable-pty`.
- Foundational domain model (`Workspace`, `Session`, `SessionKind`, `CommandBlock`, `BlockStatus`, `OrbitEvent`), stateful `vte`-based OSC 133 parser, and baseline GitHub Actions CI/release pipeline.

[0.3.0]: https://github.com/cpracideli/orbit/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/cpracideli/orbit/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/cpracideli/orbit/releases/tag/v0.1.0
