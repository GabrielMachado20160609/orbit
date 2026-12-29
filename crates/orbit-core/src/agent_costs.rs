//! Custo e limites de uso das sessões do Claude Code.
//!
//! O Claude Code passa à linha de status, a cada resposta, um JSON com o custo da sessão
//! (`cost.total_cost_usd`, estimado por ele a preço de tabela) e, para quem usa assinatura
//! (Pro, Max, Ultra), quanto da janela de 5 horas e da semana já foi usado
//! (`rate_limits.five_hour` e `rate_limits.seven_day`). É o mesmo dado que o `/usage` mostra.
//!
//! O Orbit abre as abas do Claude com uma linha de status própria (`--settings`), que grava esse
//! JSON em `<config>/agent-status/<aba>.json` e, se o usuário já tinha uma linha de status, passa
//! o JSON adiante para ela. Sem esse dado (leitura desligada ou bloqueada por política), o custo é
//! estimado pelos tokens do transcript com a [`price_for`] tabela de preços.
//!
//! O Antigravity (`agy`) tem uma linha de status parecida, que também aceita `--settings`: o JSON
//! traz o custo (`cost.total_usd`), os tokens e a janela de contexto (`context_window`) e a cota
//! por grupo de modelos (`quota`, com janelas de 5 horas e da semana). O Orbit usa a mesma
//! captura e lê os dois formatos em [`parse_status`].
//!
//! O histórico ([`UsageHistory`]) fica em `<config>/usage-history.json`.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::agent::AgentKind;
use crate::agent_usage::{ContextUse, SessionUsage, TokenUsage};

// ---------------------------------------------------------------------------------------------
// Preços
// ---------------------------------------------------------------------------------------------

/// Preço de tabela em dólares por milhão de tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelPrice {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    /// Cache write kept for 5 minutes: 1.25 times the input price.
    pub cache_write: f64,
    /// Cache write kept for 1 hour: 2 times the input price.
    pub cache_write_1h: f64,
}

const fn price(input: f64, output: f64, cache_read: f64) -> ModelPrice {
    ModelPrice {
        input,
        output,
        cache_read,
        cache_write: input * 1.25,
        cache_write_1h: input * 2.0,
    }
}

/// Preços da API da Anthropic (os mesmos no Microsoft Foundry), conferidos em 23/12/2026.
/// Ordem importa: o primeiro trecho achado no nome do modelo vence, então as versões mais
/// longas vêm antes. O Haiku 5.5 cobra mais acima de 100 mil tokens de entrada; a estimativa usa
/// o preço base.
const PRICES: &[(&str, ModelPrice)] = &[
    ("fable-5-2", price(8.0, 40.0, 0.20)),
    ("mythos-5-2", price(8.0, 40.0, 0.20)),
    ("fable-5-1", price(10.0, 50.0, 0.25)),
    ("mythos-5-1", price(10.0, 50.0, 0.25)),
    ("fable-5", price(10.0, 50.0, 1.0)),
    ("mythos-5", price(10.0, 50.0, 1.0)),
    ("opus-5-6", price(4.0, 20.0, 0.20)),
    ("opus-5-5", price(4.0, 20.0, 0.20)),
    ("opus-5", price(5.0, 25.0, 0.50)),
    ("opus-4-8", price(5.0, 25.0, 0.50)),
    ("opus-4-7", price(5.0, 25.0, 0.50)),
    ("opus-4-6", price(5.0, 25.0, 0.50)),
    ("opus-4-5", price(5.0, 25.0, 0.50)),
    ("opus-4-1", price(15.0, 75.0, 1.50)),
    ("opus-4", price(15.0, 75.0, 1.50)),
    ("sonnet-5-6", price(2.0, 10.0, 0.10)),
    ("sonnet-5-5", price(2.0, 10.0, 0.10)),
    ("sonnet-5", price(2.0, 10.0, 0.20)),
    ("sonnet-4-6", price(3.0, 15.0, 0.30)),
    ("sonnet-4-5", price(3.0, 15.0, 0.30)),
    ("sonnet-4", price(3.0, 15.0, 0.30)),
    ("sonnet-3-7", price(3.0, 15.0, 0.30)),
    ("3-7-sonnet", price(3.0, 15.0, 0.30)),
    ("3-5-sonnet", price(3.0, 15.0, 0.30)),
    ("haiku-5-5", price(0.10, 0.50, 0.01)),
    ("haiku-4-5", price(1.0, 5.0, 0.10)),
    ("3-5-haiku", price(0.80, 4.0, 0.08)),
    ("haiku-3-5", price(0.80, 4.0, 0.08)),
];

/// Apelidos que o Claude Code aceita no `--model`, apontando para o modelo atual de cada linha.
const ALIASES: &[(&str, &str)] = &[
    ("opus", "opus-5-5"),
    ("sonnet", "sonnet-5-5"),
    ("haiku", "haiku-5-5"),
    ("fable", "fable-5-2"),
];

/// Preço do modelo pelo nome (id da Anthropic, do Bedrock, do Vertex ou nome de implantação que
/// contenha o id). `None` quando o modelo não está na tabela.
pub fn price_for(model: &str) -> Option<ModelPrice> {
    let mut name: String = model
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c == '.' || c == '_' { '-' } else { c })
        .collect();
    if let Some(cut) = name.find('[') {
        name.truncate(cut);
    }
    if let Some((_, full)) = ALIASES.iter().find(|(alias, _)| name == *alias) {
        name = (*full).to_string();
    }
    PRICES
        .iter()
        .find(|(key, _)| contains_version(&name, key))
        .map(|(_, p)| *p)
}

/// `key` aparece em `name` sem continuar num número (`opus-5` não casa com `opus-5-5`).
fn contains_version(name: &str, key: &str) -> bool {
    let mut start = 0;
    while let Some(pos) = name[start..].find(key) {
        let end = start + pos + key.len();
        let rest = &name[end..];
        let continues = rest
            .strip_prefix('-')
            .and_then(|r| r.chars().next())
            .is_some_and(|c| c.is_ascii_digit() && !looks_like_date(&rest[1..]));
        if !continues {
            return true;
        }
        start = start + pos + 1;
    }
    false
}

/// Sufixo de data dos ids antigos (`claude-opus-4-20250514`): oito dígitos.
fn looks_like_date(rest: &str) -> bool {
    rest.chars().take_while(char::is_ascii_digit).count() >= 8
}

/// Custo estimado de `tokens` em dólares.
pub fn estimate(tokens: &TokenUsage, price: ModelPrice) -> f64 {
    (tokens.input as f64 * price.input
        + tokens.output as f64 * price.output
        + tokens.cache_read as f64 * price.cache_read
        + tokens.cache_creation_5m() as f64 * price.cache_write
        + tokens.cache_creation_1h as f64 * price.cache_write_1h)
        / 1_000_000.0
}

/// Custo estimado de uma sessão a partir dos tokens por modelo. O segundo valor diz se algum
/// modelo ficou de fora por não estar na tabela.
pub fn estimate_by_model(by_model: &BTreeMap<String, TokenUsage>) -> (f64, bool) {
    let mut total = 0.0;
    let mut missing = false;
    for (model, tokens) in by_model {
        match price_for(model) {
            Some(p) => total += estimate(tokens, p),
            None => missing = true,
        }
    }
    (total, missing)
}

// ---------------------------------------------------------------------------------------------
// Prompt cache lifetime
// ---------------------------------------------------------------------------------------------

/// Lifetime of a default cache write.
pub const CACHE_TTL_5M_SECS: u64 = 5 * 60;
/// Lifetime of an extended cache write.
pub const CACHE_TTL_1H_SECS: u64 = 60 * 60;

/// Prompt cache of a Claude session as of its latest response.
///
/// Orbit only reports it: it never sends anything to keep a cache alive, because that would spend
/// the user's tokens without being asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheState {
    /// Lifetime of the latest cache write.
    pub ttl_secs: u64,
    /// Latest response that wrote or read the cache. Reading renews the lifetime.
    pub last_activity: DateTime<Utc>,
    /// Tokens in the cache.
    pub cached_tokens: u64,
}

impl CacheState {
    /// State after a response with `usage`. `previous` keeps the lifetime when the response only
    /// read the cache; `None` when it did not use the cache at all.
    pub fn after_response(
        previous: Option<&Self>,
        usage: &TokenUsage,
        at: DateTime<Utc>,
    ) -> Option<Self> {
        let cached_tokens = usage.cache_read + usage.cache_creation;
        if cached_tokens == 0 {
            return None;
        }
        let ttl_secs = if usage.cache_creation_1h > 0 {
            CACHE_TTL_1H_SECS
        } else if usage.cache_creation > 0 {
            CACHE_TTL_5M_SECS
        } else {
            previous.map_or(CACHE_TTL_5M_SECS, |p| p.ttl_secs)
        };
        Some(Self {
            ttl_secs,
            last_activity: at,
            cached_tokens,
        })
    }

    /// Seconds until the cache expires; zero once it has. A clock behind the transcript never
    /// yields more than the lifetime.
    pub fn remaining_secs(&self, now: DateTime<Utc>) -> u64 {
        let age = now
            .signed_duration_since(self.last_activity)
            .num_seconds()
            .max(0) as u64;
        self.ttl_secs.saturating_sub(age)
    }

    pub fn is_warm(&self, now: DateTime<Utc>) -> bool {
        self.remaining_secs(now) > 0
    }

    pub fn is_cold(&self, now: DateTime<Utc>) -> bool {
        !self.is_warm(now)
    }

    /// Still warm, with `threshold_secs` or less to go.
    pub fn is_expiring_soon(&self, now: DateTime<Utc>, threshold_secs: u64) -> bool {
        self.is_warm(now) && self.remaining_secs(now) <= threshold_secs
    }

    /// How early to flag the expiry: 1 minute for a 5-minute cache, 5 minutes for a 1-hour one.
    pub fn expiry_notice_secs(&self) -> u64 {
        (self.ttl_secs / 5).min(CACHE_TTL_5M_SECS)
    }

