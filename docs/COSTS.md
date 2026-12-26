# Agent costs and the spend warning

Orbit shows what each Claude Code and Antigravity tab costs in the status bar and in **Costs and usage** (command palette, or click the status bar item). This page explains where the number comes from and how the spend warning uses it.

## Where the cost comes from

| Source | When | How it is labelled |
| --- | --- | --- |
| The agent itself | New Claude Code and Antigravity tabs open with an Orbit status line that receives the cost the CLI calculates, the same as its `/usage` | "Estimated at list price" |
| Orbit's price table | The status line is turned off or blocked: Orbit reads the tokens in Claude Code's transcript | "Estimated by Orbit from the tokens" |

Both are estimates at list price, so your bill can differ. On Bedrock and Vertex the partner sets the price. Codex doesn't report a cost, so it has none in Orbit. Orbit does not read the usage or cost of GitHub Copilot, OpenCode and Qwen Code yet.

**Subscription or API.** A tab counts as a subscription when Claude Code reports the 5-hour and weekly windows, which only subscribers get, and as an API tab when it runs with an API key, Foundry, Bedrock or Vertex. *Settings > Agents > Costs and usage > Billing* overrides that. On a subscription the dollar value is what the same usage would cost on the API: **it is not charged**, and Orbit says so wherever it shows it.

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
```
