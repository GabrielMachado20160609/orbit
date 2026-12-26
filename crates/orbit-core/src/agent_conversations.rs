//! Conversas antigas dos agentes, lidas dos arquivos que cada CLI guarda neste computador.
//!
//! - **Claude Code**: `<config>/projects/<projeto>/<uuid>.jsonl`.
//! - **Codex**: `$CODEX_HOME/sessions/AAAA/MM/DD/rollout-*.jsonl`; depois de uma semana parada a
//!   conversa pode virar `.jsonl.zst`. Os nomes dados com `/rename` ficam em
//!   `session_index.jsonl`.
//! - **Gemini**: `~/.gemini/tmp/<projeto>/chats/session-*.jsonl` (até a versão 0.38, um `.json`
//!   só). A pasta do projeto vem de `.project_root` ou de `projects.json`; nas versões antigas o
//!   nome é o SHA-256 dela.
//! - **Antigravity**: o arquivo da conversa não é um formato público. O Orbit guarda o que a linha
//!   de status informa (id, título e pasta) em `<config>/agent-conversations.json`, então só
//!   conhece as conversas que passaram por ele.
//! - **GitHub Copilot**: `~/.copilot/session-state/<id>/events.jsonl` (ou `$COPILOT_HOME`).
//! - **Qwen Code**: `~/.qwen/projects/<projeto>/chats/<id>.jsonl` (ou `$QWEN_RUNTIME_DIR` /
//!   `$QWEN_HOME`), pulando sidecars `*.ledger.jsonl`.
//!
//! Tudo aqui é só leitura dos arquivos das CLIs. Linhas que não se entende são puladas, porque os
//! formatos mudam entre versões.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::agent::AgentKind;
use crate::text_fold::{fold, fold_char};

pub mod chat;

/// Conversas mais recentes lidas de cada agente.
const MAX_PER_AGENT: usize = 400;
/// Linhas do começo do arquivo lidas à procura da pasta e do primeiro pedido.
const MAX_HEAD_LINES: usize = 400;
const MAX_HEAD_BYTES: u64 = 4 * 1024 * 1024;
/// Fim do arquivo lido à procura do título e do último pedido.
const TAIL_BYTES: u64 = 128 * 1024;
/// Documento `.json` do Gemini antigo, lido inteiro.
const MAX_JSON_BYTES: u64 = 64 * 1024 * 1024;
/// Uma linha maior que isto é saída de ferramenta, não conversa.
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
const TITLE_CHARS: usize = 160;
const SNIPPET_CHARS: usize = 120;
/// Folga entre o horário em que o Orbit abriu a aba e o que a CLI grava.
const CLOCK_SLACK_SECS: i64 = 5;

/// Uma conversa que dá para retomar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    pub agent: AgentKind,
    /// Id que a CLI aceita para retomar.
    pub id: String,
    /// Pasta em que a conversa começou; é nela que a CLI precisa abrir.
    pub cwd: PathBuf,
    /// Nome dado à conversa, ou o primeiro pedido.
    pub title: String,
    /// Último pedido, quando é diferente do título.
    pub last_prompt: Option<String>,
    pub branch: Option<String>,
    pub updated: DateTime<Utc>,
    /// Arquivo com o texto; vazio no Antigravity.
    pub file: Option<PathBuf>,
}

/// Onde procurar.
#[derive(Debug, Clone, Default)]
pub struct Sources {
    /// `~/.claude`.
    pub claude: Option<PathBuf>,
    /// `~/.codex`.
    pub codex: Option<PathBuf>,
    /// `~/.gemini`.
    pub gemini: Option<PathBuf>,
    /// `~/.gemini/antigravity-cli`.
    pub agy: Option<PathBuf>,
    /// `~/.copilot`.
    pub copilot: Option<PathBuf>,
    /// `~/.qwen`.
    pub qwen: Option<PathBuf>,
    /// Pasta de configuração do Orbit, com as conversas vistas do Antigravity.
    pub orbit: Option<PathBuf>,
    /// Pastas abertas no Orbit, para reconhecer as do Gemini antigo, que grava só o SHA-256.
    pub folders: Vec<PathBuf>,
}

impl Sources {
    /// Pastas das CLIs deste computador.
    pub fn detect(orbit_config: &Path, folders: Vec<PathBuf>) -> Self {
        Self {
            claude: crate::agent_resume::claude_config_dir(),
            codex: crate::codex_usage::codex_home(),
            gemini: gemini_dir(),
            agy: crate::agent_costs::agy_config_dir(),
            copilot: copilot_home(),
            qwen: qwen_home(),
            orbit: Some(orbit_config.to_path_buf()),
            folders,
        }
    }

    /// Lê o Claude de `dir`, quando o projeto aponta outra pasta de configuração.
    pub fn with_claude_dir(mut self, dir: Option<PathBuf>) -> Self {
        if dir.is_some() {
            self.claude = dir;
        }
        self
    }
}

