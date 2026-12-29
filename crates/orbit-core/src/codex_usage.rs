//! Consumo de tokens de uma sessão do Codex CLI, lido do rollout local.
//!
//! O Codex grava cada conversa em `$CODEX_HOME/sessions/AAAA/MM/DD/rollout-*.jsonl`
//! (`~/.codex` quando `CODEX_HOME` não existe). A primeira linha (`session_meta`) traz o
//! diretório de trabalho e o horário de início; eventos `token_count` trazem o uso acumulado
//! da conversa. Diferente do Claude Code, o Codex não aceita um id escolhido pelo Orbit, então
//! a aba é ligada ao primeiro rollout criado depois que ela abriu, no mesmo diretório, que
//! nenhuma outra aba já pegou.
//!
//! Na contagem da OpenAI os tokens em cache vêm dentro de `input_tokens`; aqui eles são
//! separados para caber em [`TokenUsage`].

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Local, NaiveDate, Utc};
use serde::Deserialize;

use crate::agent_usage::{SessionUsage, TokenUsage};

const MAX_READ_PER_POLL: u64 = 8 * 1024 * 1024;
/// A primeira linha embute o prompt de sistema (dezenas de KB nas versões novas).
const MAX_META_LINE: u64 = 1024 * 1024;
/// Folga entre o horário em que o Orbit abriu a aba e o que o Codex grava.
const CLOCK_SLACK_SECS: i64 = 5;

/// Pasta do Codex: `$CODEX_HOME` ou `~/.codex`.
pub fn codex_home() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CODEX_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    directories::BaseDirs::new().map(|b| b.home_dir().join(".codex"))
}

