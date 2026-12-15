//! Execucao de uma sessao do Claude Code lida do transcript local, para o grafo da aba.
//!
//! O transcript `<config>/projects/*/<id>.jsonl` (ver [`crate::agent_usage`]) grava cada
//! pedido do usuario, cada resposta do modelo e cada resultado de ferramenta. Daqui sai a
//! sequencia de passos de cada pedido: o pedido, os lotes de chamadas de ferramenta (as
//! chamadas de uma mesma resposta rodam em paralelo), os subagentes e a resposta final.
//!
//! A leitura e incremental, como a do consumo de tokens.
//!
//! Cada subagente grava o proprio transcript em `<id da sessao>/subagents/agent-<id>.jsonl`,
//! ao lado do transcript principal. O resultado da chamada Task/Agent traz o `agentId`; antes
//! disso, enquanto o subagente roda, o arquivo e reconhecido pelo pedido, que e o `prompt` da
//! chamada. Os passos lidos ali ficam em [`TraceStep::inner`]. Versoes antigas do Claude Code
//! gravavam o subagente no proprio transcript principal, sem dizer a qual chamada pertencia;
//! nesse caso o subagente continua como um passo so.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use crate::agent_usage::find_claude_transcript;
use crate::orchestrator_run::SubtaskState;

const MAX_READ_PER_POLL: u64 = 8 * 1024 * 1024;
/// Tamanho maximo guardado do detalhe de um passo (entrada ou resultado).
const DETAIL_CHARS: usize = 600;

/// Tipo de passo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    /// Pedido do usuario (ou comando de barra).
    Prompt,
    /// Chamada de ferramenta.
    Tool,
    /// Chamada a um subagente (ferramenta Task/Agent).
    Subagent,
    /// Resposta em texto que encerra o pedido.
    Reply,
}

/// Um passo da execucao.
#[derive(Debug, Clone, PartialEq)]
pub struct TraceStep {
    pub id: String,
    pub kind: StepKind,
    /// Nome da ferramenta (ou do tipo de subagente).
    pub tool: String,
    /// Resumo curto: comando, arquivo, padrao, descricao.
    pub title: String,
    /// Entrada resumida, para o painel de detalhe.
    pub input: String,
    /// Inicio do resultado, quando houver.
    pub output: String,
    pub state: SubtaskState,
    pub started: Option<DateTime<Utc>>,
    pub ended: Option<DateTime<Utc>>,
    /// Coluna no grafo: o pedido, cada lote de ferramentas e a resposta, em ordem.
    pub level: usize,
    /// Passos de dentro de um subagente, lidos do transcript dele; vazio para os demais.
    pub inner: Vec<TraceStep>,
}

/// Um pedido do usuario e tudo o que rodou para ele.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TraceTurn {
    pub steps: Vec<TraceStep>,
}

impl TraceTurn {
    pub fn columns(&self) -> usize {
        self.steps.iter().map(|s| s.level + 1).max().unwrap_or(0)
    }
}

#[derive(Debug, Deserialize)]
struct Line {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    message: Option<Msg>,
    #[serde(default)]
    timestamp: Option<String>,
    #[serde(rename = "isSidechain", default)]
    is_sidechain: bool,
    #[serde(rename = "isMeta", default)]
    is_meta: bool,
    #[serde(rename = "toolUseResult", default)]
    tool_use_result: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct Msg {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    content: Option<Value>,
}

/// Leitor incremental da execucao de uma sessao do Claude Code.
#[derive(Debug, Clone, Default)]
pub struct ClaudeTraceReader {
    path: Option<PathBuf>,
    offset: u64,
    pending: Vec<u8>,
    turns: Vec<TraceTurn>,
    /// `tool_use_id` -> (pedido, passo).
    tools: HashMap<String, (usize, usize)>,
    /// `message.id` da resposta que abriu o lote atual.
    batch_message: Option<String>,
    batch_level: usize,
    /// Le o transcript de um subagente: as linhas dele vem marcadas como `isSidechain`.
    sidechain: bool,
    /// Subagentes desta sessao, pelo `tool_use_id` da chamada que os abriu.
    subagents: HashMap<String, Subagent>,
}

/// Um subagente e o leitor do transcript dele.
#[derive(Debug, Clone, Default)]
struct Subagent {
    /// Pedido completo enviado ao subagente, para reconhecer o arquivo dele.
    prompt: String,
    agent_id: Option<String>,
    reader: Option<Box<ClaudeTraceReader>>,
}

impl ClaudeTraceReader {
    /// Procura o transcript (se ainda nao achou) e le as linhas novas. Devolve os pedidos
    /// lidos ate agora, ou `None` enquanto o transcript nao existir.
    pub fn poll(&mut self, config_dir: &Path, session_id: Uuid) -> Option<&[TraceTurn]> {
        if self.path.is_none() {
            self.path = find_claude_transcript(config_dir, session_id);
        }
        let path = self.path.clone()?;
        self.read_file(&path)?;
        self.poll_subagents(&path);
        Some(&self.turns)
    }

