# Undo a request

Orbit can take the files of a repository back to how they were before one request to an agent, and leave everything else alone.

Open it with **Undo request** in the status bar of an agent tab, or from the palette (`Ctrl+K`, "Undo an agent request"). The list shows the requests that changed files, newest first. Pick one to see what undoing does to each file, with the difference, and press the button. Nothing changes before that.

## What each agent already has

| Agent | Own undo |
| --- | --- |
| Claude Code | `/rewind` restores files its edit tools touched. Files changed only by commands it ran, or by most subagents, stay. It can discard edits made outside it to the same files |
| Codex | None for files |

Orbit covers every change in the folder, whoever or whatever made it, and works the same way for Claude Code, Codex, Antigravity, GitHub Copilot, OpenCode and Qwen Code. To rewind the conversation too, use the agent's own command.

## What it does to your files

- **Not touched since the request:** the file goes back to its earlier content. A file the request created is removed, and one it deleted comes back.
- **Changed later, by you or by another request:** only the lines of the request are taken out, and the rest stays. If they are the same lines, the file is left as it is.
- **May not belong to the request:** the file is listed but not ticked. This happens when another agent was working in the same folder at the time, when you saved the file in Orbit's editor during the request, and when the branch changed. Changes made in another editor during the request cannot be told apart, so check the list.
- **Changed between the list and the button:** the file is skipped and Orbit says so.

Undoing is itself listed, so you can go back. Before writing, Orbit checks that the current content of each file is saved.

Git history, branches and the index are never changed. If the agent committed, the commit stays and the restored files show up as new changes.

## What is left out

- Files that Git ignores, such as `.env`, `node_modules` and build output: they are neither copied nor changed.
- Files over 10 MB: they are listed as unchanged by the undo.
- Submodules and other repositories inside the folder.
- Folders that are not in a Git repository, your home folder and anything above it.
- Custom agents, agents started by hand in a shell tab, orchestrator runs and tabs of an Orbit Server.
- Anything outside files: databases, installed packages, network calls.

## Where the copies are

In `request-undo` inside the configuration folder (`~/.config/orbit` on Linux, `%APPDATA%\Orbit` on Windows), one folder per repository, readable by your user only on Linux. It is a separate Git repository that borrows the objects yours already has, so only new content takes space. Requests are kept for 7 days, up to 200 per repository.

Turn it off, or delete everything saved, in Settings > Agents > Undo requests (`request_undo = false` in `config.toml`). Turning it off stops the copies at once; turning it on applies to agent tabs opened afterwards.

## How a request is delimited

Claude Code tells Orbit through a hook before it starts, and waits up to 3 seconds for the copy. GitHub Copilot and OpenCode also tell Orbit when a request starts, in the versions listed in [REMOTE.md](REMOTE.md#pedidos-dos-agentes). For the other agents the request starts when you press Enter in the tab and ends when the screen goes quiet; the text comes from the conversation file of Codex and Qwen Code (in Qwen Code, after switching conversations inside the same tab with `/clear`, `/new`, `/reset` or `/resume`, later requests stay separate without text). An Enter that only answers the agent stays in the same request.

If Orbit closes in the middle of a request, the list runs up to when the tab opens again and nothing comes ticked.