    /// Time left in short form, `42m` or `50s`; `None` once cold.
    pub fn time_left(&self, now: DateTime<Utc>) -> Option<String> {
        match self.remaining_secs(now) {
            0 => None,
            secs if secs < 60 => Some(format!("{secs}s")),
            secs => Some(format!("{}m", secs / 60)),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// JSON da linha de status
// ---------------------------------------------------------------------------------------------

/// Uma janela de limite da assinatura.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LimitWindow {
    /// De 0 a 100.
    pub used_percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<DateTime<Utc>>,
}

/// Limite de gastos de um gateway de apps do Claude.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpendLimit {
    pub used_percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_usd: Option<f64>,
}

/// Limites que a linha de status informou.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RateLimits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub five_hour: Option<LimitWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seven_day: Option<LimitWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend: Option<SpendLimit>,
}

impl RateLimits {
    /// Só assinantes recebem as janelas de 5 horas e da semana.
    pub fn is_subscription(&self) -> bool {
        self.five_hour.is_some() || self.seven_day.is_some()
    }

    pub fn is_empty(&self) -> bool {
        !self.is_subscription() && self.spend.is_none()
    }
}

/// O que interessa do JSON que o Claude Code (ou o Antigravity) passa à linha de status.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StatusSnapshot {
    pub session_id: Option<String>,
    pub model: Option<String>,
    pub model_name: Option<String>,
    /// Custo da sessão estimado pelo agente (no Claude Code zera no `/clear`, que abre outra
    /// sessão).
    pub cost_usd: Option<f64>,
    pub limits: RateLimits,
    /// Título da conversa, que só o Antigravity informa.
    pub conversation_title: Option<String>,
    /// Pasta em que a CLI abriu.
    pub cwd: Option<String>,
    /// Tokens somados da conversa (`context_window.total_*`). O Orbit só usa no Antigravity,
    /// que não tem um transcript que o Orbit leia.
    pub tokens: Option<TokenUsage>,
    /// Contexto da resposta mais recente e o tamanho da janela, quando a CLI informa.
    pub context: Option<ContextUse>,
}

impl StatusSnapshot {
    /// Consumo da aba montado com a linha de status (Antigravity): tokens somados, modelo e
    /// contexto. `None` antes da primeira resposta.
    pub fn session_usage(&self) -> Option<SessionUsage> {
        let totals = self.tokens?;
        Some(SessionUsage {
            by_day: Default::default(),
            totals,
            responses: 0,
            model: self.model_name.clone().or_else(|| self.model.clone()),
            last_prompt: self.context.map_or(0, |c| c.used),
            context_window: self.context.map(|c| c.window),
            by_model: BTreeMap::new(),
            cache: None,
        })
    }
}

#[derive(Deserialize)]
struct RawStatus {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    conversation_title: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    model: Option<RawModel>,
    #[serde(default)]
    cost: Option<RawCost>,
    #[serde(default)]
    rate_limits: Option<RawLimits>,
    /// Antigravity: cota por id de grupo (`gemini-5h`, `gemini-weekly`...).
    #[serde(default)]
    quota: Option<BTreeMap<String, RawBucket>>,
    #[serde(default)]
    context_window: Option<RawContext>,
}

#[derive(Deserialize)]
struct RawBucket {
    #[serde(default)]
    remaining_fraction: Option<f64>,
    #[serde(default)]
    reset_time: Option<String>,
    #[serde(default)]
    reset_in_seconds: Option<f64>,
    #[serde(default)]
    disabled: Option<bool>,
}

#[derive(Deserialize)]
struct RawContext {
    #[serde(default)]
    total_input_tokens: Option<u64>,
    #[serde(default)]
    total_output_tokens: Option<u64>,
    #[serde(default)]
    context_window_size: Option<u64>,
    #[serde(default)]
    used_percentage: Option<f64>,
    #[serde(default)]
    current_usage: Option<RawCurrent>,
}

#[derive(Deserialize)]
struct RawCurrent {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
}

#[derive(Deserialize)]
struct RawModel {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    display_name: Option<String>,
}

#[derive(Deserialize)]
struct RawCost {
    #[serde(default)]
    total_cost_usd: Option<f64>,
    /// Antigravity.
    #[serde(default)]
    total_usd: Option<f64>,
}

#[derive(Deserialize)]
struct RawLimits {
    #[serde(default)]
    five_hour: Option<RawWindow>,
    #[serde(default)]
    seven_day: Option<RawWindow>,
    #[serde(default)]
    spend_limit: Option<RawSpend>,
}

#[derive(Deserialize)]
struct RawWindow {
    #[serde(default)]
    used_percentage: Option<f64>,
    #[serde(default)]
    resets_at: Option<f64>,
}

#[derive(Deserialize)]
struct RawSpend {
    #[serde(default)]
    used_percentage: Option<f64>,
    #[serde(default)]
    resets_at: Option<f64>,
    #[serde(default)]
    used_usd: Option<f64>,
    #[serde(default)]
    limit_usd: Option<f64>,
}

fn epoch(secs: Option<f64>) -> Option<DateTime<Utc>> {
    let secs = secs.filter(|s| s.is_finite() && *s > 0.0)?;
    Utc.timestamp_opt(secs as i64, 0).single()
}

fn window(raw: Option<RawWindow>) -> Option<LimitWindow> {
    let raw = raw?;
    let used = raw.used_percentage.filter(|p| p.is_finite())?;
    Some(LimitWindow {
        used_percent: used.clamp(0.0, 100.0),
        resets_at: epoch(raw.resets_at),
    })
}

/// Janela de uma cota do Antigravity pelo id: `gemini-5h` é a de 5 horas, `gemini-weekly` a da
/// semana. Ids sem um desses marcadores (cotas de um modelo só) ficam de fora.
fn bucket_window(id: &str) -> Option<bool> {
    let id = id.to_ascii_lowercase();
    if id.contains("5h") || id.contains("five") || id.contains("session") {
        Some(false)
    } else if id.contains("week") || id.contains("7d") {
        Some(true)
    } else {
        None
    }
}

/// Grupo de modelos: o Gemini tem uma cota; Claude e GPT dividem outra.
fn is_partner_model(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    ["claude", "gpt", "anthropic", "openai"]
        .iter()
        .any(|k| text.contains(k))
}

/// Janelas de 5 horas e da semana do grupo do modelo em uso. Com mais de uma cota na mesma
/// janela, vale a mais apertada.
fn quota_limits(
    quota: &BTreeMap<String, RawBucket>,
    model: &[Option<&str>],
    now: DateTime<Utc>,
) -> RateLimits {
    let partner = model.iter().flatten().any(|m| is_partner_model(m));
    let mut limits = RateLimits::default();
    for (id, bucket) in quota {
        if bucket.disabled == Some(true) {
            continue;
        }
        let Some(weekly) = bucket_window(id) else {
            continue;
        };
        let lower = id.to_ascii_lowercase();
        let gemini = lower.contains("gemini");
        // Cota de grupo desconhecido (sem "gemini" nem parceiro no id) vale para os dois.
        let other = !gemini && is_partner_model(&lower);
        if (partner && gemini) || (!partner && other) {
            continue;
        }
        let Some(left) = bucket.remaining_fraction.filter(|f| f.is_finite()) else {
            continue;
        };
        let resets_at = bucket
            .reset_time
            .as_deref()
            .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.with_timezone(&Utc))
            .or_else(|| {
                let secs = bucket
                    .reset_in_seconds
                    .filter(|s| s.is_finite() && *s >= 0.0)?;
                Some(now + Duration::seconds(secs as i64))
            });
        let window = LimitWindow {
            used_percent: ((1.0 - left) * 100.0).clamp(0.0, 100.0),
            resets_at,
        };
        let slot = if weekly {
            &mut limits.seven_day
        } else {
            &mut limits.five_hour
        };
        if slot.is_none_or(|w| w.used_percent < window.used_percent) {
            *slot = Some(window);
        }
    }
    limits
}

fn context_info(raw: RawContext) -> (Option<TokenUsage>, Option<ContextUse>) {
    let tokens = TokenUsage {
        input: raw.total_input_tokens.unwrap_or(0),
        output: raw.total_output_tokens.unwrap_or(0),
        ..TokenUsage::default()
    };
    let window = raw.context_window_size.filter(|w| *w > 0);
    let used = raw
        .current_usage
        .map(|c| c.input_tokens + c.cache_read_input_tokens + c.cache_creation_input_tokens)
        .filter(|u| *u > 0)
        .or_else(|| {
            let percent = raw.used_percentage.filter(|p| p.is_finite() && *p > 0.0)?;
            Some((percent / 100.0 * window? as f64).round() as u64)
        });
    let context = match (used, window) {
        (Some(used), Some(window)) => Some(ContextUse { used, window }),
        _ => None,
    };
    ((tokens.total() > 0).then_some(tokens), context)
}

/// Lê o JSON da linha de status; `None` se não for JSON.
pub fn parse_status(json: &str) -> Option<StatusSnapshot> {
    parse_status_at(json, Utc::now())
}

/// [`parse_status`] com o horário atual informado (base do `reset_in_seconds` do Antigravity).
pub fn parse_status_at(json: &str, now: DateTime<Utc>) -> Option<StatusSnapshot> {
    let raw: RawStatus = serde_json::from_str(json.trim()).ok()?;
    let (model, model_name) = raw.model.map_or((None, None), |m| (m.id, m.display_name));
    let quota = raw
        .quota
        .as_ref()
        .map(|q| quota_limits(q, &[model.as_deref(), model_name.as_deref()], now));
    let (tokens, context) = raw.context_window.map_or((None, None), context_info);
    let limits = raw.rate_limits.map_or_else(
        || quota.unwrap_or_default(),
        |l| RateLimits {
            five_hour: window(l.five_hour),
            seven_day: window(l.seven_day),
            spend: l.spend_limit.and_then(|s| {
                Some(SpendLimit {
                    used_percent: s.used_percentage.filter(|p| p.is_finite())?.max(0.0),
                    resets_at: epoch(s.resets_at),
                    used_usd: s.used_usd.filter(|v| v.is_finite()),
                    limit_usd: s.limit_usd.filter(|v| v.is_finite()),
                })
            }),
        },
    );
    Some(StatusSnapshot {
        session_id: raw.session_id.filter(|s| !s.is_empty()),
        conversation_title: raw.conversation_title.filter(|s| !s.trim().is_empty()),
        cwd: raw.cwd.filter(|s| !s.is_empty()),
        model: model.filter(|s| !s.is_empty()),
        model_name: model_name.filter(|s| !s.is_empty()),
        cost_usd: raw
            .cost
            .and_then(|c| c.total_cost_usd.or(c.total_usd))
            .filter(|c| c.is_finite() && *c >= 0.0),
        limits,
        tokens,
        context,
    })
}

