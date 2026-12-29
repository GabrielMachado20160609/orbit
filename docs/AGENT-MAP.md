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
- A hidden project shows only while one of its agents is working, needs you or has just finished. Going to one of them brings the project back to the list (see [HIDDEN-PROJECTS.md](HIDDEN-PROJECTS.md)).
- When there are more projects than the map can fit, the others stay in the list.

The amounts show up only when the agent is billed by use. On a subscription they are left out. While the map is on screen, the notice cards of the corner stay hidden, because the same requests are already there.

## Make it yours

**Customize**, at the top of the map, swaps the list for the editor and every choice shows on the map right away; there, clicking a planet or an agent picks what to edit. The same editor is in Settings > Appearance, and **Customize the Orbit map** in the Command Palette opens it.

| Choice | Options |
| --- | --- |
| Agents on the map | A ball in the color of the state (default), a planet, or the picture of the provider |
| Projects on the map | A planet (default) or a plain ball |
| Stars in the background | On or off |
| Planet of each project | A texture, a color, or a picture of yours wrapped around the planet |
| Picture of each agent | The official mark (default), a planet, a ball, or a picture of yours. Used in the tabs, cards and lists too |

- **Textures:** bands, rings, storm, ocean, craters, dunes, ice, volcano and smooth. Each brings its own color until you pick another. Orbit draws them in code (`apps/orbit/src/agent_map_art.rs`), so there are no third-party images.
- **Colors:** the accent of the theme and ten more, each with one tone for dark themes and one for light themes.
- **State:** as a planet or picture, an agent has its state in the ring around it. Official marks are never tinted or covered.
- **Your pictures:** PNG, JPEG or WebP up to 30 MB. Orbit keeps a square 256 px copy in `look-images/`, inside its configuration folder.

The phone app keeps the official marks. The choices live in `config.toml`, and only what you changed is written:

```toml
[look]
agents = "planet"      # ball | planet | provider
projects = "planet"    # planet | ball
stars = true

[look.project.<project id>]
texture = "ocean"      # auto | bands | rings | storm | ocean | rocky | desert | ice | lava | smooth | image
color = "purple"       # auto | accent | blue | cyan | moss | sand | orange | rust | pink | purple | gray | snow

[look.provider.claude] # claude | codex | agy | copilot | opencode | qwen
picture = "planet"     # official | planet | ball | image
```

A value Orbit does not know falls back to the default without affecting the rest of the file.
