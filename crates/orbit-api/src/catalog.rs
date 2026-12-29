//! Ferramentas da API e do MCP: nome, permissão, descrição e esquema dos argumentos.
//!
//! As descrições vão para o modelo, por isso são em inglês e dizem quando usar cada uma.

use serde_json::{json, Value};

use crate::Access;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Só lê.
    Read,
    /// Muda algo que dá para desfazer.
    Write,
    /// Pode apagar, sobrescrever ou encerrar.
    Destructive,
}

pub struct Tool {
    pub name: &'static str,
    pub title: &'static str,
    pub kind: Kind,
    pub description: &'static str,
    params: &'static [Param],
}

struct Param {
    name: &'static str,
    ty: Ty,
    required: bool,
    description: &'static str,
}

enum Ty {
    Str,
    Int,
    Num,
    Bool,
    StrList,
    Enum(&'static [&'static str]),
}

const fn req(name: &'static str, ty: Ty, description: &'static str) -> Param {
    Param {
        name,
        ty,
        required: true,
        description,
    }
}

const fn opt(name: &'static str, ty: Ty, description: &'static str) -> Param {
    Param {
        name,
        ty,
        required: false,
        description,
    }
}

const GROUP: &str = "Group id or name, from list_groups.";
const GROUP_OPT: &str = "Group id or name. Default: the group on screen.";
const WORKTREE: &str = "Branch or folder, from list_worktrees.";
const TERMINAL: &str = "Terminal id, from list_groups.";
const FOCUS: &str = "Bring it to the screen. Default false: the person's view stays put.";
const TIMEOUT: &str = "How long to wait, 1 to 600. Default 30.";

use Kind::{Destructive, Read, Write};
use Ty::{Bool, Enum, Int, Num, Str, StrList};

