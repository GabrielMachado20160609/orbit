//! Uma conversa como troca de mensagens, para a visão Conversa do celular: o que a pessoa pediu,
//! o que o agente respondeu e, em resumo, o que ele fez no meio.
//!
//! Só o fim do arquivo é lido, porque um transcript cresce sem limite.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{
    as_prompt, codex_event_text, content_text, find_codex_file, find_qwen_file,
    is_qwen_user_record, is_zst, qwen_message_text, text_field, valid_id, Sources,
};
use crate::agent::AgentKind;
use crate::remote::{RemoteChatAction, RemoteChatItem, RemoteMessage};
use crate::remote_library::digest;

/// Fim do arquivo lido.
const TAIL_BYTES: u64 = 6 * 1024 * 1024;
/// Itens numa resposta: pedidos, respostas e grupos de ações.
const MAX_ITEMS: usize = 60;
/// Parte da mensagem que eles podem ocupar.
const MAX_CHAT_JSON: usize = 48 * 1024;
const MAX_TEXT_CHARS: usize = 8000;
const MAX_SUBJECT_CHARS: usize = 120;
/// Ações guardadas de um mesmo grupo.
const MAX_ACTIONS: usize = 60;

/// Responde a [`RemoteMessage::ReadChat`]. `conversation` é a que o host sabe que está na aba;
/// sem ela, ou sem nada escrito, a resposta diz que não há o que mostrar. Lê arquivos: chame fora
/// da thread da interface.
pub fn for_phone(
    sources: &Sources,
    session_id: String,
    conversation: Option<(AgentKind, String)>,
    revision: Option<&str>,
) -> RemoteMessage {
    let nothing = RemoteMessage::Chat {
        session_id: session_id.clone(),
        revision: None,
        items: None,
        earlier: false,
    };
    let Some((agent, id)) = conversation else {
        return nothing;
    };
    let found = chat_file(sources, agent, &id);
    let Some((path, meta)) = found.and_then(|p| fs::metadata(&p).ok().map(|m| (p, m))) else {
        return nothing;
    };
    let modified = meta
        .modified()
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |at| at.as_nanos());
    let now = digest(&[
        id.as_bytes(),
        &meta.len().to_le_bytes(),
        &modified.to_le_bytes(),
    ]);
    if revision == Some(now.as_str()) {
        return RemoteMessage::Chat {
            session_id,
            revision: Some(now),
            items: None,
            earlier: false,
        };
    }
    let (mut items, mut earlier) = read(agent, &path);
    if items.is_empty() {
        return nothing;
    }
    earlier |= keep_newest(&mut items);
    RemoteMessage::Chat {
        session_id,
        revision: Some(now),
        items: Some(items),
        earlier,
    }
}

/// The recent part of a conversation, for a handover to a new session.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Recap {
    pub items: Vec<RemoteChatItem>,
    /// Steps of the agent's own task list that are not done.
    pub open_steps: Vec<String>,
    /// The conversation started before the first item.
    pub earlier: bool,
}

/// Reads the end of conversation `id`. `None` when its CLI has no transcript Orbit can read, or
/// nothing was written yet. Reads files: call it off the interface thread.
pub fn recap(sources: &Sources, agent: AgentKind, id: &str) -> Option<Recap> {
    let path = chat_file(sources, agent, id)?;
    let (chat, earlier) = read_chat(agent, &path)?;
    if chat.items.is_empty() {
        return None;
    }
    let mut steps = chat.steps;
    steps.extend(chat.tasks.into_values());
    Some(Recap {
        items: chat.items,
        open_steps: steps
            .into_iter()
            .filter(|step| !step.done)
            .map(|step| step.text)
            .collect(),
        earlier,
    })
}

fn chat_file(sources: &Sources, agent: AgentKind, id: &str) -> Option<PathBuf> {
    if !valid_id(id) {
        return None;
    }
    match agent {
        AgentKind::Claude => {
            crate::agent_usage::find_claude_transcript(sources.claude.as_deref()?, id.parse().ok()?)
        }
        // O comprimido é de uma conversa parada há dias, não a de uma aba.
        AgentKind::Codex => find_codex_file(sources.codex.as_deref()?, id).filter(|p| !is_zst(p)),
        AgentKind::Qwen => find_qwen_file(sources.qwen.as_deref()?, id),
        // O formato do Antigravity não é público, o OpenCode usa SQLite e o do Copilot ainda não é
        // lido aqui.
        AgentKind::Agy | AgentKind::Copilot | AgentKind::OpenCode => None,
    }
}

