//! MANUAL mode of the orchestrator: user-defined tier -> provider/model table
//! and per-subtask overrides. Pure logic, no processes.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::agent::AgentKind;
use crate::orchestrator_plan::{model_for, ModelChoice, TaskTier};

/// How the model of each subtask is chosen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OrchestratorMode {
    #[default]
    Auto,
    Manual,
    /// Cheap executor for every step, strong advisor at three points.
    Advisor,
    /// Roles spread over the installed CLIs, with cross-review.
    Squad,
}

impl OrchestratorMode {
    pub fn is_default(&self) -> bool {
        *self == Self::Auto
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Manual => "Manual",
            Self::Advisor => "Advisor",
            Self::Squad => "Squad",
        }
    }
}

impl fmt::Display for ModelChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.effort {
            Some(e) => write!(f, "{} ({e})", self.model),
            None => f.write_str(&self.model),
        }
    }
}

/// Provider + model (+ effort) chosen by the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualEntry {
    /// Provider id (`claude`, `codex`, ...).
    pub provider: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

impl ManualEntry {
    pub fn new(kind: AgentKind, choice: &ModelChoice) -> Self {
        Self {
            provider: kind.id().to_string(),
            model: choice.model.clone(),
            effort: choice.effort.clone(),
        }
    }

    /// The provider/model pair, or `None` when the provider is unknown or the
    /// model is blank.
    pub fn resolved(&self) -> Option<(AgentKind, ModelChoice)> {
        let kind = AgentKind::from_id(&self.provider)?;
        let model = self.model.trim();
        if model.is_empty() {
            return None;
        }
        let effort = self
            .effort
            .as_deref()
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .map(str::to_string);
        Some((
            kind,
            ModelChoice {
                model: model.to_string(),
                effort,
            },
        ))
    }
}

/// Saved tier -> provider/model table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualProfile {
    pub light: ManualEntry,
    pub standard: ManualEntry,
    pub heavy: ManualEntry,
}

impl ManualProfile {
    /// The AUTO defaults of one provider, as an editable starting point.
    pub fn default_for(kind: AgentKind) -> Self {
        let e = |t| ManualEntry::new(kind, &model_for(kind, t));
        Self {
            light: e(TaskTier::Light),
            standard: e(TaskTier::Standard),
            heavy: e(TaskTier::Heavy),
        }
    }

    pub fn entry(&self, tier: TaskTier) -> &ManualEntry {
        match tier {
            TaskTier::Light => &self.light,
            TaskTier::Standard => &self.standard,
            TaskTier::Heavy => &self.heavy,
        }
    }

    pub fn set(&mut self, tier: TaskTier, entry: ManualEntry) {
        match tier {
            TaskTier::Light => self.light = entry,
            TaskTier::Standard => self.standard = entry,
            TaskTier::Heavy => self.heavy = entry,
        }
    }

    /// Normalize ids and replace invalid entries (unknown provider, blank
    /// model) by the Claude defaults.
    pub fn sanitized(mut self) -> Self {
        for &tier in TaskTier::ALL {
            let entry = self.entry(tier).clone();
            let fixed = match entry.resolved() {
                Some((kind, choice)) => ManualEntry::new(kind, &choice),
                None => ManualEntry::new(AgentKind::Claude, &model_for(AgentKind::Claude, tier)),
            };
            self.set(tier, fixed);
        }
        self
    }
}

