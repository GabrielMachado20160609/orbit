# Local API and MCP

Orbit can be driven by programs outside it: Claude Code, Claude Desktop, any other MCP client, or a script of yours. They get the same actions the buttons do: groups, terminals, commands, agents, files, Git, notes, the Orchestrator and the command palette.

It is **off by default**. Turn it on in **Settings > Remote > Local API and MCP**:

| Option | What outside programs can do |
| --- | --- |
| Off | Nothing. Orbit does not listen. |
| Read only | See groups, terminals, files, Git and notes. Every tool that changes something is refused. |
| Full control | Also open terminals, run commands with your permissions and use the rest of the tools. |

While it is on, the status bar shows **API**, and the settings card lists the recent calls: time, program, tool and terminal.

## Connect Claude Code

Turn the API on, click **Copy command** in the settings card and paste it in a terminal once:

```bash
claude mcp add --scope user orbit /path/to/orbit mcp
```

Open a new Claude Code session and check with `/mcp`. Ask, for example: "in Orbit, open a terminal in the api group, run the tests and tell me what failed".

## Connect Claude Desktop

1. In Claude Desktop, open **Settings > Developer > Edit Config**. It opens `claude_desktop_config.json`.
2. Click **Copy configuration** in Orbit and merge the snippet into the file:

   ```json
   {
     "mcpServers": {
       "orbit": { "command": "C:\\path\\to\\orbit.exe", "args": ["mcp"] }
     }
   }
   ```

3. Quit Claude Desktop completely (tray icon included) and open it again.

Any other MCP client that starts a local command works the same way: the command is `orbit mcp`. With `orbit mcp --read-only`, that client can only read even when the setting is Full control.

Orbit has to be open. When it is closed, or the API is off, each tool answers with that reason instead of failing.

claude.ai in the browser and the mobile app cannot reach it: they only talk to MCP servers with a public HTTPS address, and Orbit listens only on your own computer.

## Tools

"Group" is what the sidebar calls a project. Groups are found by name or id, terminals by the short id that `list_groups` returns. Nothing changes what is on screen unless `focus` is asked for. A project the person hid comes with `"hidden": true`; opening a terminal in it, or bringing it to the screen, puts it back in the sidebar list.

| Area | Tools |
| --- | --- |
| Groups | `list_groups`, `create_group`, `rename_group`, `move_group`, `close_group` |
| Terminals | `create_terminal`, `rename_terminal`, `move_terminal`, `arrange_terminals`, `focus`, `close_terminal` |
| Commands | `run_command`, `send_input`, `read_terminal`, `list_commands`, `read_command`, `wait_for` |
| Agents | `list_agents`, `start_agent`, `agent_usage` |
| Request queue | `list_requests`, `queue_request`, `remove_request`, `pause_requests` |
| Worktrees | `list_worktrees`, `create_worktree`, `open_pull_request`, `finish_worktree` |
| Files and search | `list_files`, `read_file`, `open_file`, `search` |
| Git | `git_status`, `git_diff`, `git_log`, `git_show`, `git_branches`, `git_stage`, `git_commit`, `git_sync`, `git_checkout` |
| Notes | `list_notes`, `read_note`, `save_note` |
| Orchestrator | `orchestrator_status`, `orchestrator_start`, `orchestrator_stop` |
| App | `app_status`, `list_app_commands`, `run_app_command`, `open_url`, `notify` |

`run_command` waits for the command to end and returns its exit code, duration and output. It relies on Orbit's shell integration (Bash, Zsh, fish and PowerShell). In a shell without it, such as `cmd.exe`, it waits for the output to go quiet and says that there is no exit code. If the command outlives `timeout_seconds`, the answer says it is still running and `wait_for` continues from there.

### Queue and worktrees

These follow the same rules as the [queue](QUEUE.md) and [worktrees](WORKTREES.md) screens.

- `queue_request` leaves the timing to Orbit: the request goes out when an agent is free, never into a question that is waiting for you or over text you are typing. The answer has a number, and `list_requests` shows it go from `waiting` to `running` to `done`.
- `create_worktree` copies the files you chose for the project, but does not run your setup command. It returns the command, so the caller runs it in a terminal you can see.
- At most 100 requests wait in the queue: past that, `queue_request` is refused. Resuming a paused queue with `pause_requests` shows a notice on the screen.
- `finish_worktree` refuses while a terminal or an orchestrator subtask is in the worktree, a file is not committed, or a detached HEAD has commits that no branch keeps. It keeps the branch when it has commits that are not in the main one.