/// Tira os mais antigos que não cabem. `true` se tirou algum.
fn keep_newest(items: &mut Vec<RemoteChatItem>) -> bool {
    let mut used = 0;
    let fit = items
        .iter()
        .rev()
        .take(MAX_ITEMS)
        .take_while(|item| {
            used += serde_json::to_vec(item).map_or(0, |json| json.len());
            used <= MAX_CHAT_JSON
        })
        .count()
        .max(1);
    let extra = items.len() - fit;
    items.drain(..extra);
    extra > 0
}

/// Itens do fim da conversa e se havia mais antes deles.
fn read(agent: AgentKind, path: &Path) -> (Vec<RemoteChatItem>, bool) {
    read_chat(agent, path).map_or_else(Default::default, |(chat, cut)| (chat.items, cut))
}

fn read_chat(agent: AgentKind, path: &Path) -> Option<(Chat, bool)> {
    let mut chat = Chat::default();
    let (raw, cut) = tail(path)?;
    // A primeira linha de um pedaço vem pela metade. A última também pode vir, com a CLI
    // escrevendo: ela não se lê e aparece na próxima vez.
    for line in raw.split(|b| *b == b'\n').skip(usize::from(cut)) {
        let Ok(line) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        match agent {
            AgentKind::Claude => chat.claude(&line),
            AgentKind::Codex => chat.codex(&line),
            AgentKind::Qwen => chat.qwen(&line),
            AgentKind::Agy | AgentKind::Copilot | AgentKind::OpenCode => {}
        }
    }
    Some((chat, cut))
}

fn tail(path: &Path) -> Option<(Vec<u8>, bool)> {
    let mut file = fs::File::open(path).ok()?;
    let start = file.metadata().ok()?.len().saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut raw = Vec::new();
    file.take(TAIL_BYTES).read_to_end(&mut raw).ok()?;
    Some((raw, start > 0))
}

#[derive(Default)]
struct Chat {
    items: Vec<RemoteChatItem>,
    /// Onde está cada ação à espera do resultado: item e posição nele.
    actions: HashMap<String, (usize, usize)>,
    /// Quantos itens havia depois de cada linha do Claude Code. Quando a pessoa volta a um ponto
    /// da conversa, o pedido novo aponta para a linha dele e o que veio depois não vale mais.
    after: HashMap<String, usize>,
    /// Latest task list sent as a whole (`TodoWrite`, `update_plan`).
    steps: Vec<Step>,
    /// Task list kept one task at a time (`TaskCreate`, `TaskUpdate`), by task number.
    tasks: BTreeMap<u64, Step>,
}

/// A step of the agent's own task list.
struct Step {
    text: String,
    done: bool,
}

fn is_done(status: Option<&str>) -> bool {
    matches!(status, Some("completed" | "cancelled" | "deleted"))
}

impl Chat {
    fn user(&mut self, text: &str) {
        let text = text.trim();
        if !text.is_empty() {
            let (text, cut) = clip(text, MAX_TEXT_CHARS);
            self.items.push(RemoteChatItem::User { text, cut });
        }
    }

    fn agent(&mut self, text: &str) {
        let text = text.trim();
        if !text.is_empty() {
            let (text, cut) = clip(text, MAX_TEXT_CHARS);
            self.items.push(RemoteChatItem::Agent { text, cut });
        }
    }

    fn action(&mut self, id: Option<&str>, action: RemoteChatAction) {
        if !matches!(self.items.last(), Some(RemoteChatItem::Actions { .. })) {
            self.items.push(RemoteChatItem::Actions {
                actions: Vec::new(),
                more: 0,
            });
        }
        let at = self.items.len() - 1;
        let Some(RemoteChatItem::Actions { actions, more }) = self.items.last_mut() else {
            return;
        };
        if actions.len() >= MAX_ACTIONS {
            *more += 1;
            return;
        }
        if let Some(id) = id {
            self.actions.insert(id.to_string(), (at, actions.len()));
        }
        actions.push(action);
    }

