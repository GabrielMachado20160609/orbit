# Past agent conversations

Orbit finds the conversations that Claude Code, Codex, Antigravity, GitHub Copilot and Qwen Code keep on this computer and resumes the one you pick. Tabs also come back to the conversation they had when Orbit, or the tab, reopens.

## Finding one

Open it from the palette (`Ctrl+K`, "Past agent conversations") or with **Past conversations** in the New agent window.

- The list starts with the conversations of the current project (its folder and the ones inside it), newest first. `Tab` switches to all folders.
- Typing filters by title, prompts, folder and branch, ignoring accents and case. From three letters on, when you stop typing, Orbit also reads the text of the conversations and shows the passage it found. That reading stops after 10 seconds.
- `Enter` resumes. If the conversation is already open, Orbit goes to its tab. Otherwise a new tab opens in the folder of the conversation, inside the project that holds that folder, or in the current project when none does.
- A conversation whose folder was deleted is listed, but does not resume: the CLI would have nowhere to run.

Everything is read from local files and only when you open the search, here or on your phone. Orbit never changes or deletes a conversation.

If the agent of an open tab has exited, resuming its conversation starts the agent again in that tab.

## On the phone

A project on the phone app has **Continue a past conversation**, and so do the **Agents** screen and the sidebar of the wide layout. It works with the computer and with an Orbit Server.

- The list starts with the project and moves to all folders when the project has none. Titles, requests, folders and branches match as you type; the text of the conversations is read on the computer, for up to 8 seconds, and only the passage found goes to the phone.
- Tap a conversation to see its last request, folder and branch, then **Continue conversation**. The tab opens on the computer without changing the project on its screen, and the phone goes to it. A conversation that is already open goes to its tab.
- On an Orbit Server you also choose whether the agent asks for permission. The list has the conversations of the server's user, in the folders of its projects and of `allowed_roots`.
- The list goes through the encrypted channel, so the relay can't read it. Guests of a shared tab get none of it.

## Where they come from

| Agent | Files | Title | Resumed with |
| --- | --- | --- | --- |
| Claude Code | `~/.claude/projects/*/<id>.jsonl` (or `CLAUDE_CONFIG_DIR`) | The name you gave, then the generated one, then the first prompt | `claude --resume <id>` |
| Codex | `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl`, also the compressed `.jsonl.zst` (or `CODEX_HOME`) | The name in `session_index.jsonl`, then the first prompt | `codex resume <id>` |
| Antigravity | The status line of a tab in Orbit, kept in `agent-conversations.json` in the configuration folder | The title in the status line | `agy --conversation <id>` |
| GitHub Copilot | `~/.copilot/session-state/<id>/events.jsonl` (or `COPILOT_HOME`) | The first prompt | `copilot --resume <id>` |
| Qwen Code | `~/.qwen/projects/<project>/chats/<id>.jsonl` (or `QWEN_RUNTIME_DIR` / `QWEN_HOME`) | The name you gave, then the generated one, then the first prompt | `qwen --resume <id>` |

Conversations started by scripts (`claude -p`, `codex exec`, the SDKs) and by subagents are left out.

## Reopening a tab

Claude Code accepts an id chosen by the caller, so a Claude tab and its conversation share one. GitHub Copilot and Qwen Code also accept the tab's id on launch. The other CLIs choose their own: while the tab runs, Orbit finds which conversation is in it and saves the id in `state.json` (`conversation`). When Claude Code moves to another conversation (`/clear`, `/resume`), Orbit follows it through hooks.

On the next start, or with `Ctrl+Shift+T`, Orbit resumes that conversation if it still exists, and starts a new one if not.

## Limits

- Antigravity does not document the format of its conversations, so only the ones that passed through a tab in Orbit are listed, and their text is not searched.
- Codex does not say which conversation is on screen. Orbit takes the one created in that folder after the tab started, so a new conversation started inside the same tab (`/new` in Codex) may not be the one that comes back.
- Qwen Code tabs do not run per-tab hooks, so Orbit does not notice when you switch conversations inside an open tab (`/clear`, `/new`, `/reset`, `/resume`): reopening that tab resumes its initial conversation id, and the phone's Conversation view stays on the initial conversation until you open the new one from Past conversations.
- OpenCode keeps its conversations in a database Orbit does not read, so they are not in the list. A tab still comes back to its own conversation (`opencode --session <id>`) when the state plugin is running in it; see the versions in [REMOTE.md](REMOTE.md#pedidos-dos-agentes).
- The file formats belong to each CLI and may change between versions. What Orbit does not recognize is left out of the list.
- After an Orbit Server restarts, its tabs come back to their conversation with Claude Code, GitHub Copilot, OpenCode and Qwen Code, and with the other agents only when the tab was opened from a past conversation. The search on the computer lists this computer's conversations, not the server's.
- Orbit does not know when a conversation is open in a terminal outside it. Continuing it there and here at the same time mixes the two.