/// Pasta do Gemini CLI: `.gemini` na pasta do usuário, ou na que `GEMINI_CLI_HOME` indicar.
pub fn gemini_dir() -> Option<PathBuf> {
    let home = std::env::var_os("GEMINI_CLI_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()))?;
    let nested = home.join(".gemini");
    // Quem aponta a variável direto para a pasta do Gemini também funciona.
    if !nested.is_dir() && home.join("tmp").is_dir() && home.join("settings.json").is_file() {
        return Some(home);
    }
    Some(nested)
}

/// Pasta do GitHub Copilot CLI: `COPILOT_HOME`, ou `.copilot` na pasta do usuário.
pub fn copilot_home() -> Option<PathBuf> {
    std::env::var_os("COPILOT_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| directories::BaseDirs::new().map(|b| b.home_dir().join(".copilot")))
}

/// Pasta do Qwen Code CLI: `QWEN_RUNTIME_DIR`, `QWEN_HOME`, ou `.qwen` na pasta do usuário.
pub fn qwen_home() -> Option<PathBuf> {
    std::env::var_os("QWEN_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("QWEN_HOME").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
        .or_else(|| directories::BaseDirs::new().map(|b| b.home_dir().join(".qwen")))
}

/// O id vai para a linha de comando da CLI: só letras, números, `-` e `_`, sem começar por `-`.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && !id.starts_with('-')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Todas as conversas encontradas, da mais recente para a mais antiga.
pub fn list(sources: &Sources) -> Vec<Conversation> {
    let mut all = Vec::new();
    if let Some(dir) = &sources.claude {
        all.extend(list_claude(dir));
    }
    if let Some(dir) = &sources.codex {
        all.extend(list_codex(dir));
    }
    if let Some(dir) = &sources.gemini {
        all.extend(list_gemini(dir, &sources.folders));
    }
    if let Some(dir) = &sources.orbit {
        all.extend(list_agy(dir, sources.agy.as_deref()));
    }
    if let Some(dir) = &sources.copilot {
        all.extend(list_copilot(dir));
    }
    if let Some(dir) = &sources.qwen {
        all.extend(list_qwen(dir));
    }
    all.retain(|c| valid_id(&c.id) && !c.title.is_empty());
    all.sort_by_key(|c| std::cmp::Reverse(c.updated));
    let mut seen = HashSet::new();
    all.retain(|c| seen.insert((c.agent, c.id.clone())));
    all
}

// ---------------------------------------------------------------------------------------------
// Leitura
// ---------------------------------------------------------------------------------------------

/// Arquivos mais recentes primeiro, no máximo [`MAX_PER_AGENT`].
fn newest(files: impl IntoIterator<Item = PathBuf>) -> Vec<(PathBuf, DateTime<Utc>)> {
    let mut dated: Vec<(PathBuf, SystemTime)> = files
        .into_iter()
        .filter_map(|p| {
            let modified = fs::metadata(&p).and_then(|m| m.modified()).ok()?;
            Some((p, modified))
        })
        .collect();
    dated.sort_by_key(|(_, m)| std::cmp::Reverse(*m));
    dated.truncate(MAX_PER_AGENT);
    dated.into_iter().map(|(p, m)| (p, m.into())).collect()
}

fn is_zst(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "zst")
}

/// Linhas do arquivo, descomprimindo `.zst`.
fn open_lines(path: &Path) -> Option<Box<dyn BufRead>> {
    let file = File::open(path).ok()?;
    if is_zst(path) {
        let decoder = ruzstd::decoding::StreamingDecoder::new(BufReader::new(file)).ok()?;
        return Some(Box::new(BufReader::new(decoder)));
    }
    Some(Box::new(BufReader::new(file)))
}

/// Passa cada linha JSON por `visit` até ele devolver `false` ou o limite acabar.
fn visit_head(path: &Path, mut visit: impl FnMut(&Value) -> bool) {
    let Some(lines) = open_lines(path) else {
        return;
    };
    let mut lines = lines.take(MAX_HEAD_BYTES);
    let mut raw = Vec::new();
    for _ in 0..MAX_HEAD_LINES {
        raw.clear();
        match lines.read_until(b'\n', &mut raw) {
            Ok(n) if n > 0 => {}
            _ => return,
        }
        if let Ok(value) = serde_json::from_slice::<Value>(&raw) {
            if !visit(&value) {
                return;
            }
        }
    }
}

/// Linhas JSON do fim do arquivo, da última para a primeira. Vazio num `.zst`, que só se lê do
/// começo.
fn tail_values(path: &Path) -> Vec<Value> {
    if is_zst(path) {
        return Vec::new();
    }
    let read = || -> io::Result<(Vec<u8>, bool)> {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        let start = len.saturating_sub(TAIL_BYTES);
        file.seek(SeekFrom::Start(start))?;
        let mut buf = Vec::new();
        file.take(TAIL_BYTES).read_to_end(&mut buf)?;
        Ok((buf, start > 0))
    };
    let Ok((buf, cut)) = read() else {
        return Vec::new();
    };
    let mut lines: Vec<&[u8]> = buf.split(|b| *b == b'\n').collect();
    if cut && !lines.is_empty() {
        lines.remove(0);
    }
    lines
        .into_iter()
        .rev()
        .filter_map(|l| serde_json::from_slice(l).ok())
        .collect()
}

fn text_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Texto de um conteúdo que pode ser uma string ou uma lista de blocos `{text}`.
fn content_text(content: &Value) -> Option<String> {
    match content {
        Value::String(s) => Some(s.clone()),
        Value::Array(blocks) => {
            let parts: Vec<&str> = blocks
                .iter()
                .filter(|b| {
                    b.get("type")
                        .and_then(Value::as_str)
                        .is_none_or(|t| t == "text")
                })
                .filter_map(|b| b.as_str().or_else(|| b.get("text").and_then(Value::as_str)))
                .collect();
            (!parts.is_empty()).then(|| parts.join("\n"))
        }
        Value::Object(_) => content
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_string),
        _ => None,
    }
}

/// Uma linha, sem espaços repetidos nem caracteres de controle, cortada em `max` caracteres.
fn one_line(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut count = 0;
    for word in text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
    {
        if count > 0 {
            out.push(' ');
            count += 1;
        }
        for c in word.chars() {
            if count >= max {
                out.push('…');
                return out;
            }
            out.push(c);
            count += 1;
        }
    }
    out
}

/// Um pedido escrito pela pessoa. As CLIs gravam como mensagem do usuário também o contexto que
/// elas mesmas montam (`<environment_context>`, instruções do AGENTS.md) e comandos com `/`.
fn as_prompt(text: &str) -> Option<String> {
    let text = text.trim();
    let generated = text.is_empty()
        || text.starts_with('<')
        || text.starts_with('/')
        || text.starts_with("Caveat:")
        || text.starts_with("# AGENTS.md instructions")
        || text.starts_with("[Request interrupted");
    (!generated).then(|| one_line(text, TITLE_CHARS))
}

/// Nome mostrado (o da conversa ou o primeiro pedido) e o último pedido, se for outro.
fn display_names(
    title: Option<String>,
    first: Option<String>,
    last: Option<String>,
) -> Option<(String, Option<String>)> {
    let title = title.map(|t| one_line(&t, TITLE_CHARS)).or(first)?;
    let last = last.filter(|l| *l != title);
    Some((title, last))
}

// ---------------------------------------------------------------------------------------------
// Claude Code
// ---------------------------------------------------------------------------------------------

/// Pedido da pessoa numa linha do transcript do Claude Code.
fn claude_prompt(line: &Value) -> Option<String> {
    if line.get("type").and_then(Value::as_str) != Some("user")
        || line.get("isMeta").and_then(Value::as_bool) == Some(true)
        || line.get("isCompactSummary").and_then(Value::as_bool) == Some(true)
    {
        return None;
    }
    as_prompt(&content_text(line.get("message")?.get("content")?)?)
}

/// Nome da conversa: o do `/rename` vence o que o Claude Code gerou.
fn claude_title(lines: &[Value]) -> Option<String> {
    let find = |kind: &str, key: &str| {
        lines
            .iter()
            .filter(|l| l.get("type").and_then(Value::as_str) == Some(kind))
            .find_map(|l| text_field(l, key))
            .map(str::to_string)
    };
    find("custom-title", "customTitle")
        .or_else(|| find("ai-title", "aiTitle"))
        .or_else(|| find("summary", "summary"))
}

fn list_claude(config_dir: &Path) -> Vec<Conversation> {
    let files = read_dirs(&config_dir.join("projects"))
        .into_iter()
        .flat_map(|project| read_files(&project))
        .filter(|p| claude_file_id(p).is_some());
    newest(files)
        .into_iter()
        .filter_map(|(path, updated)| read_claude(path, updated))
        .collect()
}

fn claude_file_id(path: &Path) -> Option<String> {
    if path.extension().is_none_or(|e| e != "jsonl") {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    // Só o id de uma conversa: `agent-*.jsonl` é de subagente.
    uuid::Uuid::parse_str(stem).ok()?;
    Some(stem.to_string())
}

fn read_claude(path: PathBuf, updated: DateTime<Utc>) -> Option<Conversation> {
    let id = claude_file_id(&path)?;
    let (mut cwd, mut branch, mut first) = (None, None, None);
    let mut hidden = false;
    visit_head(&path, |line| {
        if cwd.is_none() {
            if let Some(dir) = text_field(line, "cwd") {
                cwd = Some(PathBuf::from(dir));
                branch = text_field(line, "gitBranch").map(str::to_string);
                // Execuções sem tela (`claude -p`, SDK): o Orbit mesmo abre várias para o
                // Orquestrador e para explicar blocos.
                hidden = text_field(line, "entrypoint").is_some_and(|e| e.starts_with("sdk"))
                    || line.get("isSidechain").and_then(Value::as_bool) == Some(true);
            }
        }
        first = claude_prompt(line);
        !hidden && first.is_none()
    });
    if hidden {
        return None;
    }
    let tail = tail_values(&path);
    let last = tail.iter().find_map(claude_prompt);
    let (title, last_prompt) = display_names(claude_title(&tail), first, last)?;
    Some(Conversation {
        agent: AgentKind::Claude,
        id,
        cwd: cwd?,
        title,
        last_prompt,
        branch: branch.filter(|b| b != "HEAD"),
        updated,
        file: Some(path),
    })
}

// ---------------------------------------------------------------------------------------------
// Codex
// ---------------------------------------------------------------------------------------------

/// Id da conversa no nome do rollout: `rollout-AAAA-MM-DDThh-mm-ss-<uuid>.jsonl[.zst]`.
pub fn codex_file_id(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let stem = name
        .strip_suffix(".zst")
        .unwrap_or(name)
        .strip_suffix(".jsonl")?
        .strip_prefix("rollout-")?;
    let id = stem.get(stem.len().checked_sub(36)?..)?;
    uuid::Uuid::parse_str(id).ok()?;
    Some(id.to_string())
}

/// Rollouts guardados, sem repetir a conversa que tem o arquivo normal e o comprimido.
fn codex_files(codex_home: &Path) -> Vec<PathBuf> {
    let mut by_id: HashMap<String, PathBuf> = HashMap::new();
    for year in read_dirs(&codex_home.join("sessions")) {
        for month in read_dirs(&year) {
            for path in read_dirs(&month).iter().flat_map(|day| read_files(day)) {
                let Some(id) = codex_file_id(&path) else {
                    continue;
                };
                if !is_zst(&path) || !by_id.contains_key(&id) {
                    by_id.insert(id, path);
                }
            }
        }
    }
    by_id.into_values().collect()
}

/// Rollout da conversa `id`.
pub fn find_codex_file(codex_home: &Path, id: &str) -> Option<PathBuf> {
    codex_files(codex_home)
        .into_iter()
        .find(|p| codex_file_id(p).as_deref() == Some(id))
}

/// Nomes das conversas; a última linha de cada id vence.
fn codex_names(codex_home: &Path) -> HashMap<String, String> {
    let mut names = HashMap::new();
    let Ok(file) = File::open(codex_home.join("session_index.jsonl")) else {
        return names;
    };
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let Ok(entry) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let (Some(id), Some(name)) =
            (text_field(&entry, "id"), text_field(&entry, "thread_name"))
        {
            names.insert(id.to_string(), name.to_string());
        }
    }
    names
}

/// Mensagem da pessoa num evento do rollout. As versões novas gravam o item pronto
/// (`item_completed`) em vez de `user_message`.
fn codex_event_text(line: &Value, wanted: &str, item_type: &str) -> Option<String> {
    if line.get("type").and_then(Value::as_str) != Some("event_msg") {
        return None;
    }
    let payload = line.get("payload")?;
    match payload.get("type").and_then(Value::as_str)? {
        kind if kind == wanted => text_field(payload, "message").map(str::to_string),
        "item_completed" => {
            let item = payload.get("item")?;
            let kind = item.get("type").and_then(Value::as_str)?;
            if !kind.replace('_', "").eq_ignore_ascii_case(item_type) {
                return None;
            }
            item.get("content")
                .and_then(content_text)
                .or_else(|| text_field(item, "text").map(str::to_string))
        }
        _ => None,
    }
}

fn codex_prompt(line: &Value) -> Option<String> {
    as_prompt(&codex_event_text(line, "user_message", "usermessage")?)
}

fn list_codex(codex_home: &Path) -> Vec<Conversation> {
    let names = codex_names(codex_home);
    newest(codex_files(codex_home))
        .into_iter()
        .filter_map(|(path, updated)| read_codex(path, updated, &names))
        .collect()
}

fn read_codex(
    path: PathBuf,
    updated: DateTime<Utc>,
    names: &HashMap<String, String>,
) -> Option<Conversation> {
    let mut meta: Option<Value> = None;
    let mut first = None;
    let mut hidden = false;
    visit_head(&path, |line| {
        if meta.is_none() {
            if line.get("type").and_then(Value::as_str) != Some("session_meta") {
                return true;
            }
            let payload = line.get("payload").cloned().unwrap_or_default();
            // `exec`, `mcp` e subagentes (um objeto) não são conversas de tela.
            hidden = match payload.get("source") {
                None | Some(Value::Null) => false,
                Some(Value::String(s)) => !matches!(s.as_str(), "cli" | "vscode" | "unknown"),
                Some(_) => true,
            };
            meta = Some(payload);
            return !hidden;
        }
        first = codex_prompt(line);
        first.is_none()
    });
    if hidden {
        return None;
    }
    let meta = meta?;
    let id = text_field(&meta, "id")
        .map(str::to_string)
        .or_else(|| codex_file_id(&path))?;
    let last = tail_values(&path).iter().find_map(codex_prompt);
    let branch = meta
        .get("git")
        .and_then(|g| text_field(g, "branch"))
        .map(str::to_string);
    let (title, last_prompt) = display_names(names.get(&id).cloned(), first, last)?;
    Some(Conversation {
        agent: AgentKind::Codex,
        id,
        cwd: PathBuf::from(text_field(&meta, "cwd")?),
        title,
        last_prompt,
        branch: branch.filter(|b| b != "HEAD"),
        updated,
        file: Some(path),
    })
}

// ---------------------------------------------------------------------------------------------
// Gemini
// ---------------------------------------------------------------------------------------------

/// Pasta de cada projeto em `tmp/`, com o caminho do projeto quando dá para saber.
fn gemini_projects(gemini: &Path, folders: &[PathBuf]) -> Vec<(PathBuf, PathBuf)> {
    let registry: HashMap<String, String> = fs::read_to_string(gemini.join("projects.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| {
            Some(
                v.get("projects")?
                    .as_object()?
                    .iter()
                    .filter_map(|(path, slug)| Some((slug.as_str()?.to_string(), path.clone())))
                    .collect(),
            )
        })
        .unwrap_or_default();
    let hashed: HashMap<String, &PathBuf> = folders
        .iter()
        .map(|f| (sha256_hex(&f.to_string_lossy()), f))
        .collect();
    read_dirs(&gemini.join("tmp"))
        .into_iter()
        .filter_map(|dir| {
            let slot = dir.file_name()?.to_str()?;
            let root = fs::read_to_string(dir.join(".project_root"))
                .ok()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .or_else(|| registry.get(slot).cloned())
                .map(PathBuf::from)
                .or_else(|| hashed.get(slot).map(|f| (*f).clone()))?;
            Some((dir, root))
        })
        .collect()
}

fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn gemini_files(project: &Path) -> Vec<PathBuf> {
    read_files(&project.join("chats"))
        .into_iter()
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            name.starts_with("session-") && (name.ends_with(".jsonl") || name.ends_with(".json"))
        })
        .collect()
}