    /// Follows the agent's task list through the tools that change it.
    fn note_steps(&mut self, tool: &str, input: &Value) {
        let list = match tool {
            "TodoWrite" | "todo_write" => input.get("todos"),
            "update_plan" => input.get("plan"),
            "TaskUpdate" => {
                let id = input
                    .get("taskId")
                    .and_then(|id| id.as_u64().or_else(|| id.as_str()?.parse().ok()));
                if let Some(task) = id.and_then(|id| self.tasks.get_mut(&id)) {
                    if let Some(status) = text_field(input, "status") {
                        task.done = is_done(Some(status));
                    }
                }
                return;
            }
            _ => return,
        };
        if let Some(list) = list.and_then(Value::as_array) {
            self.steps = list
                .iter()
                .filter_map(|step| {
                    let text = text_field(step, "content").or_else(|| text_field(step, "step"))?;
                    Some(Step {
                        text: text.to_string(),
                        done: is_done(text_field(step, "status")),
                    })
                })
                .collect();
        }
    }

    /// `TaskCreate` only tells the task number in its result.
    fn note_created_task(&mut self, result: &str) {
        let Some((id, text)) = result
            .strip_prefix("Task #")
            .and_then(|rest| rest.split_once(" created successfully: "))
        else {
            return;
        };
        if let Ok(id) = id.parse() {
            let text = text.trim().to_string();
            self.tasks.insert(id, Step { text, done: false });
        }
    }

    fn fail(&mut self, id: &str) {
        let Some(&(item, at)) = self.actions.get(id) else {
            return;
        };
        if let Some(RemoteChatItem::Actions { actions, .. }) = self.items.get_mut(item) {
            if let Some(action) = actions.get_mut(at) {
                action.failed = true;
            }
        }
    }

    fn claude(&mut self, line: &Value) {
        let flag = |key: &str| line.get(key).and_then(Value::as_bool) == Some(true);
        if flag("isSidechain") {
            return;
        }
        match line.get("type").and_then(Value::as_str) {
            Some("user") if !flag("isMeta") && !flag("isCompactSummary") => {
                self.claude_user(line);
            }
            Some("assistant") => self.claude_agent(line),
            // Um pedido mandado no meio do trabalho, que o Claude leu sem parar.
            Some("attachment") => {
                let sent = line.get("attachment").filter(|a| {
                    text_field(a, "type") == Some("queued_command")
                        && text_field(a, "commandMode").is_none_or(|mode| mode == "prompt")
                });
                let text = sent.and_then(|a| content_text(a.get("prompt")?));
                if let Some(text) = text.filter(|text| written(text)) {
                    self.user(&text);
                }
            }
            _ => {}
        }
        if let Some(uuid) = text_field(line, "uuid") {
            self.after.insert(uuid.to_string(), self.items.len());
        }
    }

    fn claude_user(&mut self, line: &Value) {
        let Some(content) = line.get("message").and_then(|m| m.get("content")) else {
            return;
        };
        for block in content.as_array().into_iter().flatten() {
            if text_field(block, "type") != Some("tool_result") {
                continue;
            }
            if let Some(result) = block.get("content").and_then(content_text) {
                self.note_created_task(&result);
            }
            if block.get("is_error").and_then(Value::as_bool) == Some(true) {
                self.fail(text_field(block, "tool_use_id").unwrap_or_default());
            }
        }
        let Some(text) = content_text(content).and_then(|text| typed(&text)) else {
            return;
        };
        let back_to = text_field(line, "parentUuid").and_then(|uuid| self.after.get(uuid));
        if let Some(&count) = back_to {
            self.items.truncate(count);
            // O resultado de uma ação que saiu não pode marcar a que entrar no lugar dela.
            self.actions.retain(|_, (item, _)| *item < count);
        }
        self.user(&text);
    }

