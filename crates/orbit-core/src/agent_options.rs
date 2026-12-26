//! Model and reasoning effort chosen for one agent tab.
//!
//! The flags are the same ones the orchestrator already passes in headless
//! runs (`orchestrator_plan::headless_command`), so both paths stay in sync:
//! Claude `--model`/`--effort`, Codex `-m` and `-c model_reasoning_effort`,
//! and Antigravity `--effort`.

use serde::{Deserialize, Serialize};

use crate::orchestrator_manual::model_options;
use crate::AgentKind;

/// Reasoning effort levels offered in the selector, as the CLIs spell them.
pub const EFFORT_LEVELS: &[&str] = &["low", "medium", "high"];

/// Longest model name kept (a hand-edited state file can hold anything).
const MAX_MODEL_CHARS: usize = 64;

/// Per-tab choice; `None` leaves the CLI on its own default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentRunOptions {
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl AgentRunOptions {
    /// Drops empty values, unknown effort levels and odd model names, and what
    /// the CLI of `kind` cannot take.
    pub fn sanitized(self, kind: AgentKind) -> Self {
        let model = self
            .model
            .map(|m| m.trim().to_string())
            .filter(|m| supports_model(kind) && is_model_name(m));
        let effort = self
            .effort
            .map(|e| e.trim().to_ascii_lowercase())
            .filter(|e| supports_effort(kind) && EFFORT_LEVELS.contains(&e.as_str()));
        Self { model, effort }
    }

    pub fn is_default(&self) -> bool {
        self.model.is_none() && self.effort.is_none()
    }
}

pub fn is_model_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name.chars().count() <= MAX_MODEL_CHARS
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '/' | '@'))
}

/// Whether the CLI takes a model flag in interactive mode.
pub fn supports_model(kind: AgentKind) -> bool {
    // O OpenCode 2 só aceita `-m` em `opencode run`.
    !matches!(kind, AgentKind::Agy | AgentKind::OpenCode)
}

/// Whether the CLI takes a reasoning effort flag.
pub fn supports_effort(kind: AgentKind) -> bool {
    !matches!(kind, AgentKind::OpenCode | AgentKind::Qwen)
}

/// Model names offered for `kind`, from the orchestrator's catalog.
pub fn model_names(kind: AgentKind) -> Vec<String> {
    if !supports_model(kind) {
        return Vec::new();
    }
    let mut names: Vec<String> = Vec::new();
    for choice in model_options(kind) {
        if !names.contains(&choice.model) {
            names.push(choice.model);
        }
    }
    names
}

/// Models a phone can choose for `kind`: the catalog, Claude's own aliases and the ones in `used`
/// (other tabs and the default of Configurações > Agentes). The host refuses any other.
pub fn offered_models<'a>(kind: AgentKind, used: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut names = model_names(kind);
    let aliases = match kind {
        AgentKind::Claude => CLAUDE_MODEL_CHOICES,
        _ => &[],
    };
    for model in aliases.iter().copied().chain(used) {
        if supports_model(kind) && is_model_name(model) && !names.iter().any(|n| n == model) {
            names.push(model.to_string());
        }
    }
    names
}

/// Portuguese label for an effort level.
pub fn effort_label(effort: &str) -> &'static str {
    match effort {
        "low" => "Baixo",
        "medium" => "Médio",
        "high" => "Alto",
        _ => "Padrão",
    }
}

/// Extra arguments for the interactive CLI of `kind`.
pub fn option_args(kind: AgentKind, options: &AgentRunOptions) -> Vec<String> {
    let options = options.clone().sanitized(kind);
    let mut args = Vec::new();
    if let Some(model) = options.model {
        let flag = match kind {
            AgentKind::Claude | AgentKind::Copilot | AgentKind::Qwen => "--model",
            _ => "-m",
        };
        args.extend([flag.to_string(), model]);
    }
    if let Some(effort) = options.effort {
        match kind {
            AgentKind::Codex => {
                args.extend([
                    "-c".to_string(),
                    format!("model_reasoning_effort=\"{effort}\""),
                ]);
            }
            AgentKind::Copilot => args.extend(["--reasoning-effort".to_string(), effort]),
            _ => args.extend(["--effort".to_string(), effort]),
        }
    }
    args
}

