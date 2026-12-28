# Request queue for agents

Write what comes next while the agents work. Orbit sends one request at a time, when an agent of
the project finishes what it was doing.

## How to use

1. Open the queue from the palette (**Request queue**), with the **Queue** button in the agent list
   or from the `2 queued` notice in the status bar.
2. Write the request and press Enter. Shift+Enter breaks the line.
3. In **To**, pick a tab or leave **First free agent**. With several agents in the same project,
   each takes the next one when it becomes free.

In the list you can reorder, edit and delete what has not gone out yet. What is running and what
has finished show in which tab and for how long.

## From the phone

On the project screen, below the open tabs, the phone app shows the same queue: what is running,
what is waiting and what has finished. You can add a request, choose the agent, remove one that has
not gone out, pause and resume. On the wide browser screen it lives in the **Queue** panel.
Reordering and editing are only on the computer.

- A request shows its full text. If the queue is too big for the relay, the app says which text
  was cut; on the computer it is complete.
- A request made without a connection appears as "Sending to the computer…" and goes when the
  connection is back. Tapping twice, or dropping in the middle of sending, does not add it twice.
- Guests of a sharing link do not see the queue.
- It requires an up to date computer Orbit and relay. With either one old, the queue just does not
  show on the phone.

## On Orbit Server

`orbit-server` has its own queue, with the same rules, and it advances with your computer turned
off. The phone app, or the browser, connected to the server shows it: open an agent in the project
and write the requests. The desktop app does not show a server's queue yet.

- **After a restart** the queue comes back paused, until you tap **Resume**. To make it carry on by
  itself, set `resume_queue_after_restart = true` in the server's `config.toml`.
- Even with that option, it waits for you in two cases: if you had paused it, or if a request was
  in progress. Orbit does not send that request again, because part of it may already be done.
- **A request that stopped halfway** stays in the list, marked, even after a restart. Check in the
  tab what was done and then delete the request, or tap **Copy to the field** to change the text and
  send it again.
- **Lost a phone?** `orbit-server revoke` removes its access and pauses the queue, so you can check
  what it left waiting.
- If the server cannot write the queue, as with a full disk, no request goes out until it can.
- `orbit-server status` says how many requests are waiting and whether the queue is paused.
- The access log records when a request is added, goes to an agent or is deleted, never its text.

## When a request goes out

The agent needs to be open in the queue's project, idle and with its input field empty. Orbit waits
when:

- there is an open permission or question: Enter would answer it for you;
- you are typing in the agent: the request would land in the middle of your text.

The queue screen says what the reason is.

## When the queue pauses by itself

- **An agent stopped in the middle of a request**, through Esc or an error. What came next could
  depend on that request, so the queue waits for you to look and click **Resume**.
- **Orbit was reopened.** The requests that had not gone out are kept in `agent_queue.json`, in the
  configuration folder, and come back paused. What had already gone out is in the agent's
  conversation.

## Usage limit

When Claude Code reaches the subscription usage limit, the queue waits and carries on by itself:

1. The request that was running stays with the same agent. Claude Code itself continues the work a
   few minutes after the limit resets.
2. The other Claude Code agents get no new requests until then, because the limit belongs to the
   account. Agents of the other CLIs carry on normally.
3. When it finishes, the next request goes out.

The screen and the status bar show the reset time, when the account reports it. Leave Orbit open and
the computer on.

The waiting is Claude Code's, from version 2.1.234 on. Esc in the agent cancels it, and **Continue
automatically at usage limit** in `/config` turns it off. If the limit resets and the agent does not
continue within 10 minutes, the queue pauses and tells you. For a limit that only resets in more
than a day, as the weekly one can, Claude Code asks what to do, and the queue waits for your answer.

## Good to know

- Claude Code reports when it finishes. For the other agents, Orbit considers the request done when
  the screen goes still.
- Agent commands can go in the queue too: `/compact` or `/clear` between two requests, for example.
- The queue does not open agents by itself. With none open, the screen offers **Open agent**.