For example, one agent per branch from a script:

```bash
call() {
  curl -s "$(jq -r .url $api)/v1/call" -H "Authorization: Bearer $(jq -r .token $api)" \
    -H "Content-Type: application/json" -d "$1" | jq .result
}
api=~/.config/orbit/api.json
folder=$(call '{"tool": "create_worktree", "arguments": {"branch": "fix-login"}}' | jq -r .folder)
agent=$(call "$(jq -n --arg f "$folder" '{tool: "start_agent", arguments: {cwd: $f, prompt: "Fix the login bug"}}')" | jq -r .terminal)
call "$(jq -n --arg t "$agent" '{tool: "queue_request", arguments: {terminal: $t, text: "Now write the tests"}}')"
```

## HTTP API

The MCP server is a thin layer over a local HTTP API that scripts can call directly. The address and the access code are in `api.json`, in the configuration folder (`~/.config/orbit` on Linux, `%APPDATA%\Orbit` on Windows). Both change every time the API starts.

```bash
api=~/.config/orbit/api.json
curl -s "$(jq -r .url $api)/v1/call" \
  -H "Authorization: Bearer $(jq -r .token $api)" \
  -H "Content-Type: application/json" \
  -d '{"tool": "list_groups", "arguments": {}}'
```

| Route | What it does |
| --- | --- |
| `POST /v1/call` | Runs a tool: `{"tool": "...", "arguments": {...}}`. Answers `{"ok": true, "result": {...}}` or `{"ok": false, "error": {"code": "...", "message": "..."}}`. |
| `GET /v1/tools` | The tools and the arguments each one takes. |
| `GET /v1/status` | Same as `app_status`. |
| `GET /v1/events` | Server-sent events: output, prompt ready, command finished, question asked, agent status, terminal closed. `?terminal=<id>` filters. |

Optional headers: `X-Orbit-Client` (name shown in the activity list) and `X-Orbit-Read-Only: 1`.

## Security

- **Only this computer.** It listens on `127.0.0.1`, on a random port. Nothing on the network reaches it.
- **Only your user.** Every request needs a 64-character random code. It is stored in a file only your user can read and is replaced every time Orbit opens.
- **Not web pages.** Requests that come from a browser are refused, even with the code.
- **Not as administrator.** On Windows, when Orbit runs elevated, the API stays off: it would hand that power to every program of yours.
- **Passwords stay with you.** While a terminal asks for a password, the API does not type anything into it. It can only cancel with Ctrl+C.
- **Vault values are masked.** Secret values from environment profiles, and text shaped like a known token or key, are replaced by `••••` in every answer. This is a safety net, not a wall: a command can still print a secret in another form, such as Base64.
- **Orbit's own folder is closed.** The file, search and Git tools do not read the configuration folder, where the access code is.
- **Nothing running ends by accident.** Closing a terminal or a group with something running needs `force`. A file with unsaved changes is never closed.
- **Unsaved work stays.** A worktree with uncommitted files is only deleted with `discard_changes`, and a branch whose commits exist nowhere else is never deleted.
- **Commits with a possible secret are refused.** Only you can approve them, in the Git area.

With Full control, a program that runs as your user can type commands in your terminals. Such a program can already run commands by itself, so this gives it no new power, but it does mean the assistant you connect acts with your permissions. Its own approval prompts still apply.

What a connected assistant reads (terminal output, files, notes) goes to that assistant's provider, as anything you paste into it does. Orbit itself sends nothing anywhere.

## What is left out

| Not available | Why |
| --- | --- |
| Editing Orbit's settings file, environment profiles and vault values | A program could widen its own access or read secrets. |
| Sharing a tab by link, showing hidden secrets, microphone, system file dialogs | They need the person looking at the screen. |
| Writing files directly | A command does it, and it shows in the terminal. |
| Docker and process panels as tools | `docker` and `ps` in a terminal give more. The panels open through `run_app_command`. |
| Tabs of an Orbit Server and paired phones | The API covers this computer's terminals. |
