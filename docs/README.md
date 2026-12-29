# Orbit documentation

Index of the documents in this folder, one per line.

- [AGENT-MAP.md](AGENT-MAP.md): Orbit map: a tab with the agents of every open project, each project as a planet.
- [API.md](API.md): local API and MCP: how external programs (Claude Code, scripts and other MCP clients) drive Orbit.
- [ARCHITECTURE.md](ARCHITECTURE.md): Orbit architecture: Cargo workspace, boundaries between crates and the seams for remote execution.
- [AWAY-SUMMARY.md](AWAY-SUMMARY.md): "while you were away" summary: what the agents did in your absence and who needs you.
- [CODE-SIGNING.md](CODE-SIGNING.md): study on digitally signing `orbit.exe` and the installer to avoid the SmartScreen warning.
- [CONTRAST-AA.md](CONTRAST-AA.md): study and application of WCAG AA contrast (4.5:1) in the built-in themes.
- [CONVERSATIONS.md](CONVERSATIONS.md): past agent conversations: find and resume Claude Code, Codex, Antigravity, GitHub Copilot and Qwen Code sessions.
- [COSTS.md](COSTS.md): agent costs: where the value shown per tab comes from and how the spend warning works.
- [HIDDEN-PROJECTS.md](HIDDEN-PROJECTS.md): hidden projects: take a project out of the list without removing it, and what each screen does with it.
- [I18N.md](I18N.md): interface language: Portuguese or English, chosen in Settings and applied without restarting.
- [LIBRARY.md](LIBRARY.md): skills, agents and instructions: what each agent reads from the open project and the user folder.
- [OUTPUT-CARDS.md](OUTPUT-CARDS.md): output cards: tests and JSON become a card below the command when it finishes.
- [PROJECT-CONFIG.md](PROJECT-CONFIG.md): committable `.orbit/project.toml` project settings and layered Obsidian vault links (vault, folder, or file).
- [QUEUE.md](QUEUE.md): request queue for agents: write what comes next and Orbit sends one request at a time.
- [REMOTE.md](REMOTE.md): Orbit Remote: follow and control the desktop Orbit from your phone, without opening ports.
- [REVIEW.md](REVIEW.md): diff review: comment on lines the agent changed and send all comments in a single message.
- [SAME-TASK.md](SAME-TASK.md): the same task in several agents, each in its own worktree, to compare and keep one result.
- [SERVER.md](SERVER.md): Orbit Server (`orbit-server`): headless Linux binary that keeps terminals and agents running 24 hours a day.
- [THEMES.md](THEMES.md): custom TOML themes for the interface and terminal, in the `themes/` configuration folder.
- [UNDO.md](UNDO.md): undo a request: return the repository files to the state before a request to the agent.
- [WORKTREES.md](WORKTREES.md): ready-to-use worktrees: Orbit fills in `.env` and dependencies that git does not bring.

Other files in this folder:

- `images/`: images used by the documentation and the project README.
- `release-key.asc`: public GPG key to verify release signatures.
