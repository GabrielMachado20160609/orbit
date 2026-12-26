# Skills, agents and instructions

One screen for what each coding agent reads from the open project and from your user folder. Open it from the palette (**Skills and agents**) or from Settings > Agents.

Items are split in two groups, **Project** and **User** (applies to every project), and each one shows which agents read it and where the file is.

| Tab | What it lists | You can |
| --- | --- | --- |
| Skills, Agents, Commands, Instructions | One file or folder per item | Create, edit, delete |
| MCP, Hooks | Entries inside settings files | See them, open the file |

## Where Orbit looks

Project folders are read from the open folder up to the repository root, as the agents do. New items go to the open folder.

| Agent | Project | User |
| --- | --- | --- |
| Claude Code | `.claude/skills`, `.claude/agents`, `.claude/commands`, `.claude/rules`, `CLAUDE.md`, `.claude/CLAUDE.md`, `CLAUDE.local.md`, `.mcp.json`, hooks in `.claude/settings.json` and `settings.local.json` | The same in `~/.claude` (or `CLAUDE_CONFIG_DIR`), MCP servers in `.claude.json` |
| Codex | `.agents/skills`, `.codex/agents`, `AGENTS.md`, `AGENTS.override.md`, `.codex/config.toml`, `.codex/hooks.json` | `~/.agents/skills`, and the rest in `~/.codex` (or `CODEX_HOME`), old `prompts` and `skills` included |
| Antigravity | `.agents/skills`, `.agents/agents`, `.agents/rules`, `AGENTS.md`, `GEMINI.md`, `.agents/mcp_config.json`, `.agents/hooks.json` | `~/.agents/skills`, `~/.gemini/skills`, `~/.gemini/antigravity-cli/skills`, `~/.gemini/config`, `~/.gemini/AGENTS.md`, `~/.gemini/GEMINI.md` |

GitHub Copilot, OpenCode and Qwen Code are not read by this screen yet.

Claude Code is also shown as a reader of `AGENTS.md` when the project has no `CLAUDE.md`. When Claude Code has the same name in both levels, the screen marks the one it leaves out: the user skill wins over the project one, and the project agent wins over the user one.

## Your files

- **Editing** opens the file in Orbit's editor, which saves the text as it is. Fields Orbit does not know stay there.
- **Creating** never writes over a file or a folder that already exists.
- **Deleting** asks first and uses the system trash. If the trash refuses, nothing is deleted. From a link (symlink), only the link goes. A file open with unsaved changes blocks the deletion.
- **Secrets**: MCP servers and hooks show the program, the server address and the names of variables and headers. Values, arguments and the rest of the address never leave the reader (`agent_library/config.rs`). Opening one of these files in the editor asks first, because the editor shows all of it.
- **Other people's projects**: listing only reads files. Nothing runs, and a project link to another computer (`\\server\folder`) is never followed, since on Windows that alone would send your credentials there.

Plugin skills and organization-managed files are not listed.

## On the phone

The project screen of the phone app has a **Skills** tab with the same items, from the computer or from an Orbit Server. You can read, edit, create and delete there. Each file opens as text, and the other files of a skill open from its page.

- The computer checks every change again: it never writes over a file that changed after the phone opened it, and it does not follow links that leave the project or your user folder.
- A file open on the computer with unsaved changes can't be changed or deleted from the phone.
- Files over about 160 KB open cut and can't be edited there.
- A shared terminal link does not give access to this tab.

The tab needs an updated computer or server and an updated relay. The messages are in `docs/REMOTE.md`.
