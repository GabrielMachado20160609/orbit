# Hidden projects

Hiding takes a project out of the project list without removing it. The folder, tabs, open files, links, linked vaults, environment profile, icon, request queue and command history all stay as they were.

## Hiding and bringing back

| To | Do |
| --- | --- |
| Hide a project | Point at it in the sidebar and click the crossed-out eye, right-click it and pick **Hide project**, or run **Hide current project** from the Command Palette |
| See the hidden ones | Click **Hidden**, at the end of the project list |
| Put one back in the list | Click its eye |
| Open one | Click it, pick **Hidden project: name** in the Command Palette, or add its folder again: the same project comes back instead of a second one |

The project on screen is never a hidden one. Hiding it opens the next project in the list, and the last project in sight cannot be hidden.

Going to a tab of a hidden project from anywhere (a notice, the agent list, the Orbit map, the API) brings the project back. So does starting a new terminal or agent in it, on the phone or through the API.

## While something is running

Hiding does not close or stop anything: terminals and agents keep running, and they open again with Orbit like those of any other project. So that nothing goes on out of sight:

- A hidden project with an agent working, waiting for you or just finished, or with a command running, stays listed under **Hidden** even while that section is closed, with the same dot and count.
- Requests, notices and the count in the status bar work as usual.
- The agent list and the Orbit map show those agents, and leave out the idle ones of hidden projects.

## Where else projects show

| Place | Hidden project |
| --- | --- |
| Welcome screen, recent projects | Left out |
| Phone app | In a closed **Hidden** group, with the same exception for something going on |
| Past conversations, Activity and Costs | Still there: they are about what was already done |
| API and MCP | Listed, with `"hidden": true` |
| Orbit Server projects, on the desktop | Hidden per computer; a project with a tab open here stays listed under **Hidden** |

The choice is saved in `state.json` (`hidden`) and, for server projects, in `servers.json` (`hidden_projects`).