/// Linhas da conversa: o `.jsonl` como está, ou os dados e as mensagens do `.json` antigo.
fn gemini_values(path: &Path, tail: bool) -> Vec<Value> {
    if path.extension().is_some_and(|e| e == "json") {
        let small = fs::metadata(path).is_ok_and(|m| m.len() <= MAX_JSON_BYTES);
        let Some(mut doc) = small
            .then(|| fs::read(path).ok())
            .flatten()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        else {
            return Vec::new();
        };
        let messages = doc
            .get_mut("messages")
            .and_then(Value::as_array_mut)
            .map(std::mem::take)
            .unwrap_or_default();
        let mut all = vec![doc];
        all.extend(messages);
        if tail {
            all.reverse();
        }
        return all;
    }
    if tail {
        return tail_values(path);
    }
    let mut head = Vec::new();
    visit_head(path, |line| {
        head.push(line.clone());
        gemini_prompt(line).is_none()
    });
    head
}

fn gemini_prompt(line: &Value) -> Option<String> {
    if line.get("type").and_then(Value::as_str) != Some("user") {
        return None;
    }
    let text = content_text(line.get("displayContent").or_else(|| line.get("content"))?)?;
    if text.trim_start().starts_with('?') {
        return None;
    }
    as_prompt(&text)
}

