//! Consumo de tokens de uma sessao de agente, lido dos logs locais da CLI.
//!
//! Hoje cobre o Claude Code: cada aba de agente inicia a conversa com o id da aba (ver
//! [`crate::agent_resume`]), entao o transcript `<config>/projects/*/<id>.jsonl` e exatamente
//! o daquela aba. Cada resposta do modelo grava o uso (`message.usage`) numa linha; respostas
//! divididas em varias linhas repetem o mesmo `message.id`, e so a ultima leitura de cada id
//! conta.
//!
//! A leitura e incremental: guarda a posicao no arquivo e so processa as linhas novas.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::agent_costs::CacheState;
use crate::ui_language::Language;

/// Maximo lido por chamada, para um transcript enorme nao prender a thread de uma vez.
const MAX_READ_PER_POLL: u64 = 8 * 1024 * 1024;

/// Tokens somados de uma sessao.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TokenUsage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    /// Every cache write, whatever its lifetime.
    pub cache_creation: u64,
    /// The part of `cache_creation` kept for 1 hour, which costs more. Histories saved before
    /// this field existed load as zero.
    pub cache_creation_1h: u64,
}

impl TokenUsage {
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_creation
    }

    /// Cache writes kept for 5 minutes.
    pub fn cache_creation_5m(&self) -> u64 {
        self.cache_creation.saturating_sub(self.cache_creation_1h)
    }

    /// Tokens de contexto enviados ao modelo numa chamada (tudo menos a saida).
    pub fn prompt(&self) -> u64 {
        self.input + self.cache_read + self.cache_creation
    }

    pub fn add(&mut self, other: &TokenUsage) {
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_creation += other.cache_creation;
        self.cache_creation_1h += other.cache_creation_1h;
    }
}

/// Resumo do consumo de uma sessao.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionUsage {
    pub totals: TokenUsage,
    /// Respostas do modelo contadas.
    pub responses: usize,
    /// Modelo da resposta mais recente.
    pub model: Option<String>,
    /// Contexto da resposta mais recente (entrada + cache), base para avisos de contexto.
    pub last_prompt: u64,
    /// Context window reported by the CLI. Claude's transcript does not have it; the Orbit status
    /// line does.
    pub context_window: Option<u64>,
    /// Tokens por modelo, base da estimativa de custo (o Claude Code pode trocar de modelo no
    /// meio da sessão). Vazio no Codex.
    pub by_model: BTreeMap<String, TokenUsage>,
    /// Tokens per local day and model, from the time of each response. Claude Code only.
    pub by_day: BTreeMap<NaiveDate, BTreeMap<String, TokenUsage>>,
    /// Prompt cache as of the latest response. Claude Code only.
    pub cache: Option<CacheState>,
}

#[derive(Debug, Deserialize)]
struct Line {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    timestamp: Option<String>,
    #[serde(default, rename = "isSidechain")]
    sidechain: bool,
    #[serde(default)]
    message: Option<Message>,
}

#[derive(Debug, Deserialize)]
struct Message {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    usage: Option<Usage>,
}

#[derive(Debug, Deserialize)]
struct Usage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
    /// The same writes split by lifetime. Older transcripts only have the flat field.
    #[serde(default)]
    cache_creation: Option<CacheCreation>,
}

#[derive(Debug, Default, Deserialize)]
struct CacheCreation {
    #[serde(default)]
    ephemeral_5m_input_tokens: u64,
    #[serde(default)]
    ephemeral_1h_input_tokens: u64,
}

impl Usage {
    fn tokens(&self) -> TokenUsage {
        let split = self.cache_creation.as_ref();
        let (five_min, one_hour) = split.map_or((0, 0), |c| {
            (c.ephemeral_5m_input_tokens, c.ephemeral_1h_input_tokens)
        });
        TokenUsage {
            input: self.input_tokens,
            output: self.output_tokens,
            cache_read: self.cache_read_input_tokens,
            // Whatever the split leaves out counts as a 5-minute write.
            cache_creation: self
                .cache_creation_input_tokens
                .max(five_min.saturating_add(one_hour)),
            cache_creation_1h: one_hour,
        }
    }
}

