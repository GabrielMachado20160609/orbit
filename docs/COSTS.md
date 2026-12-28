# Agent costs and the spend warning

Orbit shows what each Claude Code and Antigravity tab costs in the status bar and in **Costs and usage** (command palette, or click the status bar item). This page explains where the number comes from and how the spend warning uses it.

## Where the cost comes from

| Source | When | How it is labelled |
| --- | --- | --- |
| The agent itself | New Claude Code and Antigravity tabs open with an Orbit status line that receives the cost the CLI calculates, the same as its `/usage` | "Estimated at list price" |
| Orbit's price table | The status line is turned off or blocked: Orbit reads the tokens in Claude Code's transcript | "Estimated by Orbit from the tokens" |

Both are estimates at list price, so your bill can differ. On Bedrock and Vertex the partner sets the price. Codex doesn't report a cost, so it has none in Orbit. Orbit does not read the usage or cost of GitHub Copilot, OpenCode and Qwen Code yet.

**Subscription or API.** A tab counts as a subscription when Claude Code reports the 5-hour and weekly windows, which only subscribers get, and as an API tab when it runs with an API key, Foundry, Bedrock or Vertex. *Settings > Agents > Costs and usage > Billing* overrides that. On a subscription the dollar value is what the same usage would cost on the API: **it is not charged**, and Orbit says so wherever it shows it.

**Cache writes.** Claude Code's transcript separates prompt cache writes by how long they last. Orbit prices a 5-minute write at 1.25 times the input and a 1-hour write at 2 times. Transcripts from older versions don't separate them, and everything counts as a 5-minute write.

## Prompt cache

Next to the tokens of a Claude tab, the status bar shows how long the prompt cache still lasts, such as `cache 42m`. Each response renews it. It lasts 1 hour or 5 minutes, whichever the latest cache write used. The text turns yellow near the end (the last 5 minutes of a 1-hour cache, the last minute of a 5-minute one) and, with 100k tokens or more in the cache, when it is cold: the next message has to write all of it again.

The time comes from the transcript, so it is an estimate. Orbit never sends a message to keep the cache alive.

## Long contexts

An agent resends the whole context on every message, and long contexts also make it less reliable. Orbit shows a card on the tab when the context reaches:

1. **60%** of the window, or 250k tokens if that comes first. *Settings > Agents > Costs and usage > Context notice at* changes the percentage;
2. **80%** of the window.

This needs the token usage, which Orbit reads for Claude Code, Codex and Antigravity. The card and the command palette offer:

- **Continue clean**: opens a new tab of the same agent, in the same folder, with the same model and effort, and sends it a handover of up to 600 words: goal, latest request, files touched, key decisions, remaining steps and Git state. The previous tab stays open. Orbit builds the handover from the transcript and Git without asking a model. It has less to say about Antigravity, Copilot and OpenCode, whose transcripts it doesn't read: there it uses the conversation title, the last request and the end of the screen. Known secret formats are masked. A copy stays in `handovers/` in Orbit's configuration folder and is deleted after 7 days, the next time a handover is written. Custom agents aren't supported.
- **Compact**: sends the CLI's own command. Antigravity doesn't have one.

Both wait for the agent to be idle.

## Spend warning

*Settings > Agents > Costs and usage > Warn at a spend of*. Type an amount in US dollars, such as `5` or `2.50`. It is off while the field is empty.

The amount applies to each tab, counting every conversation that tab has had. Orbit warns:

1. when the tab reaches **80%** of the amount;
2. when it **goes over**;
3. each time the amount is spent once more (twice, three times...).

Each warning is a card with the cost so far, a button to open the tab and, while the agent is working, a button to interrupt it (the same as pressing Esc in the tab). If the tab isn't in front of you, a system notification goes out too, when *Settings > Notifications* allows agent notifications. The cost in the status bar turns yellow from 80% on.

Good to know:

- Orbit only warns. It never stops an agent on its own.
- The cost changes when the agent finishes a response, and Orbit reads it every 5 seconds. One very large response can go from under 80% to over the amount, and then the first warning is the one that says it went over.
- Reopening Orbit doesn't repeat a warning you already had. Changing the amount starts the count again.
- Runs of the Orchestrator don't happen in agent tabs and aren't counted.

In `config.toml`:

```toml
[usage]
spend_alert_usd = 5.0
context_warn_pct = 60
```