/// Defaults for every new Claude tab (Configurações > Agentes), saved in `config.toml` as
/// `[claude_defaults]`. All off by default, so Claude Code keeps its own defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClaudeDefaults {
    /// Start with `--dangerously-skip-permissions` (no permission prompts).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub skip_permissions: bool,
    /// `--model` when the tab did not pick one in "Modelo e esforço".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// `--advisor`: stronger model Claude Code consults at key moments.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub advisor: Option<String>,
}

impl ClaudeDefaults {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Models offered as Claude's default main model (aliases Claude Code resolves itself).
pub const CLAUDE_MODEL_CHOICES: &[&str] = &["sonnet", "opus", "haiku", "fable"];
/// Models offered as Claude's advisor. Haiku can't act as one.
pub const CLAUDE_ADVISOR_CHOICES: &[&str] = &["opus", "sonnet", "fable"];

/// Arguments the defaults add to a Claude tab. A model picked for the tab wins over the
/// default model; odd names (hand-edited config) are dropped.
pub fn claude_default_args(defaults: &ClaudeDefaults, tab: &AgentRunOptions) -> Vec<String> {
    let mut args = Vec::new();
    if defaults.skip_permissions {
        args.push("--dangerously-skip-permissions".to_string());
    }
    let tab_has_model = tab.clone().sanitized(AgentKind::Claude).model.is_some();
    if !tab_has_model {
        if let Some(model) = defaults
            .model
            .as_deref()
            .map(str::trim)
            .filter(|m| is_model_name(m))
        {
            args.extend(["--model".to_string(), model.to_string()]);
        }
    }
    if let Some(advisor) = defaults
        .advisor
        .as_deref()
        .map(str::trim)
        .filter(|m| is_model_name(m))
    {
        args.extend(["--advisor".to_string(), advisor.to_string()]);
    }
    args
}

/// Short text for the tab chip, e.g. `sonnet · alto`; `None` on defaults.
pub fn summary(options: &AgentRunOptions) -> Option<String> {
    let parts: Vec<String> = options
        .model
        .iter()
        .cloned()
        .chain(
            options
                .effort
                .iter()
                .map(|e| effort_label(e).to_lowercase()),
        )
        .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(model: Option<&str>, effort: Option<&str>) -> AgentRunOptions {
        AgentRunOptions {
            model: model.map(str::to_string),
            effort: effort.map(str::to_string),
        }
    }

    #[test]
    fn claude_defaults_add_flags_and_tab_model_wins() {
        let defaults = ClaudeDefaults {
            skip_permissions: true,
            model: Some("sonnet".into()),
            advisor: Some("opus".into()),
        };
        assert_eq!(
            claude_default_args(&defaults, &AgentRunOptions::default()),
            [
                "--dangerously-skip-permissions",
                "--model",
                "sonnet",
                "--advisor",
                "opus"
            ]
        );
        assert_eq!(
            claude_default_args(&defaults, &opts(Some("opus"), None)),
            ["--dangerously-skip-permissions", "--advisor", "opus"]
        );
        assert!(claude_default_args(&ClaudeDefaults::default(), &opts(None, None)).is_empty());
        let odd = ClaudeDefaults {
            skip_permissions: false,
            model: Some("--rm -rf".into()),
            advisor: Some(" ".into()),
        };
        assert!(claude_default_args(&odd, &opts(None, None)).is_empty());
    }

    #[test]
    fn claude_defaults_round_trip_and_stay_out_of_config_when_unset() {
        #[derive(Serialize, Deserialize, Default)]
        struct Wrap {
            #[serde(default, skip_serializing_if = "ClaudeDefaults::is_default")]
            claude_defaults: ClaudeDefaults,
        }
        assert_eq!(toml::to_string(&Wrap::default()).unwrap().trim(), "");
        let set = Wrap {
            claude_defaults: ClaudeDefaults {
                skip_permissions: true,
                model: Some("sonnet".into()),
                advisor: Some("opus".into()),
            },
        };
        let text = toml::to_string(&set).unwrap();
        let back: Wrap = toml::from_str(&text).unwrap();
        assert_eq!(back.claude_defaults, set.claude_defaults);
        let partial: Wrap = toml::from_str("[claude_defaults]\nadvisor = \"opus\"\n").unwrap();
        assert!(!partial.claude_defaults.skip_permissions);
        assert_eq!(partial.claude_defaults.advisor.as_deref(), Some("opus"));
    }

    #[test]
    fn args_follow_each_cli_and_skip_defaults() {
        let both = opts(Some("opus"), Some("high"));
        assert_eq!(
            option_args(AgentKind::Claude, &both),
            ["--model", "opus", "--effort", "high"]
        );
        assert_eq!(
            option_args(AgentKind::Codex, &opts(Some("gpt-5"), Some("medium"))),
            ["-m", "gpt-5", "-c", "model_reasoning_effort=\"medium\""]
        );
        assert_eq!(
            option_args(AgentKind::Agy, &opts(Some("x"), Some("low"))),
            ["--effort", "low"]
        );
        assert_eq!(
            option_args(AgentKind::Copilot, &opts(Some("auto"), Some("low"))),
            ["--model", "auto", "--reasoning-effort", "low"]
        );
        assert_eq!(
            option_args(
                AgentKind::Qwen,
                &opts(Some("qwen3-coder-plus"), Some("high"))
            ),
            ["--model", "qwen3-coder-plus"]
        );
        assert!(!supports_effort(AgentKind::Qwen));
        assert!(option_args(AgentKind::OpenCode, &both).is_empty());
        assert!(option_args(AgentKind::Claude, &AgentRunOptions::default()).is_empty());
    }

    #[test]
    fn sanitize_drops_bad_values_so_nothing_odd_reaches_the_command_line() {
        let s = opts(Some("  sonnet "), Some(" HIGH ")).sanitized(AgentKind::Claude);
        assert_eq!(s, opts(Some("sonnet"), Some("high")));
        assert_eq!(
            opts(Some("a b"), Some("max")).sanitized(AgentKind::Claude),
            AgentRunOptions::default()
        );
        assert_eq!(
            opts(Some("--dangerous"), None).sanitized(AgentKind::Codex),
            AgentRunOptions::default()
        );
        assert_eq!(
            opts(Some(&"m".repeat(65)), None).sanitized(AgentKind::Claude),
            AgentRunOptions::default()
        );
        assert!(opts(Some(""), Some(""))
            .sanitized(AgentKind::Claude)
            .is_default());
    }

    #[test]
    fn phones_get_the_catalog_and_what_the_computer_already_uses() {
        let used = ["claude-opus-4-1", "opus", "--resume", "a b", ""];
        assert_eq!(
            offered_models(AgentKind::Claude, used),
            ["haiku", "sonnet", "opus", "fable", "claude-opus-4-1"]
        );
        assert_eq!(
            offered_models(AgentKind::Codex, []),
            model_names(AgentKind::Codex)
        );
        assert!(offered_models(AgentKind::Agy, used).is_empty());
    }

    #[test]
    fn catalog_and_summary() {
        assert_eq!(model_names(AgentKind::Claude), ["haiku", "sonnet", "opus"]);
        assert_eq!(model_names(AgentKind::Codex), ["gpt-5-mini", "gpt-5"]);
        assert!(model_names(AgentKind::Agy).is_empty());
        assert!(!supports_effort(AgentKind::Qwen));
        assert_eq!(
            summary(&opts(Some("sonnet"), Some("high"))).as_deref(),
            Some("sonnet · alto")
        );
        assert_eq!(
            summary(&opts(None, Some("medium"))).as_deref(),
            Some("médio")
        );
        assert_eq!(summary(&AgentRunOptions::default()), None);
    }
}