/// Leitor incremental de um transcript do Claude Code.
#[derive(Debug, Clone, Default)]
pub struct ClaudeUsageReader {
    path: Option<PathBuf>,
    offset: u64,
    /// Fim de linha ainda incompleto da ultima leitura.
    pending: Vec<u8>,
    /// Uso por `message.id`; respostas sem id entram com chave sequencial.
    by_message: HashMap<String, TokenUsage>,
    /// Modelo de cada resposta, pela mesma chave de `by_message`.
    message_model: HashMap<String, String>,
    /// Local day of each response, by the same key.
    message_day: HashMap<String, NaiveDate>,
    order: Vec<String>,
    anonymous: usize,
    model: Option<String>,
    last_prompt: u64,
    cache: Option<CacheState>,
}

impl ClaudeUsageReader {
    /// Procura o transcript da sessao `session_id` (se ainda nao achou) e le as linhas novas.
    /// Devolve o resumo atual, ou `None` enquanto o transcript nao existir.
    pub fn poll(&mut self, config_dir: &Path, session_id: Uuid) -> Option<SessionUsage> {
        if self.path.is_none() {
            self.path = find_claude_transcript(config_dir, session_id);
        }
        let path = self.path.clone()?;
        let mut file = File::open(&path).ok()?;
        let len = file.metadata().ok()?.len();
        if len < self.offset {
            // Arquivo truncado ou trocado: recomeca do zero.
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

    /// Processa bytes do transcript; linhas incompletas ficam para a proxima chamada.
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
        // Filtro barato antes do JSON: so linhas de resposta com uso interessam.
        if raw.is_empty() || !contains(raw, b"\"usage\"") {
            return;
        }
        let Ok(line) = serde_json::from_slice::<Line>(raw) else {
            return;
        };
        if line.kind != "assistant" {
            return;
        }
        let Some(message) = line.message else {
            return;
        };
        let Some(usage) = message.usage else {
            return;
        };
        let usage = usage.tokens();
        if usage.total() == 0 {
            // Respostas sinteticas (erros locais, interrupcoes) gravam uso zerado.
            return;
        }
        let key = message.id.unwrap_or_else(|| {
            self.anonymous += 1;
            format!("#{}", self.anonymous)
        });
        if self.by_message.insert(key.clone(), usage).is_none() {
            self.order.push(key.clone());
        }
        if let Some(model) = message.model.filter(|m| !m.starts_with('<')) {
            self.message_model.insert(key.clone(), model.clone());
            self.model = Some(model);
        }
        self.last_prompt = usage.prompt();
        let at = line.timestamp.and_then(|t| t.parse::<DateTime<Utc>>().ok());
        if let Some(at) = at {
            // The first line of a response fixes its day.
            self.message_day
                .entry(key.clone())
                .or_insert_with(|| at.with_timezone(&Local).date_naive());
        }
        // A subagent has its own cache.
        if !line.sidechain {
            if let Some(at) = at {
                self.cache = CacheState::after_response(self.cache.as_ref(), &usage, at);
            }
        }
    }

    /// The transcript being read, once found.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn summary(&self) -> SessionUsage {
        let mut totals = TokenUsage::default();
        let mut by_model: BTreeMap<String, TokenUsage> = BTreeMap::new();
        let mut by_day: BTreeMap<NaiveDate, BTreeMap<String, TokenUsage>> = BTreeMap::new();
        for (key, usage) in &self.by_message {
            totals.add(usage);
            let model = self
                .message_model
                .get(key)
                .cloned()
                .unwrap_or_else(|| "?".to_string());
            if let Some(day) = self.message_day.get(key) {
                let models = by_day.entry(*day).or_default();
                models.entry(model.clone()).or_default().add(usage);
            }
            by_model.entry(model).or_default().add(usage);
        }
        SessionUsage {
            totals,
            responses: self.order.len(),
            model: self.model.clone(),
            last_prompt: self.last_prompt,
            context_window: None,
            by_model,
            by_day,
            cache: self.cache,
        }
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// Caminho do transcript do Claude Code para `session_id`, em qualquer pasta de projeto.
pub fn find_claude_transcript(config_dir: &Path, session_id: Uuid) -> Option<PathBuf> {
    let file_name = format!("{session_id}.jsonl");
    std::fs::read_dir(config_dir.join("projects"))
        .ok()?
        .flatten()
        .map(|project| project.path().join(&file_name))
        .find(|path| path.is_file())
}

/// Janela de contexto padrao dos modelos do Claude Code.
pub const DEFAULT_CONTEXT_WINDOW: u64 = 200_000;
/// Janela estendida (modelos com contexto de 1 milhao).
pub const EXTENDED_CONTEXT_WINDOW: u64 = 1_000_000;
/// Uso do contexto da resposta mais recente.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextUse {
    pub used: u64,
    pub window: u64,
}

impl ContextUse {
    /// Janela pelo nome do modelo: `[1m]` ou `-1m` indicam a estendida, e um uso que ja passou
    /// da padrao so cabe na estendida. O transcript nao grava a janela, entao e uma estimativa.
    pub fn estimate(used: u64, model: Option<&str>) -> Self {
        let extended = model.is_some_and(|m| {
            let m = m.to_ascii_lowercase();
            m.contains("[1m]") || m.ends_with("-1m")
        });
        let window = if extended || used > DEFAULT_CONTEXT_WINDOW {
            EXTENDED_CONTEXT_WINDOW
        } else {
            DEFAULT_CONTEXT_WINDOW
        };
        Self { used, window }
    }