// ---------------------------------------------------------------------------------------------
// Forma de cobrança
// ---------------------------------------------------------------------------------------------

/// Como a sessão é cobrada.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Billing {
    /// Plano Pro, Max ou Ultra do claude.ai (limites de 5 horas e da semana).
    Subscription,
    /// API da Anthropic com chave ou token.
    AnthropicApi,
    /// Claude no Microsoft Foundry.
    Foundry,
    /// Claude no Amazon Bedrock.
    Bedrock,
    /// Claude no Google Vertex AI.
    Vertex,
    /// Gateway de apps do Claude com limite de gastos.
    Gateway,
    /// Ainda sem pista (login do Claude Code sem resposta ainda).
    #[default]
    Unknown,
}

impl Billing {
    /// Nome curto em português (traduzido na interface).
    pub fn label(self) -> &'static str {
        match self {
            Billing::Subscription => "Assinatura",
            Billing::AnthropicApi => "API da Anthropic",
            Billing::Foundry => "Microsoft Foundry",
            Billing::Bedrock => "Amazon Bedrock",
            Billing::Vertex => "Google Vertex AI",
            Billing::Gateway => "Gateway com limite",
            Billing::Unknown => "Não identificado",
        }
    }

    /// No Bedrock e no Vertex o preço é do parceiro, então o valor é só referência.
    pub fn partner_pricing(self) -> bool {
        matches!(self, Billing::Bedrock | Billing::Vertex)
    }
}

fn truthy(value: Option<String>) -> bool {
    value.is_some_and(|v| {
        let v = v.trim().to_ascii_lowercase();
        !v.is_empty() && v != "0" && v != "false" && v != "no"
    })
}

/// Forma de cobrança pelas variáveis de ambiente da sessão (as do Orbit vencem as do sistema).
pub fn detect_billing(get: impl Fn(&str) -> Option<String>) -> Billing {
    if truthy(get("CLAUDE_CODE_USE_FOUNDRY")) {
        Billing::Foundry
    } else if truthy(get("CLAUDE_CODE_USE_BEDROCK")) {
        Billing::Bedrock
    } else if truthy(get("CLAUDE_CODE_USE_VERTEX")) {
        Billing::Vertex
    } else if get("ANTHROPIC_API_KEY").is_some_and(|v| !v.trim().is_empty())
        || get("ANTHROPIC_AUTH_TOKEN").is_some_and(|v| !v.trim().is_empty())
    {
        Billing::AnthropicApi
    } else {
        Billing::Unknown
    }
}

/// Refina a forma de cobrança com o que a linha de status informou.
pub fn refine_billing(billing: Billing, limits: &RateLimits) -> Billing {
    if limits.is_subscription() {
        Billing::Subscription
    } else if limits.spend.is_some() {
        Billing::Gateway
    } else {
        billing
    }
}

/// Escolha do usuário em Configurações > Agentes > Custos e uso.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BillingPreference {
    /// Decide por sessão: limites para assinatura, custo para API.
    #[default]
    Auto,
    Subscription,
    Api,
}

impl BillingPreference {
    pub const ALL: [BillingPreference; 3] = [
        BillingPreference::Auto,
        BillingPreference::Subscription,
        BillingPreference::Api,
    ];

    pub fn label(self) -> &'static str {
        match self {
            BillingPreference::Auto => "Automático",
            BillingPreference::Subscription => "Assinatura",
            BillingPreference::Api => "API",
        }
    }
}

/// O que mostrar para uma sessão.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayMode {
    /// Percentual das janelas de 5 horas e da semana.
    Limits,
    /// Custo em dólares.
    Cost,
}

/// Decide o que mostrar. Sem pista, uma conta que já mostrou limites é tratada como assinatura.
pub fn display_mode(
    preference: BillingPreference,
    billing: Billing,
    account_has_limits: bool,
) -> DisplayMode {
    match preference {
        BillingPreference::Subscription => DisplayMode::Limits,
        BillingPreference::Api => DisplayMode::Cost,
        BillingPreference::Auto => match billing {
            Billing::Subscription => DisplayMode::Limits,
            Billing::Unknown if account_has_limits => DisplayMode::Limits,
            _ => DisplayMode::Cost,
        },
    }
}

/// `[usage]` em `config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UsageSettings {
    /// Avisa antes de um agente passar deste valor, em dólares ([`crate::spend_alert`]).
    /// Desligado enquanto não houver um valor.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spend_alert_usd: Option<f64>,
    #[serde(skip_serializing_if = "is_auto")]
    pub billing: BillingPreference,
    /// Abre o Claude com a linha de status do Orbit para ler custo e limites.
    #[serde(skip_serializing_if = "is_true")]
    pub read_status_line: bool,
    /// Abre o Claude com os hooks do Orbit, para saber quando ele pede permissão, pergunta ou
    /// termina, e responder daqui ou do celular.
    #[serde(skip_serializing_if = "is_true")]
    pub follow_agent: bool,
    /// Context usage, in percent, from which Orbit suggests compacting or continuing in a clean
    /// session ([`crate::context_guard`]).
    #[serde(skip_serializing_if = "is_default_context_warn")]
    pub context_warn_pct: u64,
}

fn is_default_context_warn(percent: &u64) -> bool {
    *percent == crate::context_guard::DEFAULT_WARN_PERCENT
}

fn is_auto(p: &BillingPreference) -> bool {
    *p == BillingPreference::Auto
}

fn is_true(v: &bool) -> bool {
    *v
}

impl Default for UsageSettings {
    fn default() -> Self {
        Self {
            spend_alert_usd: None,
            billing: BillingPreference::Auto,
            read_status_line: true,
            follow_agent: true,
            context_warn_pct: crate::context_guard::DEFAULT_WARN_PERCENT,
        }
    }
}

impl UsageSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Valor do aviso de gasto, se for utilizável (o `config.toml` pode ter sido editado à mão).
    pub fn spend_alert(&self) -> Option<f64> {
        self.spend_alert_usd
            .and_then(crate::spend_alert::valid_amount)
    }
}

// ---------------------------------------------------------------------------------------------
// Linha de status do Orbit
// ---------------------------------------------------------------------------------------------

/// Pasta onde a linha de status grava o JSON de cada aba.
pub fn status_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("agent-status")
}

/// JSON gravado pela linha de status da aba `tab`.
pub fn status_file(config_dir: &Path, tab: Uuid) -> PathBuf {
    status_dir(config_dir).join(format!("{tab}.json"))
}

const HOOK_SH: &str = r#"#!/bin/sh
# Orbit: grava o JSON da linha de status do Claude Code (custo e limites de uso).
# Gerado pelo Orbit; e regravado quando muda.
dir="$1"; tab="$2"; mode="$3"
input=$(cat)
mkdir -p "$dir" 2>/dev/null
tmp="$dir/.$tab.$$.tmp"
printf '%s' "$input" > "$tmp" 2>/dev/null && mv -f "$tmp" "$dir/$tab.json" 2>/dev/null
if [ "$mode" = "tee" ]; then printf '%s\n' "$input"; fi
exit 0
"#;

const HOOK_PS1: &str = r#"# Orbit: grava o JSON da linha de status do Claude Code (custo e limites de uso).
# Gerado pelo Orbit; e regravado quando muda.
param([string]$Dir, [string]$Tab, [string]$Mode)
[Console]::InputEncoding = [Text.Encoding]::UTF8
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$data = [Console]::In.ReadToEnd()
try {
  New-Item -ItemType Directory -Force -Path $Dir | Out-Null
  $tmp = Join-Path $Dir (".$Tab." + $PID + ".tmp")
  [IO.File]::WriteAllText($tmp, $data, (New-Object Text.UTF8Encoding $false))
  Move-Item -Force -LiteralPath $tmp -Destination (Join-Path $Dir "$Tab.json")
} catch {}
if ($Mode -eq 'tee') { [Console]::Out.WriteLine($data) }
exit 0
"#;

/// Grava (ou atualiza) o script da linha de status em `<config>/agent-status/` e devolve o
/// caminho dele.
pub fn ensure_hook_script(config_dir: &Path, windows: bool) -> io::Result<PathBuf> {
    let (name, body) = if windows {
        ("orbit-statusline.ps1", HOOK_PS1)
    } else {
        ("orbit-statusline.sh", HOOK_SH)
    };
    let path = status_dir(config_dir).join(name);
    if fs::read_to_string(&path).ok().as_deref() != Some(body) {
        crate::storage::atomic_write(&path, body.as_bytes())?;
    }
    Ok(path)
}

/// Caminho entre aspas simples, com `/` (o Git Bash do Windows come as `\`). `None` se o
/// caminho tiver aspas simples, que não dá para citar do mesmo jeito no sh e no PowerShell.
fn quote_path(path: &Path) -> Option<String> {
    let text = path.to_string_lossy().replace('\\', "/");
    (!text.contains('\'')).then(|| format!("'{text}'"))
}

/// Caminho entre aspas duplas, para o `cmd /c` que o Antigravity usa no Windows. `None` com `"`
/// ou `%` no caminho, que o `cmd` interpretaria.
fn quote_path_cmd(path: &Path) -> Option<String> {
    let text = path.to_string_lossy().replace('\\', "/");
    (!text.contains(['"', '%'])).then(|| format!("\"{text}\""))
}