    fn claude_agent(&mut self, line: &Value) {
        let content = line.get("message").and_then(|m| m.get("content"));
        for block in content.and_then(Value::as_array).into_iter().flatten() {
            match text_field(block, "type") {
                Some("text") => self.agent(text_field(block, "text").unwrap_or_default()),
                Some("tool_use") => {
                    let name = text_field(block, "name").unwrap_or("?");
                    let input = block.get("input").unwrap_or(&Value::Null);
                    self.note_steps(name, input);
                    self.action(text_field(block, "id"), action(name, input));
                }
                _ => {}
            }
        }
    }

    fn codex(&mut self, line: &Value) {
        if let Some(text) = codex_event_text(line, "user_message", "usermessage") {
            if written(&text) {
                self.user(&text);
            }
            return;
        }
        if let Some(text) = codex_event_text(line, "agent_message", "agentmessage") {
            self.agent(&text);
            return;
        }
        let Some(payload) = line
            .get("payload")
            .filter(|_| text_field(line, "type") == Some("response_item"))
        else {
            return;
        };
        let name = text_field(payload, "name").unwrap_or("?");
        match text_field(payload, "type") {
            Some("function_call") => {
                let input = text_field(payload, "arguments")
                    .and_then(|raw| serde_json::from_str(raw).ok())
                    .unwrap_or(Value::Null);
                self.note_steps(name, &input);
                self.action(None, action(name, &input));
            }
            Some("custom_tool_call") => {
                let patch = text_field(payload, "input").unwrap_or_default();
                let files = patched_files(patch);
                if files.is_empty() {
                    self.action(None, action(name, &Value::Null));
                }
                for file in files {
                    self.action(None, named("edit", file_name(file)));
                }
            }
            _ => {}
        }
    }

    fn qwen(&mut self, line: &Value) {
        if is_qwen_user_record(line) {
            if let Some(text) = qwen_message_text(line).filter(|text| written(text)) {
                self.user(&text);
            }
            return;
        }
        match text_field(line, "type") {
            Some("assistant") => {
                let parts = line
                    .get("message")
                    .and_then(|m| m.get("parts"))
                    .and_then(Value::as_array);
                if let Some(parts) = parts {
                    for part in parts {
                        if part.get("thought").and_then(Value::as_bool) == Some(true) {
                            continue;
                        }
                        if let Some(text) = part.get("text").and_then(Value::as_str) {
                            self.agent(text);
                        } else if let Some(call) = part.get("functionCall") {
                            let name = text_field(call, "name").unwrap_or("?");
                            let input = call.get("args").unwrap_or(&Value::Null);
                            self.note_steps(name, input);
                            self.action(text_field(call, "id"), action(name, input));
                        }
                    }
                } else if let Some(text) = qwen_message_text(line) {
                    self.agent(&text);
                }
            }
            Some("tool_result")
                if line
                    .get("toolCallResult")
                    .and_then(|r| text_field(r, "status"))
                    == Some("error") =>
            {
                if let Some(id) = line
                    .get("toolCallResult")
                    .and_then(|r| text_field(r, "callId"))
                {
                    self.fail(id);
                }
            }
            _ => {}
        }
    }
}

/// O que a pessoa escreveu. Um comando do Claude Code (`/compact`) vem dentro de etiquetas, e o
/// resto que começa com `<` é a CLI que monta.
fn typed(text: &str) -> Option<String> {
    let tag = |name: &str| {
        let (_, rest) = text.split_once(&format!("<{name}>"))?;
        let (inside, _) = rest.split_once(&format!("</{name}>"))?;
        Some(inside.trim().to_string()).filter(|inside| !inside.is_empty())
    };
    if text.trim_start().starts_with("<command-") {
        let command = tag("command-name")?;
        return Some(match tag("command-args") {
            Some(args) => format!("{command} {args}"),
            None => command,
        });
    }
    written(text).then(|| text.to_string())
}

/// Se foi a pessoa que escreveu. Um pedido pode começar por um caminho (`/tmp/foto.png`), que não
/// é um comando com `/`.
fn written(text: &str) -> bool {
    let first = text.split_whitespace().next().unwrap_or_default();
    let path = first
        .strip_prefix('/')
        .is_some_and(|rest| rest.contains('/'));
    path || as_prompt(text).is_some()
}