    /// Percentual usado, de 0 a 100.
    pub fn percent(&self) -> u64 {
        if self.window == 0 {
            return 0;
        }
        (self.used.saturating_mul(100) / self.window).min(100)
    }
}

impl SessionUsage {
    /// Contexto da ultima resposta; `None` antes da primeira.
    /// Com a janela informada pela CLI (Codex, Antigravity), usa ela; senão estima pelo modelo.
    pub fn context(&self) -> Option<ContextUse> {
        if self.last_prompt == 0 {
            return None;
        }
        match self.context_window.filter(|w| *w > 0) {
            Some(window) => Some(ContextUse {
                used: self.last_prompt,
                window,
            }),
            None => (self.responses > 0)
                .then(|| ContextUse::estimate(self.last_prompt, self.model.as_deref())),
        }
    }
}

/// Numero curto em portugues: `950`, `12,4 mil`, `3,1 mi`.
pub fn compact_count(n: u64) -> String {
    compact_count_in(crate::i18n::language(), n)
}

/// [`compact_count`] num idioma dado: `12,4 mil` em portugues, `12.4k` em ingles.
pub fn compact_count_in(language: Language, n: u64) -> String {
    let (decimal, thousand, million, space) = match language {
        Language::Portuguese => (',', "mil", "mi", " "),
        Language::English => ('.', "k", "M", ""),
    };
    // Uma casa decimal abaixo de 100 na unidade; inteiro a partir dai.
    let scaled = |n: u64, unit_size: u64, unit: &str| -> String {
        let tenths = (n * 10 + unit_size / 2) / unit_size;
        if tenths >= 1_000 || tenths.is_multiple_of(10) {
            format!("{}{space}{unit}", (n + unit_size / 2) / unit_size)
        } else {
            format!("{}{decimal}{}{space}{unit}", tenths / 10, tenths % 10)
        }
    };
    if n < 1_000 {
        n.to_string()
    } else if (n + 500) / 1_000 < 1_000 {
        scaled(n, 1_000, thousand)
    } else {
        scaled(n, 1_000_000, million)
    }
}

/// Numero inteiro com separador de milhar (`1.234.567`; `1,234,567` em ingles).
pub fn grouped_count(n: u64) -> String {
    grouped_count_in(crate::i18n::language(), n)
}

/// [`grouped_count`] num idioma dado.
pub fn grouped_count_in(language: Language, n: u64) -> String {
    let separator = match language {
        Language::Portuguese => '.',
        Language::English => ',',
    };
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(separator);
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assistant(id: &str, model: &str, input: u64, output: u64, read: u64, create: u64) -> String {
        format!(
            r#"{{"type":"assistant","requestId":"req","message":{{"id":"{id}","model":"{model}","role":"assistant","content":[],"usage":{{"input_tokens":{input},"output_tokens":{output},"cache_read_input_tokens":{read},"cache_creation_input_tokens":{create},"service_tier":"standard"}}}}}}"#
        )
    }

    #[test]
    fn sums_responses_once_per_message_id() {
        let mut reader = ClaudeUsageReader::default();
        let text = [
            r#"{"type":"user","message":{"role":"user","content":"oi"}}"#.to_string(),
            assistant("msg_1", "claude-a", 10, 5, 100, 20),
            // Mesma resposta em outra linha (outro bloco de conteudo): nao soma de novo.
            assistant("msg_1", "claude-a", 10, 7, 100, 20),
            assistant("msg_2", "claude-b", 3, 40, 130, 0),
            assistant("msg_3", "<synthetic>", 0, 0, 0, 0),
        ]
        .join("\n")
            + "\n";
        reader.feed(text.as_bytes());
        let s = reader.summary();
        assert_eq!(s.responses, 2);
        assert_eq!(
            s.totals,
            TokenUsage {
                input: 13,
                output: 47,
                cache_read: 230,
                cache_creation: 20,
                cache_creation_1h: 0,
            }
        );
        assert_eq!(s.model.as_deref(), Some("claude-b"));
        assert_eq!(s.last_prompt, 133);
    }

    fn cached(id: &str, at: &str, usage: &str) -> String {
        format!(
            r#"{{"type":"assistant","timestamp":"{at}","message":{{"id":"{id}","model":"m","usage":{usage}}}}}"#
        ) + "\n"
    }

    #[test]
    fn splits_cache_writes_by_lifetime() {
        let mut reader = ClaudeUsageReader::default();
        for line in [
            cached(
                "a",
                "2026-12-28T00:00:00.000Z",
                r#"{"input_tokens":1,"cache_creation_input_tokens":300,"cache_creation":{"ephemeral_5m_input_tokens":100,"ephemeral_1h_input_tokens":200}}"#,
            ),
            // Only the split is present.
            cached(
                "b",
                "2026-12-28T00:01:00.000Z",
                r#"{"input_tokens":1,"cache_creation":{"ephemeral_1h_input_tokens":50}}"#,
            ),
            // Only the flat field, as older versions wrote it.
            cached(
                "c",
                "2026-12-28T00:02:00.000Z",
                r#"{"input_tokens":1,"cache_creation_input_tokens":40}"#,
            ),
        ] {
            reader.feed(line.as_bytes());
        }
        let totals = reader.summary().totals;
        assert_eq!(totals.cache_creation, 390);
        assert_eq!(totals.cache_creation_1h, 250);
        assert_eq!(totals.cache_creation_5m(), 140);
        assert_eq!(totals.total(), 393);
    }

    #[test]
    fn tracks_the_cache_of_the_main_conversation() {
        let mut reader = ClaudeUsageReader::default();
        assert_eq!(reader.summary().cache, None);
        let write = r#"{"input_tokens":1,"cache_creation_input_tokens":70,"cache_creation":{"ephemeral_1h_input_tokens":70}}"#;
        reader.feed(cached("a", "2026-12-28T00:00:00.000Z", write).as_bytes());
        let read = r#"{"input_tokens":1,"cache_read_input_tokens":70}"#;
        reader.feed(cached("b", "2026-12-28T00:10:00.000Z", read).as_bytes());
        let subagent = cached(
            "c",
            "2026-12-28T00:20:00.000Z",
            r#"{"input_tokens":1,"cache_creation_input_tokens":9}"#,
        )
        .replace(r#""type""#, r#""isSidechain":true,"type""#);
        reader.feed(subagent.as_bytes());
        let cache = reader.summary().cache.unwrap();
        assert_eq!((cache.ttl_secs, cache.cached_tokens), (3600, 70));
        assert_eq!(
            cache.last_activity,
            "2026-12-28T00:10:00Z".parse::<DateTime<Utc>>().unwrap()
        );
    }

    #[test]
    fn incomplete_lines_wait_for_the_rest() {
        let mut reader = ClaudeUsageReader::default();
        let line = assistant("msg_1", "m", 1, 2, 3, 4) + "\n";
        let (a, b) = line.as_bytes().split_at(30);
        reader.feed(a);
        assert_eq!(reader.summary().responses, 0);
        reader.feed(b);
        assert_eq!(reader.summary().totals.total(), 10);
    }

    #[test]
    fn polls_the_transcript_incrementally() {
        let dir = std::env::temp_dir().join(format!("orbit-usage-{}", Uuid::new_v4()));
        let project = dir.join("projects").join("-tmp-demo");
        std::fs::create_dir_all(&project).unwrap();
        let sid = Uuid::new_v4();
        let mut reader = ClaudeUsageReader::default();
        assert!(reader.poll(&dir, sid).is_none());

        let path = project.join(format!("{sid}.jsonl"));
        std::fs::write(&path, assistant("msg_1", "m", 1, 1, 0, 0) + "\n").unwrap();
        assert_eq!(reader.poll(&dir, sid).unwrap().totals.total(), 2);

        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(f, "{}", assistant("msg_2", "m", 5, 5, 0, 0)).unwrap();
        drop(f);
        let s = reader.poll(&dir, sid).unwrap();
        assert_eq!(s.totals.total(), 12);
        assert_eq!(s.responses, 2);

        // Arquivo reescrito menor: recomeca.
        std::fs::write(&path, assistant("msg_9", "m", 2, 0, 0, 0) + "\n").unwrap();
        assert_eq!(reader.poll(&dir, sid).unwrap().totals.total(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn context_window_estimate_and_warning_level() {
        let small = ContextUse::estimate(50_000, Some("claude-sonnet-x"));
        assert_eq!(small.window, DEFAULT_CONTEXT_WINDOW);
        assert_eq!(small.percent(), 25);
        let near = ContextUse::estimate(165_000, None);
        assert_eq!(near.percent(), 82);
        // Passou da janela padrao: so pode ser a estendida.
        assert_eq!(
            ContextUse::estimate(250_000, None).window,
            EXTENDED_CONTEXT_WINDOW
        );
        assert_eq!(
            ContextUse::estimate(10, Some("claude-opus-x[1m]")).window,
            EXTENDED_CONTEXT_WINDOW
        );
        assert_eq!(ContextUse { used: 5, window: 0 }.percent(), 0);
        assert_eq!(SessionUsage::default().context(), None);
    }

    #[test]
    fn formats_counts() {
        assert_eq!(compact_count(950), "950");
        assert_eq!(compact_count(1_000), "1 mil");
        assert_eq!(compact_count(12_430), "12,4 mil");
        assert_eq!(compact_count(99_940), "99,9 mil");
        assert_eq!(compact_count(123_600), "124 mil");
        assert_eq!(compact_count(999_499), "999 mil");
        assert_eq!(compact_count(999_500), "1 mi");
        assert_eq!(compact_count(3_140_000), "3,1 mi");
        assert_eq!(compact_count(250_000_000), "250 mi");
        assert_eq!(grouped_count(0), "0");
        assert_eq!(grouped_count(1_234_567), "1.234.567");
        assert_eq!(grouped_count(999), "999");
    }

    #[test]
    fn formats_counts_in_english() {
        let en = Language::English;
        assert_eq!(compact_count_in(en, 950), "950");
        assert_eq!(compact_count_in(en, 1_000), "1k");
        assert_eq!(compact_count_in(en, 12_430), "12.4k");
        assert_eq!(compact_count_in(en, 314_000), "314k");
        assert_eq!(compact_count_in(en, 999_500), "1M");
        assert_eq!(compact_count_in(en, 3_140_000), "3.1M");
        assert_eq!(grouped_count_in(en, 1_234_567), "1,234,567");
        assert_eq!(grouped_count_in(Language::Portuguese, 6_300), "6.300");
    }
}

#[cfg(test)]
mod by_day_tests {
    use super::*;

    #[test]
    fn responses_are_split_by_the_local_day_of_their_time() {
        let line = |id: &str, at: &str| {
            format!(
                r#"{{"type":"assistant","timestamp":"{at}","message":{{"id":"{id}","model":"m","usage":{{"input_tokens":10}}}}}}"#
            ) + "\n"
        };
        let mut reader = ClaudeUsageReader::default();
        reader.feed(line("a", "2026-12-01T12:00:00Z").as_bytes());
        reader.feed(line("b", "2026-12-03T12:00:00Z").as_bytes());
        reader.feed(line("a", "2026-12-03T12:00:00Z").as_bytes());
        let days: Vec<u64> = reader
            .summary()
            .by_day
            .values()
            .map(|models| models.values().map(TokenUsage::total).sum())
            .collect();
        assert_eq!(days, vec![10, 10]);
    }
}