/// Comando da linha de status do Orbit para a aba `tab`. Com `tee`, repete o JSON na saída
/// para a linha de status do usuário. No Windows o Claude Code roda o comando pelo Git Bash ou
/// pelo PowerShell; chamar o `powershell` explicitamente funciona nos dois.
pub fn hook_command(
    script: &Path,
    status_dir: &Path,
    tab: Uuid,
    tee: bool,
    windows: bool,
) -> Option<String> {
    let script = quote_path(script)?;
    let dir = quote_path(status_dir)?;
    Some(hook_line(&script, &dir, tab, tee, windows))
}

fn hook_line(script: &str, dir: &str, tab: Uuid, tee: bool, windows: bool) -> String {
    let mode = if tee { " tee" } else { "" };
    if windows {
        format!(
            "powershell -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File {script} {dir} {tab}{mode}"
        )
    } else {
        format!("sh {script} {dir} {tab}{mode}")
    }
}

/// Linha de status que o usuário já configurou no Claude Code.
#[derive(Debug, Clone, PartialEq)]
pub struct UserStatusLine {
    pub command: String,
    pub padding: Option<serde_json::Value>,
    pub refresh_interval: Option<serde_json::Value>,
}

fn read_status_line(path: &Path) -> Option<Option<UserStatusLine>> {
    let text = fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let line = value.get("statusLine")?;
    // Presente mas sem comando (ou outro tipo): vale como "nenhuma".
    let command = line
        .get("command")
        .and_then(|c| c.as_str())
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .filter(|_| {
            line.get("type")
                .and_then(|t| t.as_str())
                .unwrap_or("command")
                == "command"
        });
    Some(command.map(|command| UserStatusLine {
        command: command.to_string(),
        padding: line.get("padding").cloned(),
        refresh_interval: line.get("refreshInterval").cloned(),
    }))
}

/// O que fazer com a linha de status já configurada no Claude Code.
#[derive(Debug, Clone, PartialEq)]
pub enum StatusLinePlan {
    /// Passa o `--settings` do Orbit, encadeando esta linha de status (se houver).
    Chain(Option<UserStatusLine>),
    /// O projeto define uma linha de status e a pasta não foi marcada como confiável no Claude
    /// Code: o Orbit não passa `--settings`, para o comando do repositório não rodar sem o aviso
    /// de confiança, e deixa o Claude Code decidir.
    LeaveToClaude,
}

/// Arquivo de configuração global do Claude Code (`.claude.json`): dentro de
/// `CLAUDE_CONFIG_DIR` quando ele está definido, senão na pasta do usuário.
pub fn claude_global_config(config_dir_env: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    match config_dir_env {
        Some(dir) => Some(dir.join(".claude.json")),
        None => home.map(|h| h.join(".claude.json")),
    }
}

/// [`claude_global_config`] com `CLAUDE_CONFIG_DIR` e a pasta do usuário desta máquina.
pub fn claude_global_config_path() -> Option<PathBuf> {
    let env = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let home = directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf());
    claude_global_config(env.as_deref(), home.as_deref())
}

fn normalized(path: &str) -> String {
    let text = path.replace('\\', "/");
    let text = text.trim_end_matches('/').to_string();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    }
}

/// A pasta `cwd` (ou uma pasta acima dela) foi marcada como confiável no Claude Code
/// (`projects[<pasta>].hasTrustDialogAccepted` em `.claude.json`).
pub fn project_trusted(global_config: Option<&Path>, cwd: &Path) -> bool {
    let Some(text) = global_config.and_then(|p| fs::read_to_string(p).ok()) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    let Some(projects) = value.get("projects").and_then(|p| p.as_object()) else {
        return false;
    };
    let trusted: Vec<String> = projects
        .iter()
        .filter(|(_, v)| v.get("hasTrustDialogAccepted").and_then(|t| t.as_bool()) == Some(true))
        .map(|(k, _)| normalized(k))
        .collect();
    cwd.ancestors()
        .map(|p| normalized(&p.to_string_lossy()))
        .filter(|p| !p.is_empty())
        .any(|p| trusted.contains(&p))
}

/// Linha de status a encadear, na ordem de prioridade do Claude Code: `.claude/settings.local.json`
/// e `.claude/settings.json` da pasta do projeto, depois `settings.json` do usuário. A do projeto
/// só entra com a pasta marcada como confiável (`trusted`). Configurações gerenciadas pela empresa
/// vencem o `--settings` e não entram aqui.
pub fn plan_status_line(claude_dir: Option<&Path>, cwd: &Path, trusted: bool) -> StatusLinePlan {
    let project = [
        cwd.join(".claude").join("settings.local.json"),
        cwd.join(".claude").join("settings.json"),
    ]
    .iter()
    .find_map(|p| read_status_line(p));
    match project {
        Some(Some(_)) if !trusted => return StatusLinePlan::LeaveToClaude,
        Some(line) if trusted => return StatusLinePlan::Chain(line),
        _ => {}
    }
    let user = claude_dir
        .and_then(|dir| read_status_line(&dir.join("settings.json")))
        .flatten();
    StatusLinePlan::Chain(user)
}

/// Comando final: a captura do Orbit e, se houver, a linha de status do usuário recebendo o JSON.
pub fn status_line_command(
    script: &Path,
    status_dir: &Path,
    tab: Uuid,
    user: Option<&UserStatusLine>,
    windows: bool,
) -> Option<String> {
    let hook = hook_command(script, status_dir, tab, user.is_some(), windows)?;
    Some(match user {
        // No sh os parênteses mantêm `a && b` inteiro do lado direito do pipe.
        Some(u) if !windows => format!("{hook} | ( {} )", u.command),
        Some(u) => format!("{hook} | {}", u.command),
        None => hook,
    })
}

/// Valor do `--settings` (JSON) com a linha de status do Orbit.
pub fn settings_arg(command: &str, user: Option<&UserStatusLine>) -> String {
    let mut line = serde_json::Map::new();
    line.insert("type".into(), "command".into());
    line.insert("command".into(), command.into());
    if let Some(u) = user {
        if let Some(p) = &u.padding {
            line.insert("padding".into(), p.clone());
        }
        if let Some(r) = &u.refresh_interval {
            line.insert("refreshInterval".into(), r.clone());
        }
    }
    serde_json::json!({ "statusLine": line }).to_string()
}

/// Pasta base do Antigravity CLI: `$GEMINI_CLI_HOME` ou `~/.gemini`.
pub fn agy_home_dir() -> Option<PathBuf> {
    std::env::var_os("GEMINI_CLI_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| directories::BaseDirs::new().map(|b| b.home_dir().join(".gemini")))
}

/// Pasta de configuração do Antigravity CLI: `$GEMINI_CLI_HOME/antigravity-cli` ou
/// `~/.gemini/antigravity-cli`.
pub fn agy_config_dir() -> Option<PathBuf> {
    Some(agy_home_dir()?.join("antigravity-cli"))
}

/// Linha de status que o usuário já configurou no Antigravity (`settings.json`).
#[derive(Debug, Clone, PartialEq)]
pub struct AgyStatusLine {
    pub command: String,
    pub padding: Option<serde_json::Value>,
    /// Mostra a linha do usuário abaixo da linha padrão, em vez de no lugar dela.
    pub stack_with_default: bool,
}

/// Lê a linha de status de `<agy>/settings.json`. Desligada (`enabled: false`) ou sem comando
/// conta como nenhuma.
pub fn read_agy_status_line(agy_dir: &Path) -> Option<AgyStatusLine> {
    let text = fs::read_to_string(agy_dir.join("settings.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let line = value.get("statusLine")?;
    if line.get("enabled").and_then(|e| e.as_bool()) == Some(false) {
        return None;
    }
    let command = line
        .get("command")
        .and_then(|c| c.as_str())
        .map(str::trim)
        .filter(|c| !c.is_empty())?;
    Some(AgyStatusLine {
        command: command.to_string(),
        padding: line.get("padding").cloned(),
        stack_with_default: line
            .get("stack_with_default")
            .and_then(|s| s.as_bool())
            .unwrap_or(false),
    })
}

/// Comando da linha de status do Orbit numa aba do Antigravity. No Windows ele roda o comando
/// pelo `cmd /c`, que não entende aspas simples.
pub fn agy_status_line_command(
    script: &Path,
    status_dir: &Path,
    tab: Uuid,
    user: Option<&AgyStatusLine>,
    windows: bool,
) -> Option<String> {
    let quote = if windows { quote_path_cmd } else { quote_path };
    let hook = hook_line(
        &quote(script)?,
        &quote(status_dir)?,
        tab,
        user.is_some(),
        windows,
    );
    Some(match user {
        Some(u) if !windows => format!("{hook} | ( {} )", u.command),
        Some(u) => format!("{hook} | {}", u.command),
        None => hook,
    })
}

/// Valor do `--settings` do Antigravity. Sem linha do usuário, a do Orbit não imprime nada e fica
/// abaixo da linha padrão (`stack_with_default`), que segue mostrando contexto e cota.
pub fn agy_settings_arg(command: &str, user: Option<&AgyStatusLine>) -> String {
    let mut line = serde_json::Map::new();
    line.insert("type".into(), "command".into());
    line.insert("command".into(), command.into());
    line.insert(
        "stack_with_default".into(),
        user.is_none_or(|u| u.stack_with_default).into(),
    );
    if let Some(p) = user.and_then(|u| u.padding.clone()) {
        line.insert("padding".into(), p);
    }
    serde_json::json!({ "statusLine": line }).to_string()
}

/// Apaga os JSON de abas que não foram atualizados há `max_age`.
pub fn prune_status_files(config_dir: &Path, max_age: std::time::Duration) {
    let Ok(entries) = fs::read_dir(status_dir(config_dir)) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > max_age);
        if old {
            let _ = fs::remove_file(path);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Histórico
// ---------------------------------------------------------------------------------------------

/// Arquivo do histórico.
pub fn history_path(config_dir: &Path) -> PathBuf {
    config_dir.join("usage-history.json")
}

/// Limite de sessões guardadas; as mais antigas saem.
const MAX_RECORDS: usize = 2000;

/// Últimos limites da conta vistos em qualquer sessão.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LimitsSnapshot {
    #[serde(flatten)]
    pub limits: RateLimits,
    pub observed_at: DateTime<Utc>,
}

impl LimitsSnapshot {
    /// Janela ainda valendo: se o horário de reinício passou, o percentual não vale mais.
    pub fn current(window: Option<&LimitWindow>, now: DateTime<Utc>) -> Option<LimitWindow> {
        let w = window?;
        match w.resets_at {
            Some(at) if at <= now => None,
            _ => Some(*w),
        }
    }
}

fn claude() -> AgentKind {
    AgentKind::Claude
}

fn is_claude(kind: &AgentKind) -> bool {
    *kind == AgentKind::Claude
}

/// Uma sessão do Claude (ou do Antigravity) registrada.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageRecord {
    /// Id da sessão no Claude Code (muda no `/clear`) ou da conversa no Antigravity.
    pub id: String,
    /// Agente da sessão; os registros antigos são todos do Claude.
    #[serde(default = "claude", skip_serializing_if = "is_claude")]
    pub agent: AgentKind,
    /// Aba do Orbit.
    pub tab: Uuid,
    #[serde(default)]
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default)]
    pub billing: Billing,
    /// Custo informado pelo Claude Code, somando os trechos da sessão (cada vez que o processo
    /// recomeça, o contador dele volta a zero).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "is_zero")]
    reported_base: f64,
    #[serde(default, skip_serializing_if = "is_zero")]
    reported_last: f64,
    /// Custo estimado pelo Orbit com a tabela de preços.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_usd: Option<f64>,
    #[serde(default)]
    pub tokens: TokenUsage,
    pub started_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

/// De onde veio o custo mostrado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostSource {
    /// Estimado pelo próprio agente (no Claude Code, o mesmo do `/usage`).
    ClaudeCode,
    /// Estimado pelo Orbit com a tabela de preços.
    Orbit,
}

