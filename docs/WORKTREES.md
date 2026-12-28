# Ready-to-use worktrees

A new worktree brings only what is in git: `.env` and dependencies are missing. Orbit fills
that in by itself when you:

- open an agent with **Isolate in a worktree** turned on in the launcher (`Ctrl+Shift+A`, key `W`).
  This also applies to the agents you registered, and the branch carries the agent's name;
- choose **Its own worktree** when opening an agent from a phone connected to the computer;
- create a worktree in the Git panel (`Ctrl+Shift+G`, Branches tab);
- send [the same task to several agents](SAME-TASK.md);
- run a task in the orchestrator, for each subtask that touches code.

## What happens

1. **Copies local files** from the folder the worktree came from. Without you changing anything:
   `.env`, `.env.*`, `.envrc` and `.claude/settings.local.json`.
2. **Runs a command**, if you chose one for the project, in its own terminal in the worktree. The
   agent opens at the same time, without waiting for the command to finish. The orchestrator has no
   terminal: the subtask waits for the command, for up to 10 minutes, and the output shows up in it.
   If it fails, the subtask goes on anyway, with a warning.

The notice in the corner says what was copied and what is running.

## Adjusting

In **Settings > Agents > New worktrees**, or with **Change** in the launcher. The choices apply to
the repository of the open project and to all of its worktrees.

- **Copy:** comma-separated patterns. Without a slash, they match the file name in any folder;
  with a slash, the path from the root. `*` matches any text within a name. Leave it empty to copy
  nothing.
- **Run:** any command of your shell. Orbit suggests one from the project's lock file
  (`npm ci`, `pnpm install`, `uv sync`...), but nothing runs until you accept it.

In `config.toml` it looks like this:

```toml
[worktree_setup."/home/ana/loja"]
copy = ".env, config/*.local.json"
command = "npm ci"
```

## Precautions

- Only files that git ignores are copied. A `.env` with no rule in `.gitignore` is left out,
  because an agent's `git add .` would take it into the commit.
- A file that already exists in the worktree is never replaced. Files over 5 MB are left out.
- The choices stay only on your computer. Orbit does not read commands from a project file, so a
  downloaded repository cannot run anything through this.
- In the orchestrator the command runs in `sh` (on Windows, in `cmd`), not in the shell you chose
  for terminals.
- If you interrupt an orchestrator subtask during setup, setup runs again when the subtask is
  rerun. **Finish** waits for a subtask that is still using the worktree.

# From commit to the end of the worktree

The **Project worktrees** screen shows where each worktree stands. Open it from the palette or with
the **See PRs and checks** button in the Git panel, Branches tab.

Each row shows the commits not yet in the main branch, the uncommitted files, the tab open in it,
the PR and the test results. While the screen is open, it refreshes every 30 seconds.

- **Ask to commit** and **Ask for a fix** send the request to that worktree's agent. It joins the
  [queue](QUEUE.md) and goes when the agent is free. The fix request carries the PR number and the
  names of the failed tests.
- **Create PR** pushes the branch and creates the PR with the title and text you review.
  Uncommitted files are left out, and the screen warns you.
- **Finish** removes the folder, closes the tabs open in it and, when nothing is lost, also removes
  the local branch. It is highlighted once the PR has been merged.

The merge still happens on GitHub: click the PR name to open it.

## Notice when tests finish

With the screen closed, Orbit tells you when the tests of one of your PRs finish. This covers the
branches in the folders and worktrees of the open projects.

- **Passed:** a notice in the corner.
- **Failed:** a card with the test names, **View on GitHub** and, if there is an agent open in that
  folder, **Ask for a fix**.

With Orbit out of focus, a system notification goes out too. Orbit queries GitHub every 30 seconds
while tests are running and every 3 minutes when none are. To turn it off: **Settings >
Notifications > Notify PR checks**.

## What Finish never does without warning

- With uncommitted files, the button becomes **Discard and remove** and says how many there are.
- The branch is only removed if its commits are already in the main branch, or if its PR was merged
  exactly at that commit (which covers squash). Otherwise it stays, and the screen says why.
- `main`, `master`, `develop` and the branch on GitHub are never removed from here.
- If the worktree changes while the screen is open, Orbit stops and shows it again.
- Files ignored by git, such as the copied `.env`, go away with the folder.

## From the phone

In the project, open **Git** and **Worktrees**. Each row shows the branch, the PR, the test results,
the new commits and the agent open in it; those with failing tests come first. The main folder shows
up when its branch has an open PR. The screen refreshes every 30 seconds.

**Ask for a fix** shows the whole request before sending it and puts it in the queue of that
worktree's agent. Each commit accepts one request, so tapping twice does not repeat it. With no agent
in the worktree, the screen says one needs to be opened.

Creating the PR and finishing the worktree stay on the computer. `orbit-server` does not have this
screen yet.

## GitHub CLI

The PR and the tests come from the [GitHub CLI](https://cli.github.com) (`gh`), with the account you
already connected to it. Without it, **Create PR** pushes the branch and opens the GitHub page
already filled in, and **Finish** works the same. On other services, the button is **Push branch**.