/// Distinct models offered for a provider (union of its tier defaults).
pub fn model_options(kind: AgentKind) -> Vec<ModelChoice> {
    let mut out: Vec<ModelChoice> = Vec::new();
    for &tier in TaskTier::ALL {
        let c = model_for(kind, tier);
        if !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

/// Provider + model for one subtask.
///
/// - Auto: the active provider's tier default; profile and overrides ignored.
/// - Manual: the subtask override, else the profile entry of its tier, else
///   the active provider's default. Entries pointing at a provider that is not
///   in `available` are skipped, so a run never targets a missing CLI.
pub fn resolve_subtask_model(
    mode: OrchestratorMode,
    active: AgentKind,
    profile: Option<&ManualProfile>,
    override_entry: Option<&ManualEntry>,
    tier: TaskTier,
    available: &[AgentKind],
) -> (AgentKind, ModelChoice) {
    if mode == OrchestratorMode::Manual {
        let usable = |e: &ManualEntry| e.resolved().filter(|(k, _)| available.contains(k));
        if let Some(r) = override_entry.and_then(usable) {
            return r;
        }
        let from_profile = match profile {
            Some(p) => p.entry(tier).clone(),
            None => ManualProfile::default_for(active).entry(tier).clone(),
        };
        if let Some(r) = usable(&from_profile) {
            return r;
        }
    }
    (active, model_for(active, tier))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: &[AgentKind] = AgentKind::ALL;

    fn profile() -> ManualProfile {
        let mut p = ManualProfile::default_for(AgentKind::Claude);
        p.set(
            TaskTier::Heavy,
            ManualEntry {
                provider: "codex".into(),
                model: "gpt-5".into(),
                effort: Some("high".into()),
            },
        );
        p
    }

    #[test]
    fn auto_ignores_profile_and_override() {
        let ov = ManualEntry::new(AgentKind::Agy, &model_for(AgentKind::Agy, TaskTier::Light));
        let (k, m) = resolve_subtask_model(
            OrchestratorMode::Auto,
            AgentKind::Claude,
            Some(&profile()),
            Some(&ov),
            TaskTier::Heavy,
            ALL,
        );
        assert_eq!(k, AgentKind::Claude);
        assert_eq!(m.model, "opus");
    }

    #[test]
    fn manual_uses_profile_per_tier() {
        let p = profile();
        let r = |t| {
            resolve_subtask_model(
                OrchestratorMode::Manual,
                AgentKind::Claude,
                Some(&p),
                None,
                t,
                ALL,
            )
        };
        assert_eq!(r(TaskTier::Light).1.model, "haiku");
        let (k, m) = r(TaskTier::Heavy);
        assert_eq!(k, AgentKind::Codex);
        assert_eq!(m.to_string(), "gpt-5 (high)");
    }

    #[test]
    fn manual_override_beats_profile() {
        let ov = ManualEntry {
            provider: "agy".into(),
            model: "gemini-omni-1.2-flash".into(),
            effort: Some("low".into()),
        };
        let (k, m) = resolve_subtask_model(
            OrchestratorMode::Manual,
            AgentKind::Claude,
            Some(&profile()),
            Some(&ov),
            TaskTier::Heavy,
            ALL,
        );
        assert_eq!(k, AgentKind::Agy);
        assert_eq!(m.effort.as_deref(), Some("low"));
    }

    #[test]
    fn unavailable_or_invalid_entries_fall_back() {
        // codex not installed: Heavy profile entry skipped -> active default.
        let avail = [AgentKind::Claude];
        let (k, m) = resolve_subtask_model(
            OrchestratorMode::Manual,
            AgentKind::Claude,
            Some(&profile()),
            None,
            TaskTier::Heavy,
            &avail,
        );
        assert_eq!((k, m.model.as_str()), (AgentKind::Claude, "opus"));
        // invalid override is ignored and the profile applies.
        let bad = ManualEntry {
            provider: "nope".into(),
            model: "x".into(),
            effort: None,
        };
        let (k, m) = resolve_subtask_model(
            OrchestratorMode::Manual,
            AgentKind::Claude,
            Some(&profile()),
            Some(&bad),
            TaskTier::Standard,
            ALL,
        );
        assert_eq!((k, m.model.as_str()), (AgentKind::Claude, "sonnet"));
    }

    #[test]
    fn missing_profile_uses_active_provider_defaults() {
        let (k, m) = resolve_subtask_model(
            OrchestratorMode::Manual,
            AgentKind::Codex,
            None,
            None,
            TaskTier::Light,
            ALL,
        );
        assert_eq!((k, m.model.as_str()), (AgentKind::Codex, "gpt-5-mini"));
    }

    #[test]
    fn sanitized_repairs_invalid_entries() {
        let mut p = ManualProfile::default_for(AgentKind::Codex);
        p.light = ManualEntry {
            provider: "zzz".into(),
            model: "m".into(),
            effort: None,
        };
        p.standard = ManualEntry {
            provider: " Agy ".into(),
            model: " gemini-omni-1.2-flash ".into(),
            effort: Some("  ".into()),
        };
        let s = p.sanitized();
        assert_eq!(s.light.provider, "claude");
        assert_eq!(s.light.model, "haiku");
        assert_eq!(s.standard.provider, "agy");
        assert_eq!(s.standard.model, "gemini-omni-1.2-flash");
        assert_eq!(s.standard.effort, None);
    }

    #[test]
    fn model_options_are_distinct_per_provider() {
        let c = model_options(AgentKind::Claude);
        assert_eq!(c.len(), 3);
        let a = model_options(AgentKind::Agy);
        assert_eq!(a.len(), 3);
    }

    #[test]
    fn mode_and_profile_roundtrip_toml() {
        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct W {
            mode: OrchestratorMode,
            profile: ManualProfile,
        }
        let w = W {
            mode: OrchestratorMode::Manual,
            profile: profile(),
        };
        let s = toml::to_string(&w).unwrap();
        assert!(s.contains("mode = \"manual\""));
        assert_eq!(toml::from_str::<W>(&s).unwrap(), w);
    }
}