#[derive(Debug, Deserialize)]
struct Line {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    payload: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct SessionMeta {
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    timestamp: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct CodexTokens {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    cached_input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    total_tokens: u64,
}

impl CodexTokens {
    fn to_usage(&self) -> TokenUsage {
        let cached = self.cached_input_tokens.min(self.input_tokens);
        TokenUsage {
            input: self.input_tokens - cached,
            output: self.output_tokens,
            cache_read: cached,
            cache_creation: 0,
            cache_creation_1h: 0,
        }
    }
}

#[derive(Debug, Deserialize)]
struct TokenInfo {
    #[serde(default)]
    total_token_usage: CodexTokens,
    #[serde(default)]
    last_token_usage: Option<CodexTokens>,
    #[serde(default)]
    model_context_window: Option<u64>,
}

/// Leitor incremental do rollout de uma aba do Codex.
#[derive(Debug, Clone, Default)]
pub struct CodexUsageReader {
    path: Option<PathBuf>,
    offset: u64,
    pending: Vec<u8>,
    totals: TokenUsage,
    last_total_tokens: Option<u64>,
    responses: usize,
    model: Option<String>,
    last_prompt: u64,
    context_window: Option<u64>,
}

impl CodexUsageReader {
    /// Leitor de uma conversa retomada, cujo rollout é mais antigo que a aba.
    pub fn for_conversation(codex_home: &Path, id: &str) -> Self {
        Self {
            path: crate::agent_conversations::find_codex_file(codex_home, id)
                // Comprimido: o Codex volta ao arquivo normal na próxima mensagem.
                .filter(|p| p.extension().is_some_and(|e| e == "jsonl")),
            ..Self::default()
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Acha o rollout da aba (se ainda não achou) e lê as linhas novas. `claimed` são os
    /// rollouts já ligados a outras abas; o que esta aba pegar entra no conjunto.
    pub fn poll(
        &mut self,
        codex_home: &Path,
        cwd: &Path,
        launched_at: DateTime<Utc>,
        claimed: &mut HashSet<PathBuf>,
    ) -> Option<SessionUsage> {
        if self.path.is_none() {
            let found = find_codex_rollout(codex_home, cwd, launched_at, claimed)?;
            claimed.insert(found.clone());
            self.path = Some(found);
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
        Some(self.summary())
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
        let Some(last_newline) = self.pending.iter().rposition(|b| *b == b'\n') else {
            return;
        };
        let complete: Vec<u8> = self.pending.drain(..=last_newline).collect();
        for raw in complete.split(|b| *b == b'\n') {
            self.feed_line(raw);
        }
    }

    fn feed_line(&mut self, raw: &[u8]) {
        let is_turn = contains(raw, b"\"turn_context\"");
        if raw.is_empty() || !(is_turn || contains(raw, b"\"token_count\"")) {
            return;
        }
        let Ok(line) = serde_json::from_slice::<Line>(raw) else {
            return;
        };
        let Some(payload) = line.payload else {
            return;
        };
        if line.kind == "turn_context" {
            if let Some(model) = payload.get("model").and_then(|m| m.as_str()) {
                self.model = Some(model.to_string());
            }
            return;
        }
        if line.kind != "event_msg"
            || payload.get("type").and_then(|t| t.as_str()) != Some("token_count")
        {
            return;
        }
        // `info` nulo é só aviso de limite de uso, sem tokens.
        let Some(info) = payload
            .get("info")
            .filter(|v| !v.is_null())
            .and_then(|v| serde_json::from_value::<TokenInfo>(v.clone()).ok())
        else {
            return;
        };
        let total = info.total_token_usage.total_tokens;
        if self.last_total_tokens == Some(total) {
            // O Codex repete o mesmo evento; só conta quando o acumulado muda.
            return;
        }
        self.last_total_tokens = Some(total);
        self.responses += 1;
        self.totals = info.total_token_usage.to_usage();
        if let Some(last) = info.last_token_usage {
            self.last_prompt = last.input_tokens;
        }
        if info.model_context_window.is_some() {
            self.context_window = info.model_context_window;
        }
    }

    pub fn summary(&self) -> SessionUsage {
        SessionUsage {
            by_day: Default::default(),
            totals: self.totals,
            responses: self.responses,
            model: self.model.clone(),
            last_prompt: self.last_prompt,
            context_window: self.context_window,
            by_model: Default::default(),
            cache: None,
        }
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// Primeiro rollout criado a partir de `launched_at` (com folga) no diretório `cwd`, fora
/// dos já ligados a outras abas.
pub fn find_codex_rollout(
    codex_home: &Path,
    cwd: &Path,
    launched_at: DateTime<Utc>,
    claimed: &HashSet<PathBuf>,
) -> Option<PathBuf> {
    let since = launched_at - Duration::seconds(CLOCK_SLACK_SECS);
    let since_sys: std::time::SystemTime = since.into();
    let first_day = since.with_timezone(&Local).date_naive() - Duration::days(1);
    let last_day = Local::now().date_naive() + Duration::days(1);
    let want_cwd = normalize_dir(cwd);

    let mut best: Option<(DateTime<Utc>, PathBuf)> = None;
    let mut day = first_day;
    while day <= last_day {
        for path in rollouts_of_day(codex_home, day) {
            if claimed.contains(&path) {
                continue;
            }
            let fresh = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .is_ok_and(|m| m >= since_sys);
            if !fresh {
                continue;
            }
            let Some((meta_cwd, started)) = read_session_meta(&path) else {
                continue;
            };
            if started < since || normalize_dir(Path::new(&meta_cwd)) != want_cwd {
                continue;
            }
            if best.as_ref().is_none_or(|(t, _)| started < *t) {
                best = Some((started, path));
            }
        }
        day += Duration::days(1);
    }
    best.map(|(_, p)| p)
}

fn rollouts_of_day(codex_home: &Path, day: NaiveDate) -> Vec<PathBuf> {
    let dir = codex_home
        .join("sessions")
        .join(day.format("%Y").to_string())
        .join(day.format("%m").to_string())
        .join(day.format("%d").to_string());
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("rollout-") && n.ends_with(".jsonl"))
        })
        .collect()
}

/// `(cwd, início)` da linha `session_meta`.
fn read_session_meta(path: &Path) -> Option<(String, DateTime<Utc>)> {
    let file = File::open(path).ok()?;
    let mut first = String::new();
    BufReader::new(file.take(MAX_META_LINE))
        .read_line(&mut first)
        .ok()?;
    let line: Line = serde_json::from_str(first.trim_end()).ok()?;
    if line.kind != "session_meta" {
        return None;
    }
    let meta: SessionMeta = serde_json::from_value(line.payload?).ok()?;
    let started = DateTime::parse_from_rfc3339(meta.timestamp.as_deref()?)
        .ok()?
        .with_timezone(&Utc);
    Some((meta.cwd?, started))
}

fn normalize_dir(path: &Path) -> PathBuf {
    let canonical = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = canonical.to_string_lossy();
    let trimmed = text.trim_end_matches(['/', '\\']);
    if cfg!(windows) {
        PathBuf::from(trimmed.to_lowercase())
    } else {
        PathBuf::from(if trimmed.is_empty() { "/" } else { trimmed })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn token_line(total_in: u64, cached: u64, out: u64, last_in: u64) -> String {
        format!(
            concat!(
                r#"{{"timestamp":"2026-12-12T10:00:00Z","type":"event_msg","payload":{{"type":"token_count","info":{{"#,
                r#""total_token_usage":{{"input_tokens":{},"cached_input_tokens":{},"output_tokens":{},"reasoning_output_tokens":0,"total_tokens":{}}},"#,
                r#""last_token_usage":{{"input_tokens":{},"cached_input_tokens":0,"output_tokens":10,"reasoning_output_tokens":0,"total_tokens":0}},"#,
                r#""model_context_window":258400}},"rate_limits":null}}}}"#,
                "\n"
            ),
            total_in,
            cached,
            out,
            total_in + out,
            last_in
        )
    }

    fn meta_line(cwd: &str, ts: &str) -> String {
        format!(
            "{{\"timestamp\":\"{ts}\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"x\",\"timestamp\":\"{ts}\",\"cwd\":{},\"originator\":\"codex_cli_rs\"}}}}\n",
            serde_json::to_string(cwd).unwrap()
        )
    }

    #[test]
    fn reads_cumulative_usage_model_and_context_window() {
        let mut reader = CodexUsageReader::default();
        let mut text = meta_line("/srv", "2026-12-12T10:00:00Z");
        text.push_str(r#"{"timestamp":"t","type":"turn_context","payload":{"cwd":"/srv","model":"gpt-5.1-codex"}}"#);
        text.push('\n');
        text.push_str(r#"{"timestamp":"t","type":"event_msg","payload":{"type":"token_count","info":null,"rate_limits":{}}}"#);
        text.push('\n');
        text.push_str(&token_line(1_000, 400, 50, 1_000));
        text.push_str(&token_line(1_000, 400, 50, 1_000));
        let second = token_line(3_000, 2_000, 120, 2_000);
        let (a, b) = second.split_at(40);
        reader.feed(text.as_bytes());
        reader.feed(a.as_bytes());
        assert_eq!(reader.summary().responses, 1);
        reader.feed(b.as_bytes());

        let s = reader.summary();
        assert_eq!(s.responses, 2);
        assert_eq!(s.model.as_deref(), Some("gpt-5.1-codex"));
        assert_eq!(s.totals.input, 1_000);
        assert_eq!(s.totals.cache_read, 2_000);
        assert_eq!(s.totals.output, 120);
        assert_eq!(s.totals.total(), 3_120);
        assert_eq!(s.last_prompt, 2_000);
        assert_eq!(s.context_window, Some(258_400));
    }

    #[test]
    fn links_tab_to_first_unclaimed_rollout_in_same_cwd() {
        let home = std::env::temp_dir().join(format!("orbit-codex-{}", uuid::Uuid::new_v4()));
        let work = home.join("proj");
        let other = home.join("other");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&other).unwrap();

        let launched = Utc::now();
        let day = launched.with_timezone(&Local).date_naive();
        let dir = home
            .join("sessions")
            .join(day.format("%Y").to_string())
            .join(day.format("%m").to_string())
            .join(day.format("%d").to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let ts = |secs: i64| (launched + Duration::seconds(secs)).to_rfc3339();
        let write = |name: &str, cwd: &Path, at: String| {
            let p = dir.join(name);
            std::fs::write(&p, meta_line(&cwd.to_string_lossy(), &at)).unwrap();
            p
        };
        let old = write("rollout-old.jsonl", &work, ts(-600));
        let elsewhere = write("rollout-b.jsonl", &other, ts(1));
        let first = write("rollout-c.jsonl", &work, ts(2));
        let second = write("rollout-d.jsonl", &work, ts(3));
        std::fs::write(dir.join("notes.txt"), "x").unwrap();

        let mut claimed = HashSet::new();
        assert_eq!(
            find_codex_rollout(&home, &work, launched, &claimed),
            Some(first.clone())
        );
        claimed.insert(first);
        assert_eq!(
            find_codex_rollout(&home, &work, launched, &claimed),
            Some(second)
        );
        assert_eq!(
            find_codex_rollout(&home, &other, launched, &claimed),
            Some(elsewhere)
        );
        let later = launched + Duration::seconds(3600);
        assert_eq!(find_codex_rollout(&home, &work, later, &claimed), None);
        assert!(old.exists());

        let mut reader = CodexUsageReader::default();
        let mut claimed2 = HashSet::new();
        let usage = reader.poll(&home, &work, launched, &mut claimed2).unwrap();
        assert_eq!(usage.responses, 0);
        assert_eq!(reader.path(), Some(dir.join("rollout-c.jsonl").as_path()));
        assert_eq!(claimed2.len(), 1);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn session_meta_needs_valid_first_line() {
        let dir = std::env::temp_dir().join(format!("orbit-codex-meta-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("rollout-x.jsonl");
        std::fs::write(&p, "not json\n").unwrap();
        assert!(read_session_meta(&p).is_none());
        std::fs::write(&p, meta_line("/a", "2026-12-12T10:00:00-03:00")).unwrap();
        let (cwd, at) = read_session_meta(&p).unwrap();
        assert_eq!(cwd, "/a");
        assert_eq!(at, Utc.with_ymd_and_hms(2026, 12, 12, 13, 0, 0).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
