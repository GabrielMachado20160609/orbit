# While you were away

When you come back to Orbit after 15 minutes, a **Summary** tab opens with what the agents of every open project did in the meantime. If nothing happened, nothing opens.

## What it shows

- **Who needs you**, longest wait first. A short request is answered on its line, with **Allow** and **Deny** or the options of the question. A longer one shows whole below it. A password prompt, or an agent that does not send its requests to Orbit, is answered in its tab.
- **What finished** in the period (Claude Code), newest first, with the start of the answer and how many files and lines it changed. **See changes** opens the Git area in that agent's folder.
- **What it cost**, only for agents billed by use. On a subscription the amount is left out.

The lines come from the snapshots that [Undo a request](UNDO.md) keeps, so they need a Git project and that option on. A file two agents changed in the same folder counts once.

## When you are away

Away means no key, click, scroll or mouse movement in Orbit for 15 minutes, whether its window has the focus or not. Moving the mouse over Orbit while another program has the focus does not count as being back.

- Switching windows for less than that shows nothing.
- If the only news is in the tab that stayed on screen the whole time, nothing opens.
- With a dialog or another panel open, the tab is added behind it instead of taking its place.
- Leaving again with the summary on screen extends it, so the first part is not lost.

`Esc` or **Close** goes back to the tab you were in. The Command Palette (**While you were away**) opens the last summary again, until Orbit closes. Turn it off in **Settings > Notifications > Summary when you come back**, or with `away_summary = false` in `config.toml`.