/// Resumo da conversa, no documento ou numa linha `{"$set":{"summary":...}}`.
fn gemini_summary(values: &[Value]) -> Option<String> {
    values
        .iter()
        .find_map(|v| {
            v.get("$set")
                .and_then(|set| text_field(set, "summary"))
                .or_else(|| {
                    v.get("sessionId")
                        .is_some()
                        .then(|| text_field(v, "summary"))
                        .flatten()
                })
        })
        .map(str::to_string)
}

fn list_gemini(gemini: &Path, folders: &[PathBuf]) -> Vec<Conversation> {
    let projects = gemini_projects(gemini, folders);
    let roots: HashMap<&PathBuf, &PathBuf> = projects.iter().map(|(d, r)| (d, r)).collect();
    newest(projects.iter().flat_map(|(dir, _)| gemini_files(dir)))
        .into_iter()
        .filter_map(|(path, updated)| {
            let project = path.parent()?.parent()?.to_path_buf();
            let root = (*roots.get(&project)?).clone();
            read_gemini(path, updated, root)
        })
        .collect()
}

fn read_gemini(path: PathBuf, updated: DateTime<Utc>, root: PathBuf) -> Option<Conversation> {
    let head = gemini_values(&path, false);
    let meta = head.iter().find(|v| v.get("sessionId").is_some())?;
    if text_field(meta, "kind") == Some("subagent") {
        return None;
    }
    let id = text_field(meta, "sessionId")?.to_string();
    let first = head.iter().find_map(gemini_prompt);
    let tail = gemini_values(&path, true);
    let last = tail.iter().find_map(gemini_prompt);
    // Sem nenhum pedido o Gemini se recusa a retomar.
    first.as_ref()?;
    let (title, last_prompt) = display_names(gemini_summary(&tail), first, last)?;
    Some(Conversation {
        agent: AgentKind::Gemini,
        id,
        cwd: root,
        title,
        last_prompt,
        branch: None,
        updated,
        file: Some(path),
    })
}