pub const TOOLS: &[Tool] = &[
    // Visão geral
    Tool {
        name: "app_status",
        title: "Orbit status",
        kind: Read,
        description: "Orbit version, access level, and which group and terminal are on screen.",
        params: &[],
    },
    // Grupos
    Tool {
        name: "list_groups",
        title: "List groups and terminals",
        kind: Read,
        description: "Every terminal group (called 'project' in Orbit's window) with its folder, tabs and terminals: id, title, folder, whether it is idle or running a command, and agent status. A group with hidden: true is one the person took out of the project list. Start here: other tools take the ids it returns.",
        params: &[opt("group", Str, "Only this group (id or name).")],
    },
    Tool {
        name: "create_group",
        title: "Create group",
        kind: Write,
        description: "Create a terminal group for a folder, with one shell already open.",
        params: &[
            req("path", Str, "Existing folder. Absolute, or starting with ~."),
            opt("name", Str, "Default: the folder name."),
            opt("focus", Bool, FOCUS),
        ],
    },
    Tool {
        name: "rename_group",
        title: "Rename group",
        kind: Write,
        description: "Rename a terminal group.",
        params: &[req("group", Str, GROUP), req("name", Str, "New name.")],
    },
    Tool {
        name: "move_group",
        title: "Reorder group",
        kind: Write,
        description: "Move a group to another position in the sidebar.",
        params: &[
            req("group", Str, GROUP),
            req("position", Int, "New position, starting at 1."),
        ],
    },
    Tool {
        name: "close_group",
        title: "Close group",
        kind: Destructive,
        description: "Remove a group from Orbit and end its terminals. Files on disk are kept. Refused while something runs there, unless force is true. The last group cannot be closed.",
        params: &[
            req("group", Str, GROUP),
            opt("force", Bool, "End running commands and agents too."),
        ],
    },
    // Terminais
    Tool {
        name: "create_terminal",
        title: "Open terminal",
        kind: Write,
        description: "Open a shell in a group, in a new tab or beside another terminal (split). With 'command', also runs it like run_command and returns the result.",
        params: &[
            opt("group", Str, GROUP_OPT),
            opt("cwd", Str, "Starting folder. Default: the group's folder."),
            opt("title", Str, "Tab title."),
            opt("beside", Str, "Split this terminal (id) instead of opening a tab."),
            opt("direction", Enum(&["right", "down"]), "Side of the split. Default right."),
            opt("command", Str, "One-line command to run once the prompt is up."),
            opt("timeout_seconds", Num, "Wait for 'command', 1 to 600. Default 30."),
            opt("focus", Bool, FOCUS),
        ],
    },
    Tool {
        name: "rename_terminal",
        title: "Rename terminal",
        kind: Write,
        description: "Set the title of the terminal's tab. An empty title goes back to the automatic one.",
        params: &[req("terminal", Str, TERMINAL), req("title", Str, "New title.")],
    },
    Tool {
        name: "move_terminal",
        title: "Move terminal",
        kind: Write,
        description: "Move a terminal, still running, to another group, beside another terminal (split) or to another tab position.",
        params: &[
            req("terminal", Str, TERMINAL),
            opt("group", Str, "Target group (id or name)."),
            opt("beside", Str, "Place it in a split next to this terminal (id)."),
            opt("direction", Enum(&["right", "down"]), "Side of the split. Default right."),
            opt("position", Int, "Tab position in the group, starting at 1."),
        ],
    },
    Tool {
        name: "arrange_terminals",
        title: "Arrange terminals",
        kind: Write,
        description: "Put terminals of one group side by side in a single tab (grid), or give each its own tab (tabs).",
        params: &[
            req("terminals", StrList, "Terminal ids. For 'tabs', one id of the split tab is enough."),
            req("layout", Enum(&["grid", "tabs"]), "How to arrange them."),
            opt("title", Str, "Title of the grid tab."),
        ],
    },
    Tool {
        name: "focus",
        title: "Show on screen",
        kind: Write,
        description: "Show a terminal or a group on the person's screen.",
        params: &[
            opt("terminal", Str, TERMINAL),
            opt("group", Str, GROUP),
            opt("raise", Bool, "Also bring Orbit's window to the front. Default false."),
        ],
    },
    Tool {
        name: "close_terminal",
        title: "Close terminal",
        kind: Destructive,
        description: "End a terminal and close its pane. Refused while a command or agent runs in it, unless force is true.",
        params: &[
            req("terminal", Str, TERMINAL),
            opt("force", Bool, "Close even if something is running."),
        ],
    },
    // Comandos e entrada
    Tool {
        name: "run_command",
        title: "Run command",
        kind: Destructive,
        description: "Type a one-line command in a shell, press Enter, wait for it to end and return exit code and output. Refused if the terminal is busy, runs an agent or has text already typed by the person. If it is still running at the timeout, returns status 'running' and the command keeps going. For servers and watchers use a short timeout, then wait_for text. The command runs with the person's own permissions.",
        params: &[
            req("terminal", Str, TERMINAL),
            req("command", Str, "One line, no line breaks."),
            opt("timeout_seconds", Num, TIMEOUT),
            opt("max_chars", Int, "Keep at most this much output (the end of it). Default 20000."),
        ],
    },
    Tool {
        name: "send_input",
        title: "Send input",
        kind: Destructive,
        description: "Type text and/or press keys in a terminal: answer a question, write to an agent, drive a full-screen program, stop a command with ctrl+c. Refused while the terminal asks for a password.",
        params: &[
            req("terminal", Str, TERMINAL),
            opt("text", Str, "Text to type. Line breaks are pasted, not submitted."),
            opt("enter", Bool, "Press Enter after the text. Default false."),
            opt("keys", StrList, "Keys to press after the text, such as ctrl+c, esc, up, tab, f5."),
        ],
    },
    Tool {
        name: "read_terminal",
        title: "Read terminal",
        kind: Read,
        description: "Last lines on a terminal's screen and history, plus its state. In a full-screen program, returns the visible screen.",
        params: &[
            req("terminal", Str, TERMINAL),
            opt("lines", Int, "How many lines from the end, 1 to 5000. Default 100."),
        ],
    },
    Tool {
        name: "list_commands",
        title: "List past commands",
        kind: Read,
        description: "Commands already run in a terminal, newest first: id, exit code, duration and folder.",
        params: &[
            req("terminal", Str, TERMINAL),
            opt("limit", Int, "1 to 200. Default 20."),
        ],
    },
    Tool {
        name: "read_command",
        title: "Read command output",
        kind: Read,
        description: "Exit code and output of one command, by default the last one.",
        params: &[
            req("terminal", Str, TERMINAL),
            opt("command_id", Str, "From list_commands. Default: the last command."),
            opt("max_chars", Int, "Keep at most this much output (the end of it). Default 20000."),
        ],
    },
    Tool {
        name: "wait_for",
        title: "Wait for terminal",
        kind: Read,
        description: "Wait until a terminal's command ends (command_end), a text shows up in its last lines (text), its agent stops working and waits for input (agent_ready), or it stops printing (quiet). Returns met=false at the timeout.",
        params: &[
            req("terminal", Str, TERMINAL),
            req("until", Enum(&["command_end", "text", "agent_ready", "quiet"]), "What to wait for."),
            opt("text", Str, "Exact text, for until=text."),
            opt("quiet_seconds", Num, "Silence that counts, for until=quiet. Default 2."),
            opt("timeout_seconds", Num, TIMEOUT),
        ],
    },
    // Agentes
    Tool {
        name: "list_agents",
        title: "List agents",
        kind: Read,
        description: "Coding agents installed on this computer (Claude Code, Codex, Antigravity, GitHub Copilot, OpenCode, Qwen Code) and the ones open in Orbit, with status.",
        params: &[],
    },
    Tool {
        name: "start_agent",
        title: "Start agent",
        kind: Write,
        description: "Open a coding agent in a new tab of a group and give it a first task. Follow it with wait_for agent_ready and read_terminal; reply with send_input. It uses the person's own agent account and limits.",
        params: &[
            opt("group", Str, GROUP_OPT),
            opt(
                "agent",
                Str,
                "claude, codex, agy, copilot, opencode or qwen. Default: the first installed.",
            ),
            opt("prompt", Str, "First task. Empty just opens the agent."),
            opt("cwd", Str, "Folder to start in, such as one from create_worktree. Default: the group's folder."),
            opt("focus", Bool, FOCUS),
        ],
    },
    // Fila de pedidos
    Tool {
        name: "list_requests",
        title: "List queued requests",
        kind: Read,
        description: "A group's request queue: what waits, runs and finished, and whether each open agent is free to take the next one. The queue sends one request at a time to each free agent.",
        params: &[opt("group", Str, GROUP_OPT)],
    },
    Tool {
        name: "queue_request",
        title: "Queue a request for an agent",
        kind: Write,
        description: "Add a request to the queue. An open agent gets it once it is free, without interrupting what it does or answering a question for the person. Prefer this to send_input when the agent may be busy. Follow it with list_requests: the state goes from waiting to running to done.",
        params: &[
            req("text", Str, "The request, as you would type it to the agent."),
            opt("group", Str, GROUP_OPT),
            opt("terminal", Str, "Only this agent, by terminal id. Default: the first one free in the group."),
        ],
    },
    Tool {
        name: "remove_request",
        title: "Remove a queued request",
        kind: Write,
        description: "Take a waiting or finished request off the queue. One that an agent already started is refused.",
        params: &[req("request", Int, "Number from list_requests.")],
    },
    Tool {
        name: "pause_requests",
        title: "Pause or resume the queue",
        kind: Write,
        description: "Pause or resume the queue of every group. Pausing does not stop agents that are working. The queue also pauses by itself when an agent stops midway: look at why before resuming, and do not resume a queue the person paused unless they ask.",
        params: &[req("paused", Bool, "true pauses, false resumes.")],
    },
    // Worktrees
    Tool {
        name: "list_worktrees",
        title: "List worktrees",
        kind: Read,
        description: "Git worktrees of a group's project besides its main folder: branch, uncommitted files, commits not in main yet, open terminals, and the pull request with its checks when the GitHub CLI is signed in.",
        params: &[opt("group", Str, GROUP_OPT)],
    },
    Tool {
        name: "create_worktree",
        title: "Create worktree",
        kind: Write,
        description: "Create a new branch in its own folder next to the project, from the group's current commit, and copy the local files the person chose (.env by default). It answers with the folder and, when the person set one, a setup_command that you still have to run there: create_terminal with cwd, then run_command. Then start_agent with cwd works in it.",
        params: &[
            req("branch", Str, "New branch name."),
            opt("group", Str, GROUP_OPT),
        ],
    },
    Tool {
        name: "open_pull_request",
        title: "Open pull request",
        kind: Write,
        description: "Push a worktree's branch and open a pull request on GitHub with the person's account. Other people see it: use it when the person asked for one. Uncommitted files stay out.",
        params: &[
            req("worktree", Str, WORKTREE),
            req("title", Str, "One line."),
            opt("body", Str, "Description, in Markdown."),
            opt("base", Str, "Branch to merge into. Default: the main branch."),
            opt("draft", Bool, "Open it as a draft."),
            opt("group", Str, GROUP_OPT),
        ],
    },
    Tool {
        name: "finish_worktree",
        title: "Finish worktree",
        kind: Destructive,
        description: "Delete a worktree's folder and, only when its work is already in main, its local branch. Refused while terminals or an orchestrator subtask are open in it, files are uncommitted, or a detached HEAD has commits no branch keeps. Files git ignores, such as a copied .env, go with the folder.",
        params: &[
            req("worktree", Str, WORKTREE),
            opt("discard_changes", Bool, "Delete it even with uncommitted files, which are lost."),
            opt("group", Str, GROUP_OPT),
        ],
    },
    // Arquivos e busca
    Tool {
        name: "list_files",
        title: "List files",
        kind: Read,
        description: "Files and folders inside a group's folder, with Git status.",
        params: &[
            opt("group", Str, GROUP_OPT),
            opt("path", Str, "Folder relative to the group's folder. Default: its root."),
        ],
    },
    Tool {
        name: "read_file",
        title: "Read file",
        kind: Read,
        description: "Text file inside a group's folder, up to 256 KB. Things that look like passwords or tokens come masked.",
        params: &[
            opt("group", Str, GROUP_OPT),
            req("path", Str, "Path relative to the group's folder."),
        ],
    },
    Tool {
        name: "open_file",
        title: "Open file in the editor",
        kind: Write,
        description: "Show a file in Orbit's editor, for the person to see. Switches the screen to that group.",
        params: &[
            opt("group", Str, GROUP_OPT),
            req("path", Str, "Path relative to the group's folder."),
            opt("line", Int, "Line to jump to."),
        ],
    },
    Tool {
        name: "search",
        title: "Search project",
        kind: Read,
        description: "Search a group's file names and contents (respecting .gitignore) and the commands and output of its terminals.",
        params: &[
            opt("group", Str, GROUP_OPT),
            req("query", Str, "Plain text, at least 2 characters."),
            opt("limit", Int, "Results of each kind, 1 to 200. Default 40."),
        ],
    },
    // Git
    Tool {
        name: "git_status",
        title: "Git status",
        kind: Read,
        description: "Branch, ahead/behind and changed files of a group's repository.",
        params: &[opt("group", Str, GROUP_OPT)],
    },
    Tool {
        name: "git_diff",
        title: "Git diff",
        kind: Read,
        description: "Diff of one file: not yet staged, staged, or in a commit.",
        params: &[
            opt("group", Str, GROUP_OPT),
            req("path", Str, "File path, from git_status or git_show."),
            opt("staged", Bool, "Staged changes instead of unstaged ones."),
            opt("commit", Str, "Commit id: the file's change in that commit."),
        ],
    },
    Tool {
        name: "git_log",
        title: "Git log",
        kind: Read,
        description: "Recent commits of all branches.",
        params: &[
            opt("group", Str, GROUP_OPT),
            opt("limit", Int, "1 to 100. Default 30."),
        ],
    },
    Tool {
        name: "git_show",
        title: "Show commit",
        kind: Read,
        description: "Message, author and changed files of one commit.",
        params: &[
            opt("group", Str, GROUP_OPT),
            req("commit", Str, "Commit id, from git_log."),
        ],
    },
    Tool {
        name: "git_branches",
        title: "Git branches",
        kind: Read,
        description: "Local and remote branches, tags and stashes.",
        params: &[opt("group", Str, GROUP_OPT)],
    },
    Tool {
        name: "git_stage",
        title: "Stage or unstage",
        kind: Write,
        description: "Stage or unstage one file, or everything.",
        params: &[
            opt("group", Str, GROUP_OPT),
            opt("path", Str, "File. Default: all changed files."),
            opt("unstage", Bool, "Take it out of the stage instead."),
        ],
    },
    Tool {
        name: "git_commit",
        title: "Commit",
        kind: Write,
        description: "Commit what is staged. Refused if it looks like it holds a password or token; then the person has to decide in Orbit.",
        params: &[
            opt("group", Str, GROUP_OPT),
            req("message", Str, "Commit message."),
        ],
    },
    Tool {
        name: "git_sync",
        title: "Fetch, pull or push",
        kind: Destructive,
        description: "Fetch, pull or push the current branch.",
        params: &[
            opt("group", Str, GROUP_OPT),
            req("operation", Enum(&["fetch", "pull", "push"]), "What to do."),
        ],
    },
    Tool {
        name: "git_checkout",
        title: "Switch branch",
        kind: Write,
        description: "Switch to an existing local or remote branch.",
        params: &[
            opt("group", Str, GROUP_OPT),
            req("branch", Str, "Branch name, from git_branches."),
            opt("remote", Bool, "The name is a remote branch."),
        ],
    },
    // Notas
    Tool {
        name: "list_notes",
        title: "List notes",
        kind: Read,
        description: "Markdown notes in the Obsidian vaults linked to a group.",
        params: &[opt("group", Str, GROUP_OPT)],
    },
    Tool {
        name: "read_note",
        title: "Read note",
        kind: Read,
        description: "Content of one note.",
        params: &[
            opt("group", Str, GROUP_OPT),
            req("path", Str, "Path from list_notes."),
            opt("vault_index", Int, "Vault number from list_notes. Default 0."),
        ],
    },
    Tool {
        name: "save_note",
        title: "Save note",
        kind: Destructive,
        description: "Create a note or replace all of its content. Read it first when changing one.",
        params: &[
            opt("group", Str, GROUP_OPT),
            req("path", Str, "Path inside the vault, ending in .md."),
            req("content", Str, "Full Markdown content."),
            opt("vault_index", Int, "Vault number from list_notes. Default 0."),
            opt("create", Bool, "True for a new note; refused if it already exists."),
        ],
    },
    // Orquestrador e uso
    Tool {
        name: "orchestrator_status",
        title: "Orchestrator status",
        kind: Read,
        description: "What Orbit's Orchestrator is doing, its queue and its latest runs.",
        params: &[opt("limit", Int, "Past runs to include, 0 to 50. Default 5.")],
    },
    Tool {
        name: "orchestrator_start",
        title: "Start orchestrator",
        kind: Write,
        description: "Give the Orchestrator a task: it plans it and splits it among agents. If it is busy, the task joins the queue. It uses the person's own agent account and limits.",
        params: &[
            opt("group", Str, GROUP_OPT),
            req("task", Str, "What to do, up to 8192 bytes."),
        ],
    },
    Tool {
        name: "orchestrator_stop",
        title: "Stop orchestrator",
        kind: Destructive,
        description: "Stop the Orchestrator run in progress.",
        params: &[],
    },
    Tool {
        name: "agent_usage",
        title: "Agent usage",
        kind: Read,
        description: "Usage limits and costs of the person's agents, as in Orbit's 'Costs and usage' screen.",
        params: &[],
    },
    // Aplicativo
    Tool {
        name: "list_app_commands",
        title: "List app commands",
        kind: Read,
        description: "Commands of Orbit's palette for the group on screen: panels, themes, saved layouts, snippets, project tasks, SSH connections, project links and more. Run one with run_app_command.",
        params: &[opt("query", Str, "Filter by words in the title or keywords.")],
    },
    Tool {
        name: "run_app_command",
        title: "Run app command",
        kind: Destructive,
        description: "Run one command from list_app_commands, as if the person had picked it. It acts on what is on screen.",
        params: &[req("id", Str, "Id from list_app_commands.")],
    },
    Tool {
        name: "open_url",
        title: "Open web page",
        kind: Write,
        description: "Open an http(s) address in Orbit's browser tab.",
        params: &[req("url", Str, "Full address.")],
    },
    Tool {
        name: "notify",
        title: "Notify the person",
        kind: Write,
        description: "Show a desktop notification from Orbit, for example when long work ends.",
        params: &[
            req("message", Str, "Up to 300 characters."),
            opt("title", Str, "Default: Orbit."),
        ],
    },
];