impl UsageRecord {
    fn new(id: String, tab: Uuid, now: DateTime<Utc>) -> Self {
        Self {
            id,
            agent: AgentKind::Claude,
            tab,
            project: String::new(),
            model: None,
            billing: Billing::Unknown,
            reported_usd: None,
            reported_base: 0.0,
            reported_last: 0.0,
            estimated_usd: None,
            tokens: TokenUsage::default(),
            started_at: now,
            updated_at: now,
        }
    }

    /// Custo mostrado: o do Claude Code quando existe, senão a estimativa do Orbit.
    pub fn cost(&self) -> Option<(f64, CostSource)> {
        self.reported_usd
            .map(|c| (c, CostSource::ClaudeCode))
            .or(self.estimated_usd.map(|c| (c, CostSource::Orbit)))
    }

    fn observe_reported(&mut self, reported: f64) {
        // Queda grande no contador: o processo recomeçou (retomada); soma o trecho anterior.
        if reported + 0.000_001 < self.reported_last {
            self.reported_base += self.reported_last;
        }
        self.reported_last = reported;
        self.reported_usd = Some(self.reported_base + reported);
    }
}

/// Dados de uma aba para atualizar o histórico.
#[derive(Debug, Clone, Default)]
pub struct SessionUpdate {
    pub tab: Uuid,
    /// Agente da aba (Claude ou Antigravity).
    pub agent: Option<AgentKind>,
    pub project: String,
    pub billing: Billing,
    /// Linha de status mais recente da aba.
    pub status: Option<StatusSnapshot>,
    /// Conversa do transcript lido, quando não é a de id igual ao da aba (depois de um `/clear`
    /// ou de retomar uma conversa antiga).
    pub conversation: Option<String>,
    /// Tokens do transcript da aba.
    pub tokens: Option<TokenUsage>,
    /// Modelo mais recente do transcript.
    pub model: Option<String>,
    /// Estimativa do Orbit para o transcript da aba.
    pub estimated_usd: Option<f64>,
}

/// Soma de custos de um período.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CostTotals {
    pub usd: f64,
    pub sessions: usize,
    /// Alguma sessão do período usou estimativa do Orbit.
    pub estimated: bool,
}

/// Histórico de custos e últimos limites vistos.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageHistory {
    #[serde(default)]
    pub records: Vec<UsageRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<LimitsSnapshot>,
    /// Últimos limites da cota do Antigravity (separados dos do Claude).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agy_limits: Option<LimitsSnapshot>,
}

impl UsageHistory {
    /// Lê o histórico; arquivo ausente ou ilegível vira histórico vazio.
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        crate::storage::atomic_write(path, &json)
    }

    fn record_mut(&mut self, id: &str, tab: Uuid, now: DateTime<Utc>) -> &mut UsageRecord {
        let index = match self.records.iter().position(|r| r.id == id) {
            Some(i) => i,
            None => {
                self.records
                    .push(UsageRecord::new(id.to_string(), tab, now));
                if self.records.len() > MAX_RECORDS {
                    self.records.sort_by_key(|r| r.updated_at);
                    let extra = self.records.len() - MAX_RECORDS;
                    self.records.drain(..extra);
                }
                self.records
                    .iter()
                    .position(|r| r.id == id)
                    .unwrap_or(self.records.len() - 1)
            }
        };
        &mut self.records[index]
    }

    /// Últimos limites vistos do agente (`limits` é do Claude).
    pub fn limits_for(&self, agent: AgentKind) -> Option<&LimitsSnapshot> {
        match agent {
            AgentKind::Agy => self.agy_limits.as_ref(),
            _ => self.limits.as_ref(),
        }
    }

    /// Registra o que uma aba informou. Devolve `true` quando algo mudou.
    pub fn apply(&mut self, update: &SessionUpdate, now: DateTime<Utc>) -> bool {
        let before = self.clone();
        let agent = update.agent.unwrap_or(AgentKind::Claude);
        let mut billing = update.billing;
        if let Some(status) = &update.status {
            billing = refine_billing(billing, &status.limits);
            if !status.limits.is_empty() {
                let slot = if agent == AgentKind::Agy {
                    &mut self.agy_limits
                } else {
                    &mut self.limits
                };
                let changed = slot.as_ref().map(|l| &l.limits) != Some(&status.limits);
                if changed {
                    *slot = Some(LimitsSnapshot {
                        limits: status.limits.clone(),
                        observed_at: now,
                    });
                }
            }
        }
        // Transcript da aba: tokens e estimativa ficam no registro da conversa, que em geral tem
        // o id da aba.
        let tab_id = update
            .conversation
            .clone()
            .unwrap_or_else(|| update.tab.to_string());
        let has_transcript = update.tokens.is_some_and(|t| t.total() > 0);
        if has_transcript {
            let record = self.record_mut(&tab_id, update.tab, now);
            record.agent = agent;
            // Conversa retomada em outra aba: o custo dela passa a contar na aba nova.
            record.tab = update.tab;
            let tokens = update.tokens.unwrap_or_default();
            if record.tokens != tokens || record.estimated_usd != update.estimated_usd {
                record.tokens = tokens;
                record.estimated_usd = update.estimated_usd;
                record.updated_at = now;
            }
            if update.model.is_some() {
                record.model.clone_from(&update.model);
            }
            record.project.clone_from(&update.project);
            if record.billing != billing && billing != Billing::Unknown {
                record.billing = billing;
            }
        }
        if let Some(status) = &update.status {
            let id = status.session_id.clone().unwrap_or_else(|| tab_id.clone());
            // Custo zero cria registro só se ele já existe: é o começo de um processo novo
            // (retomada), e serve para notar que o contador voltou a zero.
            let known = self
                .records
                .iter()
                .any(|r| r.id == id && r.reported_usd.is_some());
            let cost = status.cost_usd.filter(|c| *c > 0.0 || known);
            // O Antigravity não tem transcript lido pelo Orbit: os tokens vêm da linha de status
            // e ficam no registro da conversa.
            let status_tokens = status
                .tokens
                .filter(|t| agent != AgentKind::Claude && t.total() > 0);
            if cost.is_some() || status_tokens.is_some() {
                let record = self.record_mut(&id, update.tab, now);
                record.agent = agent;
                record.tab = update.tab;
                let before_cost = record.reported_usd;
                if let Some(cost) = cost {
                    record.observe_reported(cost);
                }
                if record.reported_usd != before_cost {
                    record.updated_at = now;
                }
                if let Some(tokens) = status_tokens.filter(|t| *t != record.tokens) {
                    record.tokens = tokens;
                    record.updated_at = now;
                }
                if record.model.is_none() || status.model.is_some() {
                    if let Some(m) = &status.model {
                        record.model = Some(m.clone());
                    }
                }
                record.project.clone_from(&update.project);
                if billing != Billing::Unknown {
                    record.billing = billing;
                }
            }
        }
        *self != before
    }

    /// Custo do registro `id` (sessão do Claude ou aba).
    pub fn record(&self, id: &str) -> Option<&UsageRecord> {
        self.records.iter().find(|r| r.id == id)
    }

    /// Custo das sessões da aba `tab` (todas as sessões dela, somadas).
    pub fn tab_cost(&self, tab: Uuid) -> Option<(f64, CostSource)> {
        let mut total = 0.0;
        let mut source = CostSource::ClaudeCode;
        let mut any = false;
        for record in self.records.iter().filter(|r| r.tab == tab) {
            if let Some((cost, src)) = record.cost() {
                total += cost;
                any = true;
                if src == CostSource::Orbit {
                    source = CostSource::Orbit;
                }
            }
        }
        any.then_some((total, source))
    }

    /// Soma dos custos de sessões atualizadas desde `since` que passam no filtro.
    pub fn totals(
        &self,
        since: Option<DateTime<Utc>>,
        keep: impl Fn(&UsageRecord) -> bool,
    ) -> CostTotals {
        let mut totals = CostTotals::default();
        for record in &self.records {
            if since.is_some_and(|s| record.updated_at < s) || !keep(record) {
                continue;
            }
            if let Some((cost, source)) = record.cost() {
                totals.usd += cost;
                totals.sessions += 1;
                totals.estimated |= source == CostSource::Orbit;
            }
        }
        totals
    }

    /// Sessões mais recentes primeiro.
    pub fn recent(&self, limit: usize) -> Vec<&UsageRecord> {
        let mut list: Vec<&UsageRecord> =
            self.records.iter().filter(|r| r.cost().is_some()).collect();
        list.sort_by_key(|r| std::cmp::Reverse(r.updated_at));
        list.truncate(limit);
        list
    }

    /// Apaga o histórico de custos (os últimos limites ficam).
    pub fn clear(&mut self) {
        self.records.clear();
    }

    /// CSV das sessões, para planilha ou reembolso.
    pub fn to_csv(&self) -> String {
        let mut out = String::from(
            "inicio,atualizado,projeto,modelo,cobranca,custo_usd,origem,entrada,saida,cache_lido,cache_gravado,sessao\n",
        );
        let mut list: Vec<&UsageRecord> = self.records.iter().collect();
        list.sort_by_key(|r| r.started_at);
        for r in list {
            let (cost, source) = r.cost().map_or((String::new(), ""), |(c, s)| {
                (
                    format!("{c:.4}"),
                    match (s, r.agent) {
                        (CostSource::ClaudeCode, AgentKind::Agy) => "antigravity",
                        (CostSource::ClaudeCode, _) => "claude_code",
                        (CostSource::Orbit, _) => "orbit",
                    },
                )
            });
            let fields = [
                r.started_at.to_rfc3339(),
                r.updated_at.to_rfc3339(),
                r.project.clone(),
                r.model.clone().unwrap_or_default(),
                format!("{:?}", r.billing).to_ascii_lowercase(),
                cost,
                source.to_string(),
                r.tokens.input.to_string(),
                r.tokens.output.to_string(),
                r.tokens.cache_read.to_string(),
                r.tokens.cache_creation.to_string(),
                r.id.clone(),
            ];
            let line: Vec<String> = fields.iter().map(|f| csv_field(f)).collect();
            out.push_str(&line.join(","));
            out.push('\n');
        }
        out
    }
}

fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\n']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

/// Início do dia local de `now`, em UTC.
pub fn start_of_local_day(now: DateTime<Utc>) -> DateTime<Utc> {
    let local = now.with_timezone(&chrono::Local);
    local
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|d| d.and_local_timezone(chrono::Local).earliest())
        .map_or(now - Duration::hours(24), |d| d.with_timezone(&Utc))
}

/// Valor em dólares para a tela: centavos, ou mais casas abaixo de um centavo. `comma` usa
/// vírgula decimal (português).
pub fn format_usd(value: f64, comma: bool) -> String {
    let text = if value > 0.0 && value < 0.01 {
        format!("{value:.4}")
    } else {
        format!("{value:.2}")
    };
    if comma {
        format!("US$ {}", text.replace('.', ","))
    } else {
        format!("US$ {text}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_conversation_resumed_in_another_tab_brings_its_cost() {
        let (old, new) = (Uuid::new_v4(), Uuid::new_v4());
        let mut history = UsageHistory::default();
        let update = |tab, usd| SessionUpdate {
            tab,
            conversation: Some("conversa".into()),
            tokens: Some(TokenUsage {
                input: 10,
                ..TokenUsage::default()
            }),
            status: Some(StatusSnapshot {
                session_id: Some("conversa".into()),
                cost_usd: Some(usd),
                ..StatusSnapshot::default()
            }),
            ..SessionUpdate::default()
        };
        history.apply(&update(old, 1.0), Utc::now());
        history.apply(&update(new, 1.5), Utc::now());
        assert_eq!(
            history.records.len(),
            1,
            "o transcript e o custo são da mesma conversa"
        );
        assert_eq!(history.tab_cost(old), None);
        assert_eq!(history.tab_cost(new), Some((1.5, CostSource::ClaudeCode)));
    }

    fn tokens(input: u64, output: u64, read: u64, write: u64) -> TokenUsage {
        TokenUsage {
            input,
            output,
            cache_read: read,
            cache_creation: write,
            cache_creation_1h: 0,
        }
    }

    #[test]
    fn prices_match_model_ids_from_every_platform() {
        let opus55 = price_for("claude-opus-5-5").unwrap();
        assert_eq!(opus55.input, 4.0);
        assert_eq!(price_for("claude-opus-5-6"), Some(opus55));
        assert_eq!(price_for("claude-sonnet-5-6").unwrap().input, 2.0);
        assert_eq!(price_for("claude-opus-5").unwrap().input, 5.0);
        assert_eq!(price_for("claude-opus-4-20250514").unwrap().input, 15.0);
        assert_eq!(price_for("claude-opus-4-5-20251101").unwrap().input, 5.0);
        assert_eq!(price_for("anthropic.claude-opus-5-5-v1:0").unwrap(), opus55);
        assert_eq!(
            price_for("us.anthropic.claude-sonnet-4-6").unwrap().input,
            3.0
        );
        assert_eq!(price_for("claude-sonnet-5-5[1m]").unwrap().cache_read, 0.10);
        assert_eq!(price_for("Claude-Haiku-4.5").unwrap().input, 1.0);
        assert_eq!(price_for("opus"), Some(opus55));
        assert_eq!(price_for("claude-fable-5-2").unwrap().cache_write, 10.0);
        assert!(price_for("gpt-5").is_none());
        assert!(price_for("<synthetic>").is_none());
    }

    #[test]
    fn estimates_cost_per_model() {
        let mut by_model = BTreeMap::new();
        by_model.insert(
            "claude-opus-5-5".to_string(),
            tokens(1_000_000, 100_000, 2_000_000, 400_000),
        );
        let (cost, missing) = estimate_by_model(&by_model);
        // 4 + 2 + 0.4 + 2 (400k * 5/M)
        assert!((cost - 8.4).abs() < 1e-9, "{cost}");
        assert!(!missing);
        by_model.insert("modelo-x".to_string(), tokens(10, 10, 0, 0));
        assert!(estimate_by_model(&by_model).1);
    }

    #[test]
    fn one_hour_cache_writes_cost_twice_the_input() {
        let price = price_for("claude-opus-5-5").unwrap();
        assert_eq!(price.cache_write, price.input * 1.25);
        assert_eq!(price.cache_write_1h, price.input * 2.0);
        let write = |total, one_hour| TokenUsage {
            cache_creation: total,
            cache_creation_1h: one_hour,
            ..TokenUsage::default()
        };
        let cost = |usage| estimate(&usage, price);
        assert!((cost(write(1_000_000, 0)) - 5.0).abs() < 1e-9);
        assert!((cost(write(1_000_000, 1_000_000)) - 8.0).abs() < 1e-9);
        // 400k at 1.25x and 600k at 2x.
        assert!((cost(write(1_000_000, 600_000)) - 6.8).abs() < 1e-9);
    }

    #[test]
    fn a_history_saved_before_the_1h_split_still_loads() {
        let old = r#"{"input":1,"output":2,"cache_read":3,"cache_creation":4}"#;
        let usage: TokenUsage = serde_json::from_str(old).unwrap();
        assert_eq!(usage, tokens(1, 2, 3, 4));
        assert_eq!(usage.cache_creation_5m(), 4);
    }

    #[test]
    fn cache_goes_from_warm_to_expiring_to_cold() {
        let start = Utc::now();
        let at = |secs| start + Duration::seconds(secs);
        for (ttl_secs, notice) in [(CACHE_TTL_5M_SECS, 60), (CACHE_TTL_1H_SECS, 300)] {
            let cache = CacheState {
                ttl_secs,
                last_activity: start,
                cached_tokens: 10,
            };
            assert_eq!(cache.expiry_notice_secs(), notice);
            let ttl = ttl_secs as i64;
            let soon = ttl - notice as i64;
            assert!(cache.is_warm(at(0)) && !cache.is_cold(at(0)));
            assert!(!cache.is_expiring_soon(at(soon - 1), notice));
            assert!(cache.is_expiring_soon(at(soon), notice));
            assert!(cache.is_warm(at(ttl - 1)));
            assert!(cache.is_cold(at(ttl)));
            assert!(!cache.is_expiring_soon(at(ttl), notice));
            assert_eq!(cache.time_left(at(ttl)), None);
            assert_eq!(cache.time_left(at(ttl - 50)).as_deref(), Some("50s"));
            assert_eq!(cache.time_left(at(ttl - 250)).as_deref(), Some("4m"));
            // The local clock is behind the transcript.
            assert_eq!(cache.remaining_secs(at(-30)), ttl_secs);
        }
    }

    #[test]
    fn cache_lifetime_follows_the_latest_write() {
        let now = Utc::now();
        let one_hour = TokenUsage {
            cache_creation_1h: 50,
            ..tokens(1, 1, 0, 50)
        };
        let first = CacheState::after_response(None, &one_hour, now).unwrap();
        assert_eq!((first.ttl_secs, first.cached_tokens), (3600, 50));
        // A read renews the cache and keeps its lifetime.
        let later = now + Duration::minutes(30);
        let read = CacheState::after_response(Some(&first), &tokens(1, 1, 50, 0), later).unwrap();
        assert_eq!((read.ttl_secs, read.last_activity), (3600, later));
        let short = CacheState::after_response(Some(&read), &tokens(1, 1, 50, 5), later).unwrap();
        assert_eq!((short.ttl_secs, short.cached_tokens), (300, 55));
        assert_eq!(
            CacheState::after_response(Some(&short), &tokens(9, 9, 0, 0), later),
            None
        );
    }

    #[test]
    fn context_warning_percent_is_optional_in_the_config() {
        let settings: UsageSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings.context_warn_pct, 60);
        assert!(!serde_json::to_string(&settings)
            .unwrap()
            .contains("context_warn_pct"));
    }

    const SUBSCRIPTION: &str = r#"{"session_id":"abc","model":{"id":"claude-opus-5-5","display_name":"Opus"},
        "cost":{"total_cost_usd":0.4123,"total_duration_ms":1000},
        "rate_limits":{"five_hour":{"used_percentage":23.5,"resets_at":1738425600},
        "seven_day":{"used_percentage":41.2,"resets_at":1738857600}}}"#;

    #[test]
    fn parses_status_line_json() {
        let s = parse_status(SUBSCRIPTION).unwrap();
        assert_eq!(s.session_id.as_deref(), Some("abc"));
        assert_eq!(s.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(s.cost_usd, Some(0.4123));
        let five = s.limits.five_hour.unwrap();
        assert_eq!(five.used_percent, 23.5);
        assert_eq!(five.resets_at.unwrap().timestamp(), 1_738_425_600);
        assert!(s.limits.is_subscription());

        let api = parse_status(r#"{"session_id":"x","cost":{"total_cost_usd":1.5}}"#).unwrap();
        assert!(api.limits.is_empty());
        assert_eq!(api.cost_usd, Some(1.5));

        let gateway = parse_status(
            r#"{"rate_limits":{"spend_limit":{"used_percentage":62.8,"resets_at":1740787200}}}"#,
        )
        .unwrap();
        assert_eq!(gateway.limits.spend.as_ref().unwrap().used_percent, 62.8);
        assert_eq!(
            refine_billing(Billing::Unknown, &gateway.limits),
            Billing::Gateway
        );
        assert!(parse_status("nada").is_none());
    }

    #[test]
    fn detects_billing_from_env() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert_eq!(
            detect_billing(env(&[("CLAUDE_CODE_USE_FOUNDRY", "1")])),
            Billing::Foundry
        );
        assert_eq!(
            detect_billing(env(&[
                ("CLAUDE_CODE_USE_FOUNDRY", "0"),
                ("ANTHROPIC_API_KEY", "k")
            ])),
            Billing::AnthropicApi
        );
        assert_eq!(
            detect_billing(env(&[("CLAUDE_CODE_USE_BEDROCK", "true")])),
            Billing::Bedrock
        );
        assert_eq!(detect_billing(env(&[])), Billing::Unknown);
    }

    #[test]
    fn display_mode_follows_preference_then_billing() {
        use BillingPreference as P;
        assert_eq!(
            display_mode(P::Auto, Billing::Subscription, false),
            DisplayMode::Limits
        );
        assert_eq!(
            display_mode(P::Auto, Billing::Foundry, true),
            DisplayMode::Cost
        );
        assert_eq!(
            display_mode(P::Auto, Billing::Unknown, true),
            DisplayMode::Limits
        );
        assert_eq!(
            display_mode(P::Auto, Billing::Unknown, false),
            DisplayMode::Cost
        );
        assert_eq!(
            display_mode(P::Api, Billing::Subscription, true),
            DisplayMode::Cost
        );
        assert_eq!(
            display_mode(P::Subscription, Billing::Foundry, false),
            DisplayMode::Limits
        );
    }

    #[test]
    fn hook_command_and_settings_chain_the_users_status_line() {
        let tab = Uuid::nil();
        let script = Path::new("/home/a/.config/orbit/agent-status/orbit-statusline.sh");
        let dir = Path::new("/home/a/.config/orbit/agent-status");
        let user = UserStatusLine {
            command: "bash ~/.claude/line.sh && echo x".into(),
            padding: Some(serde_json::json!(0)),
            refresh_interval: None,
        };
        let cmd = status_line_command(script, dir, tab, Some(&user), false).unwrap();
        assert_eq!(
            cmd,
            format!(
                "sh '{}' '{}' {tab} tee | ( bash ~/.claude/line.sh && echo x )",
                script.display(),
                dir.display()
            )
        );
        let plain = status_line_command(script, dir, tab, None, false).unwrap();
        assert!(!plain.contains("tee") && !plain.contains('|'));
        let win = hook_command(
            Path::new(r"C:\Users\a\AppData\Roaming\orbit\agent-status\orbit-statusline.ps1"),
            Path::new(r"C:\Users\a\AppData\Roaming\orbit\agent-status"),
            tab,
            false,
            true,
        )
        .unwrap();
        assert!(win.starts_with("powershell "));
        assert!(
            win.contains("'C:/Users/a/AppData/Roaming/orbit/agent-status/orbit-statusline.ps1'")
        );
        assert!(hook_command(Path::new("/it's/x.sh"), dir, tab, false, false).is_none());

        let arg = settings_arg(&cmd, Some(&user));
        let value: serde_json::Value = serde_json::from_str(&arg).unwrap();
        assert_eq!(value["statusLine"]["type"], "command");
        assert_eq!(value["statusLine"]["command"], cmd);
        assert_eq!(value["statusLine"]["padding"], 0);
    }

    fn chained(plan: StatusLinePlan) -> Option<String> {
        match plan {
            StatusLinePlan::Chain(line) => line.map(|l| l.command),
            StatusLinePlan::LeaveToClaude => Some("<claude>".into()),
        }
    }

    #[test]
    fn project_status_line_needs_a_trusted_folder() {
        let base = std::env::temp_dir().join(format!("orbit-costs-{}", Uuid::new_v4()));
        let home = base.join("home");
        let project = base.join("proj");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(project.join(".claude")).unwrap();
        fs::write(
            home.join("settings.json"),
            r#"{"statusLine":{"type":"command","command":"user-line"}}"#,
        )
        .unwrap();
        assert_eq!(
            chained(plan_status_line(Some(&home), &project, false)).as_deref(),
            Some("user-line")
        );
        fs::write(
            project.join(".claude").join("settings.json"),
            r#"{"statusLine":{"type":"command","command":"project-line","refreshInterval":5}}"#,
        )
        .unwrap();
        // Pasta não confiável: o comando do repositório nunca entra no --settings do Orbit.
        let untrusted = plan_status_line(Some(&home), &project, false);
        assert_eq!(untrusted, StatusLinePlan::LeaveToClaude);
        let global = base.join(".claude.json");
        assert!(!project_trusted(Some(&global), &project));
        fs::write(
            &global,
            serde_json::json!({"projects": {
                project.to_string_lossy(): {"hasTrustDialogAccepted": false}
            }})
            .to_string(),
        )
        .unwrap();
        assert!(!project_trusted(Some(&global), &project));
        // Confiança dada a uma pasta acima também vale, como no Claude Code.
        fs::write(
            &global,
            serde_json::json!({"projects": {
                base.to_string_lossy(): {"hasTrustDialogAccepted": true}
            }})
            .to_string(),
        )
        .unwrap();
        let trusted = project_trusted(Some(&global), &project);
        assert!(trusted);
        match plan_status_line(Some(&home), &project, trusted) {
            StatusLinePlan::Chain(Some(line)) => {
                assert_eq!(line.command, "project-line");
                assert_eq!(line.refresh_interval, Some(serde_json::json!(5)));
            }
            other => panic!("esperado a linha do projeto, veio {other:?}"),
        }
        // Projeto sem linha de status: vale a do usuário, mesmo sem confiança.
        fs::write(
            project.join(".claude").join("settings.json"),
            r#"{"model":"opus"}"#,
        )
        .unwrap();
        assert_eq!(
            chained(plan_status_line(Some(&home), &project, false)).as_deref(),
            Some("user-line")
        );
        assert_eq!(
            claude_global_config(None, Some(Path::new("/h"))),
            Some(PathBuf::from("/h/.claude.json"))
        );
        assert_eq!(
            claude_global_config(Some(Path::new("/c")), Some(Path::new("/h"))),
            Some(PathBuf::from("/c/.claude.json"))
        );
        let _ = fs::remove_dir_all(base);
    }

    #[cfg(unix)]
    #[test]
    fn shell_hook_saves_the_json_and_tees_it() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let base = std::env::temp_dir().join(format!("orbit-hook-{}", Uuid::new_v4()));
        let script = ensure_hook_script(&base, false).unwrap();
        let dir = status_dir(&base);
        let tab = Uuid::new_v4();
        let user = UserStatusLine {
            command: "tr a-z A-Z".into(),
            padding: None,
            refresh_interval: None,
        };
        let cmd = status_line_command(&script, &dir, tab, Some(&user), false).unwrap();
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(&cmd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(br#"{"cost":{"total_cost_usd":0.5}}"#)
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            r#"{"COST":{"TOTAL_COST_USD":0.5}}"#
        );
        let saved = fs::read_to_string(status_file(&base, tab)).unwrap();
        assert_eq!(parse_status(&saved).unwrap().cost_usd, Some(0.5));
        let _ = fs::remove_dir_all(base);
    }

    fn status(session: &str, cost: f64, limits: RateLimits) -> StatusSnapshot {
        StatusSnapshot {
            session_id: Some(session.into()),
            model: Some("claude-opus-5-5".into()),
            model_name: None,
            cost_usd: Some(cost),
            limits,
            ..StatusSnapshot::default()
        }
    }

    #[test]
    fn history_keeps_reported_cost_across_restarts_and_clear() {
        let tab = Uuid::new_v4();
        let now = Utc::now();
        let mut history = UsageHistory::default();
        let mut update = SessionUpdate {
            tab,
            project: "orbit".into(),
            billing: Billing::Foundry,
            status: Some(status("s1", 0.30, RateLimits::default())),
            ..SessionUpdate::default()
        };
        assert!(history.apply(&update, now));
        assert!(!history.apply(&update, now));
        update.status = Some(status("s1", 0.50, RateLimits::default()));
        history.apply(&update, now);
        // O processo recomeçou (retomada): a linha de status roda com zero antes da primeira
        // resposta, e o contador soma com o anterior.
        update.status = Some(status("s1", 0.0, RateLimits::default()));
        history.apply(&update, now);
        update.status = Some(status("s1", 0.10, RateLimits::default()));
        history.apply(&update, now);
        let r = history.record("s1").unwrap();
        assert!((r.reported_usd.unwrap() - 0.60).abs() < 1e-9);
        assert_eq!(r.billing, Billing::Foundry);
        assert_eq!(r.project, "orbit");
        // /clear abre outra sessão na mesma aba.
        update.status = Some(status("s2", 0.20, RateLimits::default()));
        history.apply(&update, now);
        let (tab_cost, source) = history.tab_cost(tab).unwrap();
        assert!((tab_cost - 0.80).abs() < 1e-9);
        assert_eq!(source, CostSource::ClaudeCode);
        let totals = history.totals(None, |_| true);
        assert_eq!(totals.sessions, 2);
        assert!(!totals.estimated);
    }

    #[test]
    fn history_uses_orbit_estimate_without_status_line_and_keeps_limits() {
        let tab = Uuid::new_v4();
        let now = Utc::now();
        let mut history = UsageHistory::default();
        let update = SessionUpdate {
            tab,
            project: "p".into(),
            billing: Billing::Unknown,
            status: None,
            tokens: Some(tokens(100, 10, 0, 0)),
            model: Some("claude-opus-5-5".into()),
            estimated_usd: Some(0.25),
            ..SessionUpdate::default()
        };
        history.apply(&update, now);
        assert_eq!(history.tab_cost(tab), Some((0.25, CostSource::Orbit)));
        assert!(history.totals(None, |_| true).estimated);

        let limits = RateLimits {
            five_hour: Some(LimitWindow {
                used_percent: 12.0,
                resets_at: Some(now + Duration::hours(2)),
            }),
            seven_day: None,
            spend: None,
        };
        let sub = SessionUpdate {
            status: Some(status(&tab.to_string(), 0.40, limits.clone())),
            ..update
        };
        history.apply(&sub, now);
        assert_eq!(history.limits.as_ref().unwrap().limits, limits);
        let r = history.record(&tab.to_string()).unwrap();
        assert_eq!(r.billing, Billing::Subscription);
        assert_eq!(r.cost(), Some((0.40, CostSource::ClaudeCode)));
        assert!(LimitsSnapshot::current(limits.five_hour.as_ref(), now).is_some());
        assert!(
            LimitsSnapshot::current(limits.five_hour.as_ref(), now + Duration::hours(3)).is_none()
        );

        let path = std::env::temp_dir().join(format!("orbit-usage-{}.json", Uuid::new_v4()));
        history.save(&path).unwrap();
        assert_eq!(UsageHistory::load(&path), history);
        let csv = history.to_csv();
        assert!(csv.starts_with("inicio,"));
        assert!(csv.contains("0.4000,claude_code"));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn formats_dollars() {
        assert_eq!(format_usd(1.234, false), "US$ 1.23");
        assert_eq!(format_usd(1.234, true), "US$ 1,23");
        assert_eq!(format_usd(0.0042, false), "US$ 0.0042");
        assert_eq!(format_usd(0.0, true), "US$ 0,00");
    }

    /// Formato da linha de status do Antigravity (docs de 12/2026, valores de exemplo).
    const AGY: &str = r#"{"session_id":"c0ffee","conversation_id":"c0ffee",
        "model":{"id":"Gemini 4 Argon (Medium)","display_name":"Gemini 4 Argon (Medium)","effort":"medium"},
        "context_window":{"total_input_tokens":88244,"total_output_tokens":61074,
          "context_window_size":1048576,"used_percentage":14.24,"remaining_percentage":85.76,
          "current_usage":{"input_tokens":63382,"output_tokens":346,
            "cache_creation_input_tokens":0,"cache_read_input_tokens":20857}},
        "quota":{
          "gemini-5h":{"remaining_fraction":0.75,"reset_time":"2026-12-19T15:00:00Z","reset_in_seconds":5400},
          "gemini-weekly":{"remaining_fraction":0.9378,"reset_time":"2026-12-24T07:50:32Z"},
          "claude-gpt-5h":{"remaining_fraction":0.1,"reset_in_seconds":600},
          "claude-gpt-weekly":{"remaining_fraction":0.5},
          "gemini-pro-daily":{"remaining_fraction":0.0}},
        "agent_state":"idle",
        "cost":{"total_usd":0.4213,"subagent_usd":0,"estimated":false}}"#;

    #[test]
    fn parses_antigravity_status_line() {
        let now = Utc.with_ymd_and_hms(2026, 12, 19, 13, 30, 0).unwrap();
        let s = parse_status_at(AGY, now).unwrap();
        assert_eq!(s.session_id.as_deref(), Some("c0ffee"));
        assert_eq!(s.cost_usd, Some(0.4213));
        let five = s.limits.five_hour.unwrap();
        assert!((five.used_percent - 25.0).abs() < 1e-9);
        assert_eq!(
            five.resets_at.unwrap().to_rfc3339(),
            "2026-12-19T15:00:00+00:00"
        );
        let week = s.limits.seven_day.unwrap();
        assert!(
            (week.used_percent - 6.22).abs() < 1e-9,
            "{}",
            week.used_percent
        );
        assert!(s.limits.is_subscription());
        let tokens = s.tokens.unwrap();
        assert_eq!((tokens.input, tokens.output), (88_244, 61_074));
        let context = s.context.unwrap();
        assert_eq!(context.window, 1_048_576);
        assert_eq!(context.used, 63_382 + 20_857);

        let usage = s.session_usage().unwrap();
        assert_eq!(usage.totals.total(), 88_244 + 61_074);
        assert_eq!(usage.model.as_deref(), Some("Gemini 4 Argon (Medium)"));
        assert_eq!(usage.context().unwrap().percent(), 8);

        // Com um modelo do grupo Claude + GPT, vale a cota desse grupo.
        let claude = AGY.replace("Gemini 4 Argon (Medium)", "Claude Sonnet 5.5");
        let s = parse_status_at(&claude, now).unwrap();
        let five = s.limits.five_hour.unwrap();
        assert!((five.used_percent - 90.0).abs() < 1e-9);
        assert_eq!(five.resets_at.unwrap(), now + Duration::seconds(600));
        assert!((s.limits.seven_day.unwrap().used_percent - 50.0).abs() < 1e-9);

        // Login com chave de API: sem cota, só o custo.
        let api = parse_status(r#"{"cost":{"total_usd":1.5,"estimated":true}}"#).unwrap();
        assert!(api.limits.is_empty());
        assert_eq!(api.cost_usd, Some(1.5));
        assert!(api.session_usage().is_none());
    }

    #[test]
    fn antigravity_status_line_command_and_settings() {
        let script = Path::new("/home/a/.config/orbit/agent-status/orbit-statusline.sh");
        let dir = Path::new("/home/a/.config/orbit/agent-status");
        let tab = Uuid::nil();
        let plain = agy_status_line_command(script, dir, tab, None, false).unwrap();
        assert_eq!(
            plain,
            format!("sh '{}' '{}' {tab}", script.display(), dir.display())
        );
        let settings: serde_json::Value =
            serde_json::from_str(&agy_settings_arg(&plain, None)).unwrap();
        assert_eq!(settings["statusLine"]["command"], plain.as_str());
        // Sem linha do usuário, a padrão (contexto e cota) continua aparecendo.
        assert_eq!(settings["statusLine"]["stack_with_default"], true);

        let user = AgyStatusLine {
            command: "~/bin/linha.sh".into(),
            padding: Some(1.into()),
            stack_with_default: false,
        };
        let chained = agy_status_line_command(script, dir, tab, Some(&user), false).unwrap();
        assert!(chained.ends_with(" tee | ( ~/bin/linha.sh )"), "{chained}");
        let settings: serde_json::Value =
            serde_json::from_str(&agy_settings_arg(&chained, Some(&user))).unwrap();
        assert_eq!(settings["statusLine"]["stack_with_default"], false);
        assert_eq!(settings["statusLine"]["padding"], 1);

        // Windows: o Antigravity roda pelo cmd, então aspas duplas.
        let win_script = Path::new(r"C:\Users\a\AppData\Roaming\orbit\agent-status\s.ps1");
        let win_dir = Path::new(r"C:\Users\a\AppData\Roaming\orbit\agent-status");
        let win = agy_status_line_command(win_script, win_dir, tab, None, true).unwrap();
        assert!(
            win.contains(r#"-File "C:/Users/a/AppData/Roaming/orbit/agent-status/s.ps1" "C:/Users/a/AppData/Roaming/orbit/agent-status" "#),
            "{win}"
        );
        assert!(
            agy_status_line_command(Path::new("C:/%x%/s.ps1"), win_dir, tab, None, true).is_none()
        );
    }

    #[test]
    fn reads_the_users_antigravity_status_line() {
        let dir = std::env::temp_dir().join(format!("orbit-agy-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        assert!(read_agy_status_line(&dir).is_none());
        fs::write(
            dir.join("settings.json"),
            r#"{"statusLine":{"type":"command","command":"oh-my-posh antigravity","stack_with_default":true}}"#,
        )
        .unwrap();
        let line = read_agy_status_line(&dir).unwrap();
        assert_eq!(line.command, "oh-my-posh antigravity");
        assert!(line.stack_with_default);
        fs::write(
            dir.join("settings.json"),
            r#"{"statusLine":{"command":"x","enabled":false}}"#,
        )
        .unwrap();
        assert!(read_agy_status_line(&dir).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn antigravity_sessions_keep_their_own_limits_and_tokens() {
        let now = Utc::now();
        let tab = Uuid::new_v4();
        let mut history = UsageHistory::default();
        let status = parse_status_at(AGY, now).unwrap();
        let update = SessionUpdate {
            tab,
            agent: Some(AgentKind::Agy),
            project: "orbit".into(),
            status: Some(status),
            ..SessionUpdate::default()
        };
        assert!(history.apply(&update, now));
        assert!(
            history.limits.is_none(),
            "não mistura com os limites do Claude"
        );
        let agy = history.limits_for(AgentKind::Agy).unwrap();
        assert!(agy.limits.is_subscription());
        let record = history.record("c0ffee").unwrap();
        assert_eq!(record.agent, AgentKind::Agy);
        assert_eq!(record.billing, Billing::Subscription);
        assert_eq!(record.tokens.total(), 88_244 + 61_074);
        assert_eq!(
            history.tab_cost(tab),
            Some((0.4213, CostSource::ClaudeCode))
        );
        assert!(history.to_csv().contains(",antigravity,"));
        // Registro antigo, sem o campo, continua sendo do Claude.
        let json = serde_json::to_string(&history).unwrap();
        let back: UsageHistory = serde_json::from_str(&json).unwrap();
        assert_eq!(back, history);
        let old = r#"{"records":[{"id":"a","tab":"00000000-0000-0000-0000-000000000000",
            "started_at":"2026-12-19T00:00:00Z","updated_at":"2026-12-19T00:00:00Z"}]}"#;
        let old: UsageHistory = serde_json::from_str(old).unwrap();
        assert_eq!(old.records[0].agent, AgentKind::Claude);
    }
}