/// The first `max` characters and whether anything was left out. A text that has to be cut is
/// masked first: a secret split by the cut would no longer be recognized later.
fn clip(text: &str, max: usize) -> (String, bool) {
    if text.char_indices().nth(max).is_none() {
        return (text.to_string(), false);
    }
    let mut masked = crate::secrets::mask_secrets(text).0;
    match masked.char_indices().nth(max) {
        Some((at, _)) => {
            masked.truncate(at);
            (masked, true)
        }
        None => (masked, false),
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Arquivos de um `apply_patch` do Codex.
fn patched_files(patch: &str) -> Vec<&str> {
    patch
        .lines()
        .filter_map(|line| {
            ["*** Update File: ", "*** Add File: ", "*** Delete File: "]
                .iter()
                .find_map(|mark| line.strip_prefix(mark))
        })
        .map(str::trim)
        .collect()
}

fn named(what: &str, subject: &str) -> RemoteChatAction {
    RemoteChatAction {
        what: what.to_string(),
        subject: super::one_line(subject, MAX_SUBJECT_CHARS),
        failed: false,
    }
}

/// O que uma ferramenta fez, sem o nome que cada CLI dá a ela.
fn action(tool: &str, input: &Value) -> RemoteChatAction {
    let field = |keys: &[&str]| keys.iter().find_map(|key| text_field(input, key));
    let file = || {
        let path = field(&["file_path", "notebook_path", "absolute_path", "path"]);
        file_name(path.unwrap_or_default())
    };
    match tool {
        "Read" | "read_file" | "read_many_files" | "view_image" => named("read", file()),
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" | "replace" | "write_file"
        | "apply_patch" | "edit" | "notebook_edit" => named("edit", file()),
        "Bash" | "PowerShell" | "shell" | "exec_command" | "shell_command"
        | "run_shell_command" => {
            // No Codex o comando pode ser uma lista, `["bash", "-lc", "cargo test"]`.
            let last = input
                .get("command")
                .and_then(|c| c.as_array()?.last()?.as_str());
            named(
                "run",
                field(&["command", "cmd"]).or(last).unwrap_or_default(),
            )
        }
        "Grep" | "Glob" | "grep_search" | "search_file_content" | "glob" => {
            named("search", field(&["pattern", "query"]).unwrap_or_default())
        }
        "WebFetch" | "WebSearch" | "web_fetch" | "google_web_search" | "web_search" => named(
            "web",
            field(&["url", "query", "prompt"]).unwrap_or_default(),
        ),
        "Task" | "Agent" | "agent" => named("agent", field(&["description"]).unwrap_or_default()),
        // `mcp__servidor__acao`, e as que ainda não existem.
        other => named(
            "tool",
            &other
                .trim_start_matches("mcp__")
                .replace("__", " ")
                .replace('_', " "),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "11111111-2222-4333-8444-555555555555";

    struct Lab(PathBuf);

    impl Lab {
        fn new() -> Self {
            let base = std::env::temp_dir().join(format!("orbit-chat-{}", uuid::Uuid::new_v4()));
            for dir in [
                "claude/projects/p",
                "codex/sessions/2026/12/24",
                "qwen/projects/p/chats",
            ] {
                fs::create_dir_all(base.join(dir)).unwrap();
            }
            Self(base)
        }

        fn write(&self, file: &str, lines: &[Value]) {
            let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
            fs::write(self.0.join(file), text).unwrap();
        }

        fn claude(&self, lines: &[Value]) {
            self.write(&format!("claude/projects/p/{ID}.jsonl"), lines);
        }

        fn ask(&self, agent: AgentKind, revision: Option<&str>) -> RemoteMessage {
            let sources = Sources {
                claude: Some(self.0.join("claude")),
                codex: Some(self.0.join("codex")),
                qwen: Some(self.0.join("qwen")),
                ..Sources::default()
            };
            for_phone(
                &sources,
                "tab".into(),
                Some((agent, ID.to_string())),
                revision,
            )
        }

        fn items(&self, agent: AgentKind) -> Vec<RemoteChatItem> {
            match self.ask(agent, None) {
                RemoteMessage::Chat { items, .. } => items.unwrap_or_default(),
                other => panic!("{other:?}"),
            }
        }
    }

    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn user(text: &str) -> RemoteChatItem {
        RemoteChatItem::User {
            text: text.into(),
            cut: false,
        }
    }

    fn agent(text: &str) -> RemoteChatItem {
        RemoteChatItem::Agent {
            text: text.into(),
            cut: false,
        }
    }

    fn did(actions: &[(&str, &str, bool)]) -> RemoteChatItem {
        RemoteChatItem::Actions {
            actions: actions
                .iter()
                .map(|(what, subject, failed)| RemoteChatAction {
                    failed: *failed,
                    ..named(what, subject)
                })
                .collect(),
            more: 0,
        }
    }

    fn said(uuid: &str, parent: &str, text: &str) -> Value {
        json!({"type": "user", "uuid": uuid, "parentUuid": parent, "message": {"content": text}})
    }

    fn replied(uuid: &str, blocks: Value) -> Value {
        json!({"type": "assistant", "uuid": uuid, "message": {"content": blocks}})
    }

    fn tool(name: &str, input: Value) -> Value {
        json!([{"type": "tool_use", "id": name, "name": name, "input": input}])
    }

    #[test]
    fn a_secret_across_the_text_limit_does_not_reach_the_handover() {
        let lab = Lab::new();
        let head = "We decided on postgres://admin:ReplySecretPassw0rd";
        // The limit falls right before the `@`.
        let filler = MAX_TEXT_CHARS - head.len() - ". ".len();
        let reply = format!("{}. {head}@db.internal/app for this.", "a".repeat(filler));
        lab.claude(&[
            said("u1", "", "Fix the login"),
            replied("a1", json!([{ "type": "text", "text": reply }])),
        ]);
        let sources = Sources {
            claude: Some(lab.0.join("claude")),
            ..Sources::default()
        };
        let found = recap(&sources, AgentKind::Claude, ID).unwrap();
        let text = crate::context_guard::Handover::default()
            .with_recap(&found, None)
            .render();
        assert!(text.contains("We decided on postgres://admin:"), "{text}");
        assert!(!text.contains("ReplySecret"), "{text}");
    }

    #[test]
    fn a_recap_lists_the_steps_that_are_not_done() {
        let lab = Lab::new();
        let sources = Sources {
            claude: Some(lab.0.join("claude")),
            codex: Some(lab.0.join("codex")),
            ..Sources::default()
        };
        assert_eq!(recap(&sources, AgentKind::Claude, ID), None);
        let created = |n: u32, name: &str| {
            json!({"type": "user", "message": {"content": [{
                "type": "tool_result", "tool_use_id": "t",
                "content": format!("Task #{n} created successfully: {name}"),
            }]}})
        };
        lab.claude(&[
            said("1", "", "ship it"),
            replied(
                "2",
                tool(
                    "TodoWrite",
                    json!({"todos": [
                        {"content": "write", "status": "completed"},
                        {"content": "test", "status": "in_progress"},
                    ]}),
                ),
            ),
            created(1, "review"),
            created(2, "release"),
            replied(
                "3",
                tool("TaskUpdate", json!({"taskId": "1", "status": "completed"})),
            ),
        ]);
        let found = recap(&sources, AgentKind::Claude, ID).unwrap();
        assert_eq!(found.open_steps, ["test", "release"]);
        assert_eq!(found.items[0], user("ship it"));
        assert!(!found.earlier);

        let plan = json!({"plan": [
            {"step": "read", "status": "completed"},
            {"step": "fix", "status": "pending"},
        ]});
        lab.write(
            &format!("codex/sessions/2026/12/24/rollout-2026-12-24T10-00-00-{ID}.jsonl"),
            &[json!({"type": "response_item", "payload": {
                "type": "function_call", "name": "update_plan", "arguments": plan.to_string(),
            }})],
        );
        let found = recap(&sources, AgentKind::Codex, ID).unwrap();
        assert_eq!(found.open_steps, ["fix"]);
    }

    #[test]
    fn a_claude_conversation_becomes_messages_and_actions() {
        let lab = Lab::new();
        lab.claude(&[
            json!({"type": "user", "isMeta": true, "message": {"content": "Caveat"}}),
            said("a", "", "Corrige o parser\ne roda os testes"),
            json!({"type": "assistant", "isSidechain": true, "message": {"content": [{"type": "text", "text": "subagente"}]}}),
            replied("b", json!([{"type": "thinking", "thinking": "hmm"}])),
            replied("c", json!([{"type": "text", "text": "Vou olhar."}, {"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": "/x/src/parser.rs"}}])),
            replied("d", json!([{"type": "tool_use", "id": "t2", "name": "Bash", "input": {"command": "cargo test\n--all"}}])),
            json!({"type": "user", "uuid": "e", "message": {"content": [{"type": "tool_result", "tool_use_id": "t2", "is_error": true, "content": "falhou"}]}}),
            replied("f", json!([{"type": "tool_use", "id": "t3", "name": "mcp__github__create_issue", "input": {}}])),
            json!({"type": "attachment", "uuid": "g", "attachment": {"type": "queued_command", "commandMode": "prompt", "prompt": "e o README"}}),
            json!({"type": "attachment", "attachment": {"type": "queued_command", "commandMode": "task-notification", "prompt": "<task-notification>"}}),
            replied("h", json!([{"type": "text", "text": "Pronto."}])),
            said("i", "h", "<command-name>/compact</command-name>\n<command-args>curto</command-args>"),
            said("j", "i", "<local-command-stdout>ok</local-command-stdout>"),
            json!({"type": "user", "isCompactSummary": true, "message": {"content": "Resumo"}}),
        ]);
        assert_eq!(
            lab.items(AgentKind::Claude),
            [
                user("Corrige o parser\ne roda os testes"),
                agent("Vou olhar."),
                did(&[
                    ("read", "parser.rs", false),
                    ("run", "cargo test --all", true),
                    ("tool", "github create issue", false)
                ]),
                user("e o README"),
                agent("Pronto."),
                user("/compact curto"),
            ]
        );
    }

    #[test]
    fn going_back_in_the_conversation_drops_what_came_after() {
        let lab = Lab::new();
        lab.claude(&[
            said("a", "", "um"),
            replied("b", json!([{"type": "text", "text": "resposta um"}])),
            said("c", "b", "dois"),
            replied("d", json!([{"type": "text", "text": "resposta dois"}])),
            said("e", "b", "outro caminho"),
        ]);
        assert_eq!(
            lab.items(AgentKind::Claude),
            [user("um"), agent("resposta um"), user("outro caminho")]
        );
    }

    #[test]
    fn codex_and_qwen_tell_the_same_story() {
        let lab = Lab::new();
        lab.write(
            &format!("codex/sessions/2026/12/24/rollout-2026-12-24T10-00-00-{ID}.jsonl"),
            &[
                json!({"type": "session_meta", "payload": {"id": ID}}),
                json!({"type": "event_msg", "payload": {"type": "user_message", "message": "Corrige"}}),
                json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Corrige"}]}}),
                json!({"type": "response_item", "payload": {"type": "function_call", "name": "exec_command", "arguments": "{\"cmd\":\"ls\"}"}}),
                json!({"type": "response_item", "payload": {"type": "function_call", "name": "shell", "arguments": "{\"command\":[\"bash\",\"-lc\",\"cargo test\"]}"}}),
                json!({"type": "response_item", "payload": {"type": "custom_tool_call", "name": "apply_patch", "input": "*** Begin Patch\n*** Update File: src/a.rs\n@@\n*** Add File: b.rs\n"}}),
                json!({"type": "event_msg", "payload": {"type": "agent_message", "message": "Feito"}}),
            ],
        );
        assert_eq!(
            lab.items(AgentKind::Codex),
            [
                user("Corrige"),
                did(&[
                    ("run", "ls", false),
                    ("run", "cargo test", false),
                    ("edit", "a.rs", false),
                    ("edit", "b.rs", false)
                ]),
                agent("Feito"),
            ]
        );

        lab.write(
            &format!("qwen/projects/p/chats/{ID}.jsonl"),
            &[
                json!({"sessionId": ID, "type": "user", "cwd": "/x",
                    "systemPayload": {"displayText": "Corrige"},
                    "message": {"role": "user", "parts": [{"text": "Corrige\n<expanded file>"}]}}),
                json!({"sessionId": ID, "type": "assistant", "cwd": "/x", "message": {"role": "model", "parts": [
                    {"text": "pensando", "thought": true},
                    {"text": "Vou rodar."},
                    {"functionCall": {"id": "c1", "name": "run_shell_command", "args": {"command": "cargo test"}}},
                    {"functionCall": {"id": "c2", "name": "edit", "args": {"file_path": "/x/a.rs"}}}
                ]}}),
                json!({"sessionId": ID, "type": "tool_result", "cwd": "/x", "toolCallResult": {"callId": "c1", "status": "error"}}),
                json!({"sessionId": ID, "type": "user", "subtype": "mid_turn_user_message", "cwd": "/x",
                    "message": {"role": "user", "parts": [{"text": "e o README"}]}}),
            ],
        );
        assert_eq!(
            lab.items(AgentKind::Qwen),
            [
                user("Corrige"),
                agent("Vou rodar."),
                did(&[("run", "cargo test", true), ("edit", "a.rs", false)]),
                user("e o README"),
            ]
        );
    }

    #[test]
    fn a_message_may_start_with_a_path() {
        let lab = Lab::new();
        lab.claude(&[
            said("a", "", "/tmp/foto.png o que é isto?"),
            said("b", "a", "/compact"),
        ]);
        assert_eq!(
            lab.items(AgentKind::Claude),
            [user("/tmp/foto.png o que é isto?")]
        );
    }

    #[test]
    fn a_late_failure_does_not_mark_the_action_that_took_the_place() {
        let lab = Lab::new();
        let run = |id: &str, command: &str| json!([{"type": "tool_use", "id": id, "name": "Bash", "input": {"command": command}}]);
        lab.claude(&[
            said("a", "", "um"),
            replied("b", run("t1", "ls")),
            said("c", "a", "outro caminho"),
            replied("d", run("t2", "pwd")),
            json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "is_error": true, "content": "x"}]}}),
        ]);
        let items = lab.items(AgentKind::Claude);
        assert_eq!(items.last(), Some(&did(&[("run", "pwd", false)])));
    }

    #[test]
    fn only_a_known_conversation_with_something_in_it_is_shown() {
        let nothing = |message: RemoteMessage| {
            matches!(
                message,
                RemoteMessage::Chat {
                    revision: None,
                    items: None,
                    ..
                }
            )
        };
        let lab = Lab::new();
        assert!(nothing(for_phone(
            &Sources::default(),
            "tab".into(),
            None,
            None
        )));
        for kind in [
            AgentKind::Claude,
            AgentKind::Codex,
            AgentKind::Agy,
            AgentKind::Qwen,
        ] {
            assert!(nothing(lab.ask(kind, None)), "{kind:?}");
        }
        lab.claude(&[json!({"type": "summary", "summary": "x"})]);
        assert!(nothing(lab.ask(AgentKind::Claude, None)));
    }

    #[test]
    fn the_same_file_is_not_sent_twice_and_a_long_one_keeps_the_end() {
        let lab = Lab::new();
        let many: Vec<Value> = (0..400)
            .map(|n| said(&format!("u{n}"), "", &format!("{n} {}", "x".repeat(900))))
            .collect();
        lab.claude(&many);
        let RemoteMessage::Chat {
            revision: Some(revision),
            items: Some(items),
            earlier: true,
            ..
        } = lab.ask(AgentKind::Claude, None)
        else {
            panic!("a conversa");
        };
        assert!(items.len() < 400 && items.len() > 20);
        assert!(serde_json::to_vec(&items).unwrap().len() <= MAX_CHAT_JSON + 1024);
        assert!(
            matches!(items.last(), Some(RemoteChatItem::User { text, .. }) if text.starts_with("399 "))
        );
        assert!(matches!(
            lab.ask(AgentKind::Claude, Some(&revision)),
            RemoteMessage::Chat { revision: Some(same), items: None, .. } if same == revision
        ));
        lab.claude(&[said("a", "", &"é".repeat(MAX_TEXT_CHARS + 1))]);
        let RemoteMessage::Chat {
            items: Some(items), ..
        } = lab.ask(AgentKind::Claude, Some(&revision))
        else {
            panic!("mudou");
        };
        assert!(
            matches!(&items[0], RemoteChatItem::User { text, cut: true } if text.chars().count() == MAX_TEXT_CHARS)
        );
    }
}