/// Conversa que o Gemini abriu em `cwd` a partir de `launched_at` e que nenhuma outra aba pegou.
/// Diferente do Claude Code, as versões estáveis não aceitam um id escolhido pelo Orbit.
pub fn find_gemini_started(
    gemini: &Path,
    cwd: &Path,
    launched_at: DateTime<Utc>,
    claimed: &HashSet<String>,
) -> Option<String> {
    let since = launched_at - Duration::seconds(CLOCK_SLACK_SECS);
    let since_sys: SystemTime = since.into();
    let want = same_dir_key(cwd);
    let mut best: Option<(DateTime<Utc>, String)> = None;
    for (dir, root) in gemini_projects(gemini, &[cwd.to_path_buf()]) {
        if same_dir_key(&root) != want {
            continue;
        }
        for path in gemini_files(&dir) {
            if !fs::metadata(&path)
                .and_then(|m| m.modified())
                .is_ok_and(|m| m >= since_sys)
            {
                continue;
            }
            let head = gemini_values(&path, false);
            let Some(meta) = head.iter().find(|v| v.get("sessionId").is_some()) else {
                continue;
            };
            let started = text_field(meta, "startTime")
                .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
                .map(|t| t.with_timezone(&Utc));
            let (Some(id), Some(started)) = (text_field(meta, "sessionId"), started) else {
                continue;
            };
            if started >= since
                && text_field(meta, "kind") != Some("subagent")
                && valid_id(id)
                && !claimed.contains(id)
                && best.as_ref().is_none_or(|(t, _)| started < *t)
            {
                best = Some((started, id.to_string()));
            }
        }
    }
    best.map(|(_, id)| id)
}

fn find_gemini_file(gemini: &Path, id: &str) -> Option<PathBuf> {
    // O nome do arquivo termina com os oito primeiros caracteres do id.
    let short: String = id.chars().take(8).collect();
    read_dirs(&gemini.join("tmp"))
        .iter()
        .flat_map(|dir| gemini_files(dir))
        .find(|p| {
            p.file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.ends_with(&short))
                && {
                    let head = gemini_values(p, false);
                    head.iter().any(|v| text_field(v, "sessionId") == Some(id))
                        && head.iter().any(|v| gemini_prompt(v).is_some())
                }
        })
}