pub fn find(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|t| t.name == name)
}

/// Permissão mínima. Passos internos ([`crate::flows`]) seguem a ferramenta que os usa.
pub fn access_needed(name: &str) -> Access {
    match name {
        "terminal_state" => Access::Read,
        _ => match find(name).map(|t| t.kind) {
            Some(Kind::Read) => Access::Read,
            _ => Access::Full,
        },
    }
}

fn schema(tool: &Tool) -> Value {
    let mut properties = serde_json::Map::new();
    for p in tool.params {
        let mut prop = match p.ty {
            Ty::Str => json!({ "type": "string" }),
            Ty::Int => json!({ "type": "integer" }),
            Ty::Num => json!({ "type": "number" }),
            Ty::Bool => json!({ "type": "boolean" }),
            Ty::StrList => json!({ "type": "array", "items": { "type": "string" } }),
            Ty::Enum(values) => json!({ "type": "string", "enum": values }),
        };
        prop["description"] = json!(p.description);
        properties.insert(p.name.to_string(), prop);
    }
    let required: Vec<&str> = tool
        .params
        .iter()
        .filter(|p| p.required)
        .map(|p| p.name)
        .collect();
    let mut out = json!({
        "type": "object",
        "properties": properties,
        "additionalProperties": false,
    });
    if !required.is_empty() {
        out["required"] = json!(required);
    }
    out
}

