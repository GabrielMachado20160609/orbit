//! Execucao de uma sessao do Claude Code lida do transcript local, para o grafo da aba.
//!
//! O transcript `<config>/projects/*/<id>.jsonl` (ver [`crate::agent_usage`]) grava cada
//! pedido do usuario, cada resposta do modelo e cada resultado de ferramenta. Daqui sai a
//! sequencia de passos de cada pedido: o pedido, os lotes de chamadas de ferramenta (as
//! chamadas de uma mesma resposta rodam em paralelo), os subagentes e a resposta final.
//!
//! A leitura e incremental, como a do consumo de tokens.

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
}

impl ClaudeTraceReader {
    /// Procura o transcript (se ainda nao achou) e le as linhas novas. Devolve os pedidos
    /// lidos ate agora, ou `None` enquanto o transcript nao existir.
    pub fn poll(&mut self, config_dir: &Path, session_id: Uuid) -> Option<&[TraceTurn]> {
        if self.path.is_none() {
            self.path = find_claude_transcript(config_dir, session_id);
        }
        let path = self.path.clone()?;
        let mut file = File::open(&path).ok()?;
        let len = file.metadata().ok()?.len();
        if len < self.offset {
            *self = Self {
                path: Some(path),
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
        Some(&self.turns)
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
        if line.is_sidechain {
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
        match line.kind.as_str() {
            "user" => self.feed_user(message, at, line.is_meta),
            "assistant" => self.feed_assistant(message, at),
            _ => {}
        }
    }

    fn feed_user(&mut self, message: Msg, at: Option<DateTime<Utc>>, is_meta: bool) {
        let blocks = match message.content {
            Some(Value::String(text)) => vec![Value::String(text)],
            Some(Value::Array(blocks)) => blocks,
            _ => return,
        };
        let mut prompt: Option<String> = None;
        for block in blocks {
            if block.get("type").and_then(Value::as_str) == Some("tool_result") {
                self.finish_tool(&block, at);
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

    fn finish_tool(&mut self, block: &Value, at: Option<DateTime<Utc>>) {
        let Some(id) = block.get("tool_use_id").and_then(Value::as_str) else {
            return;
        };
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
    }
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