/// Arquivo da conversa `id` do Codex ou do Gemini. O Claude Code avisa por hooks, e o do
/// Antigravity não é documentado.
pub fn conversation_file(sources: &Sources, agent: AgentKind, id: &str) -> Option<PathBuf> {
    if !valid_id(id) {
        return None;
    }
    match agent {
        AgentKind::Codex => find_codex_file(sources.codex.as_deref()?, id),
        AgentKind::Gemini => find_gemini_file(sources.gemini.as_deref()?, id),
        AgentKind::Copilot => find_copilot_file(sources.copilot.as_deref()?, id),
        AgentKind::Qwen => find_qwen_file(sources.qwen.as_deref()?, id),
        AgentKind::Claude | AgentKind::Agy | AgentKind::OpenCode => None,
    }
}

/// O pedido mais recente de uma conversa do Codex, Gemini, Copilot ou Qwen e quando ele foi feito.
pub fn latest_prompt(agent: AgentKind, file: &Path) -> Option<(String, DateTime<Utc>)> {
    let (values, prompt): (_, fn(&Value) -> Option<String>) = match agent {
        AgentKind::Codex => (tail_values(file), codex_prompt),
        AgentKind::Gemini => (gemini_values(file, true), gemini_prompt),
        AgentKind::Copilot => (tail_values(file), copilot_prompt),
        AgentKind::Qwen => (tail_values(file), qwen_prompt),
        AgentKind::Claude | AgentKind::Agy | AgentKind::OpenCode => return None,
    };
    values.iter().find_map(|line| {
        let at = text_field(line, "timestamp")?.parse().ok()?;
        Some((prompt(line)?, at))
    })
}

// ---------------------------------------------------------------------------------------------
// Antigravity
// ---------------------------------------------------------------------------------------------

/// Conversa do Antigravity que passou por uma aba do Orbit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenConversation {
    pub id: String,
    pub cwd: PathBuf,
    #[serde(default)]
    pub title: String,
    pub updated: DateTime<Utc>,
}

fn seen_path(orbit_config: &Path) -> PathBuf {
    orbit_config.join("agent-conversations.json")
}