    /// Le o que foi acrescentado ao arquivo desde a ultima leitura.
    fn read_file(&mut self, path: &Path) -> Option<()> {
        let mut file = File::open(path).ok()?;
        let len = file.metadata().ok()?.len();
        if len < self.offset {
            *self = Self {
                path: Some(path.to_path_buf()),
                sidechain: self.sidechain,
                ..Self::default()
            };
        }
        if len > self.offset && file.seek(SeekFrom::Start(self.offset)).is_ok() {
            let mut buf = Vec::new();
            let want = (len - self.offset).min(MAX_READ_PER_POLL);
            if (&mut file).take(want).read_to_end(&mut buf).is_ok() {
                self.offset += buf.len() as u64;
                self.feed(&buf);
            }
        }
        Some(())
    }

    /// Acha e le os transcripts dos subagentes, e copia os passos deles para o passo da
    /// chamada que os abriu.
    fn poll_subagents(&mut self, transcript: &Path) {
        if self.subagents.is_empty() {
            return;
        }
        let dir = subagents_dir(transcript);
        let waiting = self.subagents.values().any(|s| s.reader.is_none());
        let files: Vec<PathBuf> = if waiting {
            std::fs::read_dir(&dir)
                .map(|entries| {
                    entries
                        .flatten()
                        .map(|e| e.path())
                        .filter(|p| agent_file_id(p).is_some())
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut taken: Vec<PathBuf> = self
            .subagents
            .values()
            .filter_map(|s| s.reader.as_ref().and_then(|r| r.path.clone()))
            .collect();
        for sub in self.subagents.values_mut() {
            if sub.reader.is_some() {
                continue;
            }
            let found = match &sub.agent_id {
                Some(id) => {
                    let path = dir.join(format!("agent-{id}.jsonl"));
                    path.is_file().then_some(path)
                }
                None if sub.prompt.trim().is_empty() => None,
                None => files
                    .iter()
                    .filter(|p| !taken.contains(p))
                    .find(|p| first_prompt(p).as_deref() == Some(sub.prompt.trim()))
                    .cloned(),
            };
            if let Some(path) = found {
                taken.push(path.clone());
                sub.reader = Some(Box::new(ClaudeTraceReader {
                    path: Some(path),
                    sidechain: true,
                    ..Self::default()
                }));
            }
        }
        let mut inner: Vec<(String, Vec<TraceStep>)> = Vec::new();
        for (id, sub) in &mut self.subagents {
            let Some(reader) = sub.reader.as_mut() else {
                continue;
            };
            let Some(path) = reader.path.clone() else {
                continue;
            };
            if reader.read_file(&path).is_some() {
                let (steps, _) = recent_steps(reader.turns(), usize::MAX);
                inner.push((id.clone(), steps));
            }
        }
        for (id, steps) in inner {
            let Some(&(ti, si)) = self.tools.get(&id) else {
                continue;
            };
            let step = &mut self.turns[ti].steps[si];
            let finished = step.state != SubtaskState::Running;
            step.inner = steps
                .into_iter()
                .map(|mut s| {
                    s.id = format!("{id}/{}", s.id);
                    if finished && s.state == SubtaskState::Running {
                        s.state = SubtaskState::Skipped;
                    }
                    s
                })
                .collect();
        }
    }

    pub fn turns(&self) -> &[TraceTurn] {
        &self.turns
    }

    /// Processa bytes do transcript; linhas incompletas ficam para a proxima chamada.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
        let Some(last_newline) = self.pending.iter().rposition(|b| *b == b'\n') else {
            return;
        };
        let complete: Vec<u8> = self.pending.drain(..=last_newline).collect();
        for raw in complete.split(|b| *b == b'\n') {
            if raw.is_empty() {
                continue;
            }
            if let Ok(line) = serde_json::from_slice::<Line>(raw) {
                self.feed_line(line);
            }
        }
    }

    fn feed_line(&mut self, line: Line) {
        // Linhas de subagente antigas ficam no mesmo arquivo; o grafo mostra o subagente
        // como um passo so, pela chamada que o abriu.
        if line.is_sidechain != self.sidechain {
            return;
        }
        let at = line
            .timestamp
            .as_deref()
            .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.with_timezone(&Utc));
        let Some(message) = line.message else {
            return;
        };
        let agent_id = line
            .tool_use_result
            .as_ref()
            .and_then(|r| r.get("agentId"))
            .and_then(Value::as_str);
        match line.kind.as_str() {
            "user" => self.feed_user(message, at, line.is_meta, agent_id),
            "assistant" => self.feed_assistant(message, at),
            _ => {}
        }
    }

    fn feed_user(
        &mut self,
        message: Msg,
        at: Option<DateTime<Utc>>,
        is_meta: bool,
        agent_id: Option<&str>,
    ) {
        let blocks = match message.content {
            Some(Value::String(text)) => vec![Value::String(text)],
            Some(Value::Array(blocks)) => blocks,
            _ => return,
        };
        let results = blocks
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"))
            .count();
        // O `agentId` e da linha inteira: so vale quando ela traz um resultado so.
        let agent_id = agent_id.filter(|_| results == 1);
        let mut prompt: Option<String> = None;
        for block in blocks {
            if block.get("type").and_then(Value::as_str) == Some("tool_result") {
                self.finish_tool(&block, at, agent_id);
                continue;
            }
            let text = match &block {
                Value::String(t) => t.as_str(),
                _ if block.get("type").and_then(Value::as_str) == Some("text") => {
                    block.get("text").and_then(Value::as_str).unwrap_or("")
                }
                _ => continue,
            };
            if !is_meta {
                if let Some(p) = prompt_title(text) {
                    prompt.get_or_insert(p);
                }
            }
        }
        if let Some(title) = prompt {
            self.start_turn(title, at);
        }
    }

    fn start_turn(&mut self, title: String, at: Option<DateTime<Utc>>) {
        // Ferramentas sem resultado no pedido anterior foram interrompidas.
        if let Some(turn) = self.turns.last_mut() {
            for step in &mut turn.steps {
                if step.state == SubtaskState::Running {
                    step.state = SubtaskState::Skipped;
                }
            }
        }
        let n = self.turns.len();
        self.turns.push(TraceTurn {
            steps: vec![TraceStep {
                id: format!("t{n}-prompt"),
                kind: StepKind::Prompt,
                tool: String::new(),
                input: truncate(&title, DETAIL_CHARS),
                title: one_line(&title, 80),
                output: String::new(),
                state: SubtaskState::Done,
                started: at,
                ended: at,
                level: 0,
                inner: Vec::new(),
            }],
        });
        self.batch_message = None;
        self.batch_level = 0;
    }

    fn feed_assistant(&mut self, message: Msg, at: Option<DateTime<Utc>>) {
        let Some(Value::Array(blocks)) = message.content else {
            return;
        };
        if self.turns.is_empty() {
            // Transcript sem o pedido inicial (por exemplo, conversa retomada).
            self.start_turn(String::from("…"), at);
        }
        let ti = self.turns.len() - 1;
        for block in blocks {
            match block.get("type").and_then(Value::as_str) {
                Some("tool_use") => {
                    // Texto seguido de ferramenta era so narracao, nao a resposta final.
                    let narrated = self.last_kind(ti) == Some(StepKind::Reply);
                    if narrated {
                        self.turns[ti].steps.pop();
                    }
                    let same_batch =
                        !narrated && message.id.is_some() && self.batch_message == message.id;
                    if !same_batch {
                        self.batch_level = self.turns[ti].columns();
                        self.batch_message = message.id.clone();
                    }
                    let id = block
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    let name = block
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("?")
                        .to_string();
                    let input = block.get("input").cloned().unwrap_or(Value::Null);
                    let step = tool_step(&id, &name, &input, at, self.batch_level);
                    if step.kind == StepKind::Subagent && !id.is_empty() {
                        let prompt = input
                            .get("prompt")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        self.subagents.insert(
                            id.clone(),
                            Subagent {
                                prompt,
                                ..Subagent::default()
                            },
                        );
                    }
                    self.tools.insert(id, (ti, self.turns[ti].steps.len()));
                    self.turns[ti].steps.push(step);
                }
                Some("text") => {
                    let text = block.get("text").and_then(Value::as_str).unwrap_or("");
                    if text.trim().is_empty() {
                        continue;
                    }
                    let turn = &mut self.turns[ti];
                    match turn.steps.last_mut() {
                        Some(last) if last.kind == StepKind::Reply => {
                            last.input = truncate(text, DETAIL_CHARS);
                            last.title = one_line(text, 80);
                            last.ended = at;
                        }
                        _ => {
                            let level = turn.columns();
                            turn.steps.push(TraceStep {
                                id: format!("t{ti}-reply{}", turn.steps.len()),
                                kind: StepKind::Reply,
                                tool: String::new(),
                                title: one_line(text, 80),
                                input: truncate(text, DETAIL_CHARS),
                                output: String::new(),
                                state: SubtaskState::Done,
                                started: at,
                                ended: at,
                                level,
                                inner: Vec::new(),
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn last_kind(&self, turn: usize) -> Option<StepKind> {
        self.turns[turn].steps.last().map(|s| s.kind)
    }

    fn finish_tool(&mut self, block: &Value, at: Option<DateTime<Utc>>, agent_id: Option<&str>) {
        let Some(id) = block.get("tool_use_id").and_then(Value::as_str) else {
            return;
        };
        if let (Some(sub), Some(agent)) = (self.subagents.get_mut(id), agent_id) {
            sub.agent_id = Some(agent.to_string());
        }
        let Some(&(ti, si)) = self.tools.get(id) else {
            return;
        };
        let step = &mut self.turns[ti].steps[si];
        let failed = block.get("is_error").and_then(Value::as_bool) == Some(true);
        step.state = if failed {
            SubtaskState::Failed
        } else {
            SubtaskState::Done
        };
        step.ended = at;
        step.output = truncate(&result_text(block.get("content")), DETAIL_CHARS);
    }
}

/// Titulo de um pedido, ou `None` para texto que nao e um pedido de verdade.
fn prompt_title(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() || t.starts_with("[Request interrupted") {
        return None;
    }
    if let Some(rest) = t.strip_prefix("<command-name>") {
        let name = rest.split("</command-name>").next().unwrap_or("").trim();
        return (!name.is_empty()).then(|| name.to_string());
    }
    if t.starts_with('<') {
        // Saidas de comandos locais, lembretes e afins.
        return None;
    }
    Some(t.to_string())
}

fn tool_step(
    id: &str,
    name: &str,
    input: &Value,
    at: Option<DateTime<Utc>>,
    level: usize,
) -> TraceStep {
    let field = |k: &str| input.get(k).and_then(Value::as_str).unwrap_or("");
    let file = |k: &str| {
        let p = field(k);
        p.rsplit(['/', '\\']).next().unwrap_or(p).to_string()
    };
    let subagent = matches!(name, "Task" | "Agent");
    let (tool, title) = if subagent {
        let kind = field("subagent_type");
        (
            if kind.is_empty() { name } else { kind }.to_string(),
            field("description").to_string(),
        )
    } else {
        let title = match name {
            "Bash" | "PowerShell" => {
                let d = field("description");
                if d.is_empty() {
                    field("command").to_string()
                } else {
                    d.to_string()
                }
            }
            "Read" | "Write" | "Edit" | "MultiEdit" => file("file_path"),
            "NotebookEdit" => file("notebook_path"),
            "Grep" | "Glob" => field("pattern").to_string(),
            "WebFetch" => field("url").to_string(),
            "WebSearch" => field("query").to_string(),
            _ => String::new(),
        };
        (name.to_string(), title)
    };
    let detail = match name {
        "Bash" | "PowerShell" => field("command").to_string(),
        _ if subagent => field("prompt").to_string(),
        _ => serde_json::to_string(input).unwrap_or_default(),
    };
    TraceStep {
        id: if id.is_empty() {
            format!("tool-{level}-{name}")
        } else {
            id.to_string()
        },
        kind: if subagent {
            StepKind::Subagent
        } else {
            StepKind::Tool
        },
        title: one_line(if title.is_empty() { name } else { &title }, 80),
        tool,
        input: truncate(&detail, DETAIL_CHARS),
        output: String::new(),
        state: SubtaskState::Running,
        started: at,
        ended: None,
        level,
        inner: Vec::new(),
    }
}

/// Pasta com os transcripts dos subagentes de uma sessao: `<id da sessao>/subagents`, ao
/// lado de `<id da sessao>.jsonl`.
fn subagents_dir(transcript: &Path) -> PathBuf {
    transcript.with_extension("").join("subagents")
}

/// `<id>` de um arquivo `agent-<id>.jsonl`.
fn agent_file_id(path: &Path) -> Option<&str> {
    path.file_name()?
        .to_str()?
        .strip_prefix("agent-")?
        .strip_suffix(".jsonl")
}

/// Texto do primeiro pedido de um transcript de subagente: o `prompt` da chamada.
fn first_prompt(path: &Path) -> Option<String> {
    let mut buf = Vec::new();
    File::open(path)
        .ok()?
        .take(256 * 1024)
        .read_to_end(&mut buf)
        .ok()?;
    buf.split(|b| *b == b'\n')
        .filter_map(|raw| serde_json::from_slice::<Line>(raw).ok())
        .find(|l| l.kind == "user" && !l.is_meta)
        .and_then(|l| match l.message?.content? {
            Value::String(t) => Some(t),
            Value::Array(blocks) => blocks.iter().find_map(|b| {
                (b.get("type").and_then(Value::as_str) == Some("text"))
                    .then(|| b.get("text").and_then(Value::as_str).map(str::to_string))
                    .flatten()
            }),
            _ => None,
        })
        .map(|t| t.trim().to_string())
}

fn result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn one_line(s: &str, max: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate(&flat, max)
}

/// Passos mostrados no grafo: os pedidos mais recentes que cabem em `max_steps`, com os
/// niveis renumerados em sequencia. Devolve tambem quantos pedidos ficaram de fora.
pub fn recent_steps(turns: &[TraceTurn], max_steps: usize) -> (Vec<TraceStep>, usize) {
    let mut start = turns.len();
    let mut count = 0;
    while start > 0 {
        let n = turns[start - 1].steps.len();
        if count > 0 && count + n > max_steps {
            break;
        }
        count += n;
        start -= 1;
    }
    let mut out = Vec::new();
    let mut base = 0;
    for turn in &turns[start..] {
        let mut steps: Vec<TraceStep> = turn.steps.clone();
        if steps.len() > max_steps {
            // Um pedido enorme sozinho: fica o pedido e os passos mais recentes.
            let keep = max_steps.saturating_sub(1);
            let tail = steps.split_off(steps.len() - keep);
            steps.truncate(1);
            let first = tail.first().map_or(1, |s| s.level);
            steps.extend(tail.into_iter().map(|mut s| {
                s.level = s.level + 1 - first;
                s
            }));
        }
        let cols = steps.iter().map(|s| s.level + 1).max().unwrap_or(0);
        out.extend(steps.into_iter().map(|mut s| {
            s.level += base;
            s
        }));
        base += cols;
    }
    (out, start)
}

/// Arestas do grafo: cada passo liga aos passos da coluna anterior. Quando os dois lados
/// tem varios passos, liga so ao primeiro da coluna anterior, para o grafo nao virar uma
/// malha.
pub fn step_edges(steps: &[TraceStep]) -> Vec<(usize, usize)> {
    let cols = steps.iter().map(|s| s.level + 1).max().unwrap_or(0);
    let mut per_col: Vec<Vec<usize>> = vec![Vec::new(); cols];
    for (i, s) in steps.iter().enumerate() {
        per_col[s.level].push(i);
    }
    let mut edges = Vec::new();
    for c in 1..cols {
        let (prev, cur) = (&per_col[c - 1], &per_col[c]);
        if prev.is_empty() {
            continue;
        }
        for &to in cur {
            if prev.len() == 1 || cur.len() == 1 {
                for &from in prev {
                    edges.push((from, to));
                }
            } else {
                edges.push((prev[0], to));
            }
        }
    }
    edges
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(text: &str, ts: &str) -> String {
        serde_json::json!({"type":"user","timestamp":ts,"message":{"role":"user","content":text}})
            .to_string()
    }

    fn tool_use(msg: &str, id: &str, name: &str, input: Value, ts: &str) -> String {
        serde_json::json!({"type":"assistant","timestamp":ts,"message":{"id":msg,"content":[
            {"type":"tool_use","id":id,"name":name,"input":input}]}})
        .to_string()
    }

    fn result(id: &str, error: bool, ts: &str) -> String {
        serde_json::json!({"type":"user","timestamp":ts,"message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":id,"content":"ok","is_error":error}]}})
        .to_string()
    }

    fn text(msg: &str, t: &str, ts: &str) -> String {
        serde_json::json!({"type":"assistant","timestamp":ts,"message":{"id":msg,"content":[
            {"type":"text","text":t}]}})
        .to_string()
    }

    fn read(lines: &[String]) -> ClaudeTraceReader {
        let mut r = ClaudeTraceReader::default();
        r.feed((lines.join("\n") + "\n").as_bytes());
        r
    }

    #[test]
    fn builds_prompt_parallel_batch_and_reply() {
        let r = read(&[
            user("corrige o teste", "2026-01-01T10:00:00Z"),
            tool_use(
                "m1",
                "a",
                "Read",
                serde_json::json!({"file_path":"/x/src/lib.rs"}),
                "2026-01-01T10:00:01Z",
            ),
            tool_use(
                "m1",
                "b",
                "Grep",
                serde_json::json!({"pattern":"fn main"}),
                "2026-01-01T10:00:01Z",
            ),
            result("a", false, "2026-01-01T10:00:02Z"),
            result("b", true, "2026-01-01T10:00:03Z"),
            text("m2", "Vou rodar os testes.", "2026-01-01T10:00:04Z"),
            tool_use(
                "m2",
                "c",
                "Bash",
                serde_json::json!({"command":"cargo test","description":"Roda os testes"}),
                "2026-01-01T10:00:04Z",
            ),
            text("m3", "Pronto.", "2026-01-01T10:00:09Z"),
        ]);
        let turn = &r.turns()[0];
        let got: Vec<(StepKind, &str, usize, SubtaskState)> = turn
            .steps
            .iter()
            .map(|s| (s.kind, s.title.as_str(), s.level, s.state))
            .collect();
        assert_eq!(
            got,
            vec![
                (StepKind::Prompt, "corrige o teste", 0, SubtaskState::Done),
                (StepKind::Tool, "lib.rs", 1, SubtaskState::Done),
                (StepKind::Tool, "fn main", 1, SubtaskState::Failed),
                (StepKind::Tool, "Roda os testes", 2, SubtaskState::Running),
                (StepKind::Reply, "Pronto.", 3, SubtaskState::Done),
            ]
        );
        assert_eq!(turn.steps[3].input, "cargo test");
    }

    #[test]
    fn subagents_meta_lines_and_interrupted_tools() {
        let mut meta: Value = serde_json::from_str(&user("<system-reminder>x", "")).unwrap();
        meta["isMeta"] = Value::Bool(true);
        let mut side: Value = serde_json::from_str(&user("passo interno", "")).unwrap();
        side["isSidechain"] = Value::Bool(true);
        let r = read(&[
            user(
                "<command-name>/review</command-name>",
                "2026-01-01T10:00:00Z",
            ),
            meta.to_string(),
            tool_use(
                "m1",
                "s",
                "Agent",
                serde_json::json!({"description":"Revisar o diff","subagent_type":"Explore","prompt":"..."}),
                "2026-01-01T10:00:01Z",
            ),
            side.to_string(),
            user("outra coisa", "2026-01-01T10:01:00Z"),
        ]);
        assert_eq!(r.turns().len(), 2);
        let first = &r.turns()[0].steps;
        assert_eq!(first[0].title, "/review");
        assert_eq!(first[1].kind, StepKind::Subagent);
        assert_eq!(first[1].tool, "Explore");
        assert_eq!(first[1].title, "Revisar o diff");
        assert_eq!(first[1].state, SubtaskState::Skipped);
    }

    /// Sessao com o transcript principal e a pasta dos subagentes.
    fn session_dir(lines: &[String]) -> (PathBuf, Uuid, PathBuf) {
        let config = std::env::temp_dir().join(format!("orbit-trace-{}", Uuid::new_v4()));
        let sid = Uuid::new_v4();
        let project = config.join("projects").join("p");
        let subagents = project.join(sid.to_string()).join("subagents");
        std::fs::create_dir_all(&subagents).unwrap();
        std::fs::write(
            project.join(format!("{sid}.jsonl")),
            lines.join("\n") + "\n",
        )
        .unwrap();
        (config, sid, subagents)
    }

    fn sidechain(line: String) -> String {
        let mut v: Value = serde_json::from_str(&line).unwrap();
        v["isSidechain"] = Value::Bool(true);
        v.to_string()
    }

    #[test]
    fn a_running_subagent_shows_the_steps_of_its_own_transcript() {
        let (config, sid, subagents) = session_dir(&[
            user("procura o bug", "2026-01-01T10:00:00Z"),
            tool_use(
                "m1",
                "call-1",
                "Task",
                serde_json::json!({"description":"Achar o bug","subagent_type":"Explore","prompt":"Ache onde o parser falha"}),
                "2026-01-01T10:00:01Z",
            ),
        ]);
        // Outro subagente qualquer na mesma pasta nao e confundido com este.
        std::fs::write(
            subagents.join("agent-outro.jsonl"),
            sidechain(user("outra tarefa", "2026-01-01T10:00:02Z")) + "\n",
        )
        .unwrap();
        std::fs::write(
            subagents.join("agent-a1.jsonl"),
            [
                sidechain(user("Ache onde o parser falha", "2026-01-01T10:00:02Z")),
                sidechain(tool_use(
                    "s1",
                    "in-1",
                    "Grep",
                    serde_json::json!({"pattern":"parse"}),
                    "2026-01-01T10:00:03Z",
                )),
                sidechain(result("in-1", false, "2026-01-01T10:00:04Z")),
                sidechain(tool_use(
                    "s2",
                    "in-2",
                    "Read",
                    serde_json::json!({"file_path":"/src/parser.rs"}),
                    "2026-01-01T10:00:05Z",
                )),
            ]
            .join("\n")
                + "\n",
        )
        .unwrap();
        let mut r = ClaudeTraceReader::default();
        r.poll(&config, sid).unwrap();
        let sub = &r.turns()[0].steps[1];
        assert_eq!(sub.state, SubtaskState::Running);
        let inner: Vec<_> = sub
            .inner
            .iter()
            .map(|s| (s.kind, s.title.as_str(), s.level, s.state))
            .collect();
        assert_eq!(
            inner,
            vec![
                (
                    StepKind::Prompt,
                    "Ache onde o parser falha",
                    0,
                    SubtaskState::Done
                ),
                (StepKind::Tool, "parse", 1, SubtaskState::Done),
                (StepKind::Tool, "parser.rs", 2, SubtaskState::Running),
            ]
        );
        assert!(sub.inner.iter().all(|s| s.id.starts_with("call-1/")));
        std::fs::remove_dir_all(config).ok();
    }

    #[test]
    fn a_finished_subagent_is_found_by_its_agent_id() {
        let mut done: Value =
            serde_json::from_str(&result("call-1", false, "2026-01-01T10:00:09Z")).unwrap();
        done["toolUseResult"] = serde_json::json!({"agentId":"a1","status":"completed"});
        let (config, sid, subagents) = session_dir(&[
            user("procura o bug", "2026-01-01T10:00:00Z"),
            tool_use(
                "m1",
                "call-1",
                "Agent",
                serde_json::json!({"description":"Achar o bug","prompt":"Ache o bug"}),
                "2026-01-01T10:00:01Z",
            ),
            done.to_string(),
        ]);
        // O pedido gravado no arquivo nao bate com o da chamada; vale o agentId.
        std::fs::write(
            subagents.join("agent-a1.jsonl"),
            [
                sidechain(user(
                    "Ache o bug, com contexto extra",
                    "2026-01-01T10:00:02Z",
                )),
                sidechain(tool_use(
                    "s1",
                    "in-1",
                    "Bash",
                    serde_json::json!({"command":"cargo test"}),
                    "2026-01-01T10:00:03Z",
                )),
            ]
            .join("\n")
                + "\n",
        )
        .unwrap();
        let mut r = ClaudeTraceReader::default();
        r.poll(&config, sid).unwrap();
        let sub = &r.turns()[0].steps[1];
        assert_eq!(sub.state, SubtaskState::Done);
        assert_eq!(sub.inner.len(), 2);
        // A ferramenta sem resultado num subagente que ja terminou foi interrompida.
        assert_eq!(sub.inner[1].title, "cargo test");
        assert_eq!(sub.inner[1].state, SubtaskState::Skipped);
        std::fs::remove_dir_all(config).ok();
    }

    #[test]
    fn recent_steps_keeps_the_latest_turns_and_edges_link_columns() {
        let r = read(&[
            user("um", "2026-01-01T10:00:00Z"),
            text("m1", "a", "2026-01-01T10:00:01Z"),
            user("dois", "2026-01-01T10:00:02Z"),
            tool_use("m2", "x", "Read", Value::Null, "2026-01-01T10:00:03Z"),
            tool_use("m2", "y", "Read", Value::Null, "2026-01-01T10:00:03Z"),
            text("m3", "b", "2026-01-01T10:00:04Z"),
        ]);
        let (steps, hidden) = recent_steps(r.turns(), 4);
        assert_eq!(hidden, 1);
        let levels: Vec<usize> = steps.iter().map(|s| s.level).collect();
        assert_eq!(levels, vec![0, 1, 1, 2]);
        assert_eq!(step_edges(&steps), vec![(0, 1), (0, 2), (1, 3), (2, 3)]);

        let (all, hidden) = recent_steps(r.turns(), 50);
        assert_eq!(hidden, 0);
        assert_eq!(all.len(), 6);
        assert_eq!(
            all[2].level, 2,
            "o segundo pedido continua depois do primeiro"
        );
    }

    #[test]
    fn a_huge_turn_keeps_its_prompt_and_latest_steps() {
        let mut lines = vec![user("grande", "2026-01-01T10:00:00Z")];
        for i in 0..10 {
            lines.push(tool_use(
                &format!("m{i}"),
                &format!("t{i}"),
                "Read",
                Value::Null,
                "2026-01-01T10:00:01Z",
            ));
        }
        let r = read(&lines);
        let (steps, _) = recent_steps(r.turns(), 4);
        assert_eq!(steps.len(), 4);
        assert_eq!(steps[0].kind, StepKind::Prompt);
        assert_eq!(steps[1].id, "t7");
        let levels: Vec<usize> = steps.iter().map(|s| s.level).collect();
        assert_eq!(levels, vec![0, 1, 2, 3]);
    }

    #[test]
    fn incomplete_lines_wait_for_the_rest() {
        let line = user("oi", "2026-01-01T10:00:00Z");
        let (a, b) = line.split_at(10);
        let mut r = ClaudeTraceReader::default();
        r.feed(a.as_bytes());
        assert!(r.turns().is_empty());
        r.feed(format!("{b}\n").as_bytes());
        assert_eq!(r.turns().len(), 1);
    }
}
