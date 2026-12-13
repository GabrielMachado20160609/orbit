//! Model and reasoning effort chosen for one agent tab.
//!
//! The flags are the same ones the orchestrator already passes in headless
//! runs (`orchestrator_plan::headless_command`), so both paths stay in sync:
//! Claude `--model`/`--effort`, Codex `-m` and `-c model_reasoning_effort`,
//! Gemini `-m` and Antigravity `--effort`.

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
    !matches!(kind, AgentKind::Agy)
}

/// Whether the CLI takes a reasoning effort flag.
pub fn supports_effort(kind: AgentKind) -> bool {
    !matches!(kind, AgentKind::Gemini)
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
            AgentKind::Claude => "--model",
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
            _ => args.extend(["--effort".to_string(), effort]),
        }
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
            option_args(AgentKind::Gemini, &opts(Some("gemini-pro"), Some("high"))),
            ["-m", "gemini-pro"]
        );
        assert_eq!(
            option_args(AgentKind::Agy, &opts(Some("x"), Some("low"))),
            ["--effort", "low"]
        );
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
    fn catalog_and_summary() {
        assert_eq!(model_names(AgentKind::Claude), ["haiku", "sonnet", "opus"]);
        assert_eq!(model_names(AgentKind::Codex), ["gpt-5-mini", "gpt-5"]);
        assert!(model_names(AgentKind::Agy).is_empty());
        assert!(!supports_effort(AgentKind::Gemini));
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