pub fn load_seen(orbit_config: &Path) -> Vec<SeenConversation> {
    fs::read_to_string(seen_path(orbit_config))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Guarda ou atualiza uma conversa vista. Grava só quando algo muda.
pub fn remember_seen(orbit_config: &Path, seen: SeenConversation) -> io::Result<()> {
    if !valid_id(&seen.id) || seen.title.trim().is_empty() {
        return Ok(());
    }
    let mut all = load_seen(orbit_config);
    all.retain(|c| c.id != seen.id);
    all.push(seen);
    all.sort_by_key(|c| std::cmp::Reverse(c.updated));
    all.truncate(MAX_PER_AGENT);
    let json = serde_json::to_vec_pretty(&all).map_err(io::Error::other)?;
    crate::storage::atomic_write(&seen_path(orbit_config), &json)
}

fn agy_exists(agy: &Path, id: &str) -> bool {
    let dir = agy.join("conversations");
    // Pasta em outro lugar: deixa a própria CLI dizer.
    !dir.is_dir()
        || ["db", "pb"]
            .iter()
            .any(|ext| dir.join(format!("{id}.{ext}")).is_file())
}

fn list_agy(orbit_config: &Path, agy: Option<&Path>) -> Vec<Conversation> {
    load_seen(orbit_config)
        .into_iter()
        .filter(|c| agy.is_none_or(|dir| agy_exists(dir, &c.id)))
        .map(|c| Conversation {
            agent: AgentKind::Agy,
            id: c.id,
            cwd: c.cwd,
            title: one_line(&c.title, TITLE_CHARS),
            last_prompt: None,
            branch: None,
            updated: c.updated,
            file: None,
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// GitHub Copilot
// ---------------------------------------------------------------------------------------------

/// Registro da conversa `id`: `session-state/<id>/events.jsonl`.
fn find_copilot_file(home: &Path, id: &str) -> Option<PathBuf> {
    let file = home.join("session-state").join(id).join("events.jsonl");
    file.is_file().then_some(file)
}

fn copilot_prompt(line: &Value) -> Option<String> {
    if line.get("type").and_then(Value::as_str) != Some("user.message") {
        return None;
    }
    as_prompt(&content_text(line.get("data")?.get("content")?)?)
}

fn list_copilot(home: &Path) -> Vec<Conversation> {
    let files = read_dirs(&home.join("session-state"))
        .into_iter()
        .map(|dir| dir.join("events.jsonl"));
    newest(files)
        .into_iter()
        .filter_map(|(path, updated)| read_copilot(path, updated))
        .collect()
}

fn read_copilot(path: PathBuf, updated: DateTime<Utc>) -> Option<Conversation> {
    let id = path.parent()?.file_name()?.to_str()?.to_string();
    let (mut cwd, mut branch, mut first) = (None, None, None);
    visit_head(&path, |line| {
        if cwd.is_none() {
            if let Some(context) = line.get("data").and_then(|d| d.get("context")) {
                cwd = text_field(context, "cwd").map(PathBuf::from);
                branch = text_field(context, "branch").map(str::to_string);
            }
        }
        first = copilot_prompt(line);
        first.is_none()
    });
    let last = tail_values(&path).iter().find_map(copilot_prompt);
    let (title, last_prompt) = display_names(None, first, last)?;
    Some(Conversation {
        agent: AgentKind::Copilot,
        id,
        cwd: cwd?,
        title,
        last_prompt,
        branch,
        updated,
        file: Some(path),
    })
}

// ---------------------------------------------------------------------------------------------
// Qwen Code
// ---------------------------------------------------------------------------------------------

/// Arquivos de sessão do Qwen Code: `projects/<projeto>/chats/<id>.jsonl` (ignora `*.ledger.jsonl`).
fn qwen_chat_files(home: &Path) -> Vec<PathBuf> {
    read_dirs(&home.join("projects"))
        .into_iter()
        .flat_map(|project| read_files(&project.join("chats")))
        .filter(|path| {
            path.extension().is_some_and(|e| e == "jsonl")
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| !n.ends_with(".ledger.jsonl"))
        })
        .collect()
}

pub(crate) fn find_qwen_file(home: &Path, id: &str) -> Option<PathBuf> {
    if !valid_id(id) {
        return None;
    }
    let name = format!("{id}.jsonl");
    read_dirs(&home.join("projects"))
        .into_iter()
        .map(|project| project.join("chats").join(&name))
        .find(|file| file.is_file())
}

/// Texto de um `ChatRecord.message` (`{ parts: [{ text, thought? }] }` ou `content`),
/// preferindo `systemPayload.displayText` quando o Qwen salvou o texto limpo sem contexto extra.
pub(crate) fn qwen_message_text(line: &Value) -> Option<String> {
    if let Some(display) = line
        .get("systemPayload")
        .and_then(|p| text_field(p, "displayText"))
    {
        return Some(display.to_string());
    }
    let msg = line.get("message")?;
    if let Some(parts) = msg.get("parts").and_then(Value::as_array) {
        let texts: Vec<&str> = parts
            .iter()
            .filter(|part| part.get("thought").and_then(Value::as_bool) != Some(true))
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect();
        if !texts.is_empty() {
            return Some(texts.join("\n"));
        }
    }
    msg.get("content").and_then(content_text)
}

/// `true` quando a linha `user` do Qwen é um pedido da pessoa (direto ou enviado no meio do turno).
pub(crate) fn is_qwen_user_record(line: &Value) -> bool {
    if text_field(line, "type") != Some("user") {
        return false;
    }
    match line.get("subtype") {
        None | Some(Value::Null) => true,
        Some(Value::String(sub)) => sub == "mid_turn_user_message",
        _ => false,
    }
}

fn qwen_prompt(line: &Value) -> Option<String> {
    if !is_qwen_user_record(line) {
        return None;
    }
    as_prompt(&qwen_message_text(line)?)
}

/// Nome da conversa do Qwen Code (`subtype: "custom_title"`): manual vence o gerado automaticamente.
fn qwen_title(lines: &[Value]) -> Option<String> {
    let mut auto = None;
    for line in lines {
        if text_field(line, "type") != Some("system")
            || text_field(line, "subtype") != Some("custom_title")
        {
            continue;
        }
        let Some(payload) = line.get("systemPayload") else {
            continue;
        };
        let Some(title) = text_field(payload, "customTitle") else {
            continue;
        };
        if text_field(payload, "titleSource") == Some("auto") {
            auto.get_or_insert_with(|| title.to_string());
        } else {
            return Some(title.to_string());
        }
    }
    auto
}

fn list_qwen(home: &Path) -> Vec<Conversation> {
    newest(qwen_chat_files(home))
        .into_iter()
        .filter_map(|(path, updated)| read_qwen(path, updated))
        .collect()
}

fn read_qwen(path: PathBuf, updated: DateTime<Utc>) -> Option<Conversation> {
    let fallback_id = path.file_stem()?.to_str()?.to_string();
    let (mut id, mut cwd, mut branch, mut first) = (None, None, None, None);
    let mut is_subagent = false;
    visit_head(&path, |line| {
        if text_field(line, "subtype") == Some("parent_session") {
            is_subagent = true;
            return false;
        }
        if id.is_none() {
            id = text_field(line, "sessionId").map(str::to_string);
        }
        if cwd.is_none() {
            cwd = text_field(line, "cwd").map(PathBuf::from);
        }
        if branch.is_none() {
            branch = text_field(line, "gitBranch").map(str::to_string);
        }
        if first.is_none() {
            first = qwen_prompt(line);
        }
        first.is_none() || cwd.is_none()
    });
    if is_subagent || first.is_none() {
        return None;
    }
    let tail = tail_values(&path);
    let last = tail.iter().find_map(qwen_prompt);
    let (title, last_prompt) = display_names(qwen_title(&tail), first, last)?;
    Some(Conversation {
        agent: AgentKind::Qwen,
        id: id.unwrap_or(fallback_id),
        cwd: cwd?,
        title,
        last_prompt,
        branch,
        updated,
        file: Some(path),
    })
}

// ---------------------------------------------------------------------------------------------
// Existe? / busca no texto
// ---------------------------------------------------------------------------------------------

/// A CLI ainda tem a conversa `id`. Retomar uma que sumiu fecharia a aba com erro.
pub fn exists(sources: &Sources, agent: AgentKind, id: &str) -> bool {
    if !valid_id(id) {
        return false;
    }
    match agent {
        AgentKind::Claude => sources
            .claude
            .as_deref()
            .zip(uuid::Uuid::parse_str(id).ok())
            .is_some_and(|(dir, id)| crate::agent_resume::claude_transcript_exists(dir, id)),
        AgentKind::Codex => sources
            .codex
            .as_deref()
            .is_some_and(|dir| find_codex_file(dir, id).is_some()),
        AgentKind::Gemini => sources
            .gemini
            .as_deref()
            .is_some_and(|dir| find_gemini_file(dir, id).is_some()),
        AgentKind::Agy => sources.agy.as_deref().is_none_or(|dir| agy_exists(dir, id)),
        AgentKind::Copilot => sources
            .copilot
            .as_deref()
            .is_some_and(|dir| find_copilot_file(dir, id).is_some()),
        AgentKind::Qwen => sources
            .qwen
            .as_deref()
            .is_some_and(|dir| find_qwen_file(dir, id).is_some()),
        // O histórico é um banco SQLite, que o Orbit não lê; quem abre a aba pergunta à
        // CLI, em [`crate::opencode_hooks::can_resume`].
        AgentKind::OpenCode => true,
    }
}

/// O que a pessoa ou o agente disse numa linha da conversa.
fn spoken(agent: AgentKind, line: &Value) -> Option<String> {
    match agent {
        AgentKind::Claude => {
            let kind = line.get("type").and_then(Value::as_str)?;
            if !matches!(kind, "user" | "assistant")
                || line.get("isMeta").and_then(Value::as_bool) == Some(true)
            {
                return None;
            }
            content_text(line.get("message")?.get("content")?)
        }
        AgentKind::Codex => codex_event_text(line, "user_message", "usermessage")
            .or_else(|| codex_event_text(line, "agent_message", "agentmessage")),
        AgentKind::Gemini => {
            let kind = line.get("type").and_then(Value::as_str)?;
            matches!(kind, "user" | "gemini")
                .then(|| content_text(line.get("content")?))
                .flatten()
        }
        AgentKind::Copilot => {
            let kind = line.get("type").and_then(Value::as_str)?;
            matches!(kind, "user.message" | "assistant.message")
                .then(|| content_text(line.get("data")?.get("content")?))
                .flatten()
        }
        AgentKind::Qwen => {
            if is_qwen_user_record(line) || text_field(line, "type") == Some("assistant") {
                qwen_message_text(line)
            } else {
                None
            }
        }
        AgentKind::Agy | AgentKind::OpenCode => None,
    }
}

/// Procura uma mensagem com todos os `terms` (já sem acento e em minúsculas, ver
/// [`crate::text_fold::fold`]) no texto da conversa e devolve o trecho. `cancelled` interrompe a
/// leitura quando a busca muda.
pub fn find_text(
    conversation: &Conversation,
    terms: &[String],
    cancelled: &dyn Fn() -> bool,
) -> Option<String> {
    let path = conversation.file.as_deref()?;
    if terms.is_empty() {
        return None;
    }
    let check = |line: &Value| {
        let text = spoken(conversation.agent, line)?;
        if text.trim_start().starts_with('<') {
            return None;
        }
        snippet(&text, terms)
    };
    if path.extension().is_some_and(|e| e == "json") {
        return gemini_values(path, false).iter().find_map(check);
    }
    let mut lines = open_lines(path)?;
    let mut raw = Vec::new();
    loop {
        raw.clear();
        if cancelled() || lines.read_until(b'\n', &mut raw).ok()? == 0 {
            return None;
        }
        if raw.len() > MAX_LINE_BYTES {
            continue;
        }
        let found = serde_json::from_slice::<Value>(&raw)
            .ok()
            .and_then(|line| check(&line));
        if found.is_some() {
            return found;
        }
    }
}

/// Trecho de `text` em volta do primeiro termo, se todos aparecem.
fn snippet(text: &str, terms: &[String]) -> Option<String> {
    let folded = fold(text);
    if !terms.iter().all(|t| folded.contains(t.as_str())) {
        return None;
    }
    // `fold` troca um caractere por um, então a posição em caracteres vale nos dois textos.
    let at = folded[..folded.find(terms[0].as_str())?].chars().count();
    let start = at.saturating_sub(SNIPPET_CHARS / 3);
    let part: String = text.chars().skip(start).take(SNIPPET_CHARS * 2).collect();
    let line = one_line(&part, SNIPPET_CHARS);
    Some(if start > 0 {
        format!("…{line}")
    } else {
        line
    })
}

/// Texto usado na busca rápida: título, último pedido, pasta e branch.
pub fn search_key(conversation: &Conversation) -> String {
    let mut key = conversation.title.clone();
    for extra in [&conversation.last_prompt, &conversation.branch]
        .into_iter()
        .flatten()
    {
        key.push('\n');
        key.push_str(extra);
    }
    key.push('\n');
    key.push_str(&conversation.cwd.to_string_lossy());
    key.chars().map(fold_char).collect()
}

// ---------------------------------------------------------------------------------------------
// Pastas
// ---------------------------------------------------------------------------------------------

fn read_entries(dir: &Path, want_dir: bool) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() == want_dir)
        .collect()
}

fn read_dirs(dir: &Path) -> Vec<PathBuf> {
    read_entries(dir, true)
}

fn read_files(dir: &Path) -> Vec<PathBuf> {
    read_entries(dir, false)
}

/// Chave para comparar pastas: caminho real, sem barra no fim e, no Windows, em minúsculas.
pub fn same_dir_key(path: &Path) -> String {
    let real = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = real.to_string_lossy().replace('\\', "/");
    let text = text.trim_end_matches('/');
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text.to_string()
    }
}

/// `inner` é `outer` ou fica dentro dela.
pub fn is_within(inner: &Path, outer: &Path) -> bool {
    let (inner, outer) = (same_dir_key(inner), same_dir_key(outer));
    inner == outer
        || inner
            .strip_prefix(&outer)
            .is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests;
