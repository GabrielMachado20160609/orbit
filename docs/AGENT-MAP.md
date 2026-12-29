# Orbit map (Órbita)

One tab with the agents of every open project. Each project is a planet and its agents go around it, in the color of their state. The list on the right has one card per agent.

Open it with the **Activity** rail item (fifth icon), `Ctrl+Shift+Y`, the Command Palette (**Orbit map**), or the button in the agent list. There is a single map: opening it from another project moves it there.

## What the cards do

| State | Card |
| --- | --- |
| Needs you | The whole request with **Allow** and **Deny**, or the options of a question. The first answer wins, here, in the terminal or on the phone. A password prompt, or an agent that does not send its requests to Orbit, is answered in its tab |
| Finished | The start of its last answer and **New request**. The `x` marks it as seen |
| Working | How long it has been at it and its last three tools (Claude Code) |
| Not working | One line, with **New request** |

**New request** opens one field under the list, with the name of the agent that will get the text. Orbit does not send it while the agent is busy, is asking something, has text typed in its own field or is stopped at the usage limit; the text stays in the field and a notice says why.

## The map

- Click an agent to open its tab, or a planet to list only that project. Click the planet again to see all.
- Pointing at a card shows its agent on the map, and the other way around.
- An agent keeps its place while its tab is open, whatever its state.
- When there are more projects than the map can fit, the others stay in the list.

The amounts show up only when the agent is billed by use. On a subscription they are left out. While the map is on screen, the notice cards of the corner stay hidden, because the same requests are already there.