/// Lista no formato do MCP (`tools/list`), na ordem do catálogo.
pub fn tools_json(read_only: bool) -> Vec<Value> {
    TOOLS
        .iter()
        .filter(|t| !read_only || t.kind == Kind::Read)
        .map(|t| {
            json!({
                "name": t.name,
                "title": t.title,
                "description": t.description,
                "inputSchema": schema(t),
                "annotations": {
                    "title": t.title,
                    "readOnlyHint": t.kind == Kind::Read,
                    "destructiveHint": t.kind == Kind::Destructive,
                    "openWorldHint": matches!(
                        t.name,
                        "run_command" | "send_input" | "start_agent" | "git_sync"
                            | "queue_request" | "open_pull_request" | "orchestrator_start" | "open_url" | "run_app_command"
                    ),
                },
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_fit_mcp_clients() {
        let mut seen = std::collections::HashSet::new();
        for tool in TOOLS {
            assert!(seen.insert(tool.name), "{} repetida", tool.name);
            assert!(tool.name.len() <= 40);
            assert!(tool
                .name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c == '_'));
            // O Claude Code corta descrições em 2 KB.
            assert!(tool.description.len() < 1024, "{}", tool.name);
        }
    }

    #[test]
    fn read_only_list_has_no_tool_that_writes() {
        let names: Vec<String> = tools_json(true)
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        for writer in ["run_command", "send_input", "create_terminal", "save_note"] {
            assert!(!names.contains(&writer.to_string()));
        }
        assert!(names.contains(&"read_terminal".to_string()));
        for name in names {
            assert_eq!(access_needed(&name), Access::Read);
        }
    }

    #[test]
    fn steps_that_write_need_full_access() {
        assert_eq!(access_needed("send_command"), Access::Full);
        assert_eq!(access_needed("terminal_state"), Access::Read);
        assert_eq!(access_needed("qualquer"), Access::Full);
    }

    #[test]
    fn schema_lists_required_fields() {
        let tool = find("run_command").unwrap();
        let schema = schema(tool);
        assert_eq!(schema["required"], json!(["terminal", "command"]));
        assert_eq!(schema["properties"]["command"]["type"], json!("string"));
        assert!(super::schema(find("app_status").unwrap())
            .get("required")
            .is_none());
    }
}
