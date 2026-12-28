# Comment on the diff and send it to the agent

After an agent changes the code, you review the diff in Orbit and write what you want changed on
each line. At the end, all comments go in a single message, with no need to copy file names or
line numbers.

## How to use it

1. Open the Git panel (`Ctrl+Shift+G`) or the Git area, on the file you want to review.
2. Click the **line number**, write the comment and press Enter. Clicking another line keeps what
   was already written.
3. In the bottom bar, choose who to send to and click **Send to agent**.

The recipient list has the agents open in that repository's (or that worktree's) folder and a new
agent. The new agent opens at the repository root and receives the comments once it finishes
starting.

The diff of a commit in the history also accepts comments; the message says which commit the line
is from.

## From your phone

1. In the project, open **Git** and the file.
2. Tap the line, write and tap **Save**. Tapping outside the sheet also saves. Tapping an existing
   comment lets you fix or delete it.
3. In **Review and send**, check the whole message, choose the agent and tap **Send**.

The comments go into the project queue (`docs/QUEUE.md`): they leave when the agent is free and do
not answer a question it has open. If the computer does not accept the message, they go back to
the diff. They stay in the phone's memory, separate from comments made on the computer, and are
lost if the app is closed before sending.

This works with a computer that shows the queue on the phone. `orbit-server` has no queue yet, so
there the diff stays read-only.

## What the agent receives

```text
I reviewed the code and left comments. Please make the change each one asks for:

1. src/login.rs:12
> let token = read_token();
handle the error here

2. src/login.rs:30 (removed line)
> log::debug!("ok");
why did you remove this log?
```

When the agent is open in another folder, the message says what the paths are relative to.

## Good to know

- The panel and the Git area show the same comments. They are kept per repository, in memory, and
  are lost when Orbit closes or when they are sent.
- If the file changes, the comment follows the line by its text. If the line disappears, it stays
  in the bar's list and goes in the message.
- With a question open on the agent's screen (a permission request, for example), Orbit sends
  nothing: Enter would answer the question for you. The comments are kept.
- The same care applies to any text waiting for an agent to open, as in "Fix with agent": if it
  first asks whether you trust the folder, Orbit waits for your answer.
