//! Provider registry for the model orchestrator.
//!
//! Providers are the local agent CLIs already known to [`crate::agent`]. This
//! module is pure: it only combines detection results with the user's saved
//! choice, so it is trivially testable.

use std::path::PathBuf;

use crate::agent::{AgentKind, DetectedAgent};

/// A provider the orchestrator can use, with its availability on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrchestratorProvider {
    pub kind: AgentKind,
    /// Stable identifier persisted in `config.toml` (`claude`, `codex`, ...).
    pub id: String,
    pub name: String,
    pub resolved_path: Option<PathBuf>,
    pub available: bool,
}

/// All known providers in default priority order, flagged by availability.
pub fn orchestrator_providers(detected: &[DetectedAgent]) -> Vec<OrchestratorProvider> {
    AgentKind::ALL
        .iter()
        .map(|&kind| {
            let resolved_path = detected
                .iter()
                .find(|d| d.kind == kind)
                .and_then(|d| d.resolved_path.clone());
            OrchestratorProvider {
                kind,
                id: kind.id().to_string(),
                name: kind.display_name().to_string(),
                available: resolved_path.is_some(),
                resolved_path,
            }
        })
        .collect()
}

/// Resolve the active provider. A saved choice wins only when it is a known and
/// available provider; otherwise falls back to the first available one in
/// default order (`claude`, `codex`, `agy`, ...).
pub fn resolve_active_provider<'a>(
    providers: &'a [OrchestratorProvider],
    saved: Option<&str>,
) -> Option<&'a OrchestratorProvider> {
    let saved = saved.and_then(AgentKind::from_id);
    saved
        .and_then(|kind| providers.iter().find(|p| p.kind == kind && p.available))
        .or_else(|| providers.iter().find(|p| p.available))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detected(kinds: &[AgentKind]) -> Vec<DetectedAgent> {
        AgentKind::ALL
            .iter()
            .map(|&k| {
                let path = kinds
                    .contains(&k)
                    .then(|| PathBuf::from(format!("/usr/bin/{}", k.id())));
                DetectedAgent::new(k, path)
            })
            .collect()
    }

    #[test]
    fn lists_every_provider_with_availability_in_order() {
        let list = orchestrator_providers(&detected(&[AgentKind::Codex, AgentKind::Agy]));
        let ids: Vec<_> = list.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(
            ids,
            ["claude", "codex", "agy", "copilot", "opencode", "qwen"]
        );
        let avail: Vec<_> = list.iter().map(|p| p.available).collect();
        assert_eq!(avail, [false, true, true, false, false, false]);
        assert_eq!(list[0].name, "Claude Code");
        assert!(list[1].resolved_path.is_some());
    }

    #[test]
    fn empty_detection_marks_all_unavailable() {
        let list = orchestrator_providers(&[]);
        assert_eq!(list.len(), AgentKind::ALL.len());
        assert!(list.iter().all(|p| !p.available));
        assert!(resolve_active_provider(&list, Some("claude")).is_none());
    }

    #[test]
    fn default_is_first_available_in_order() {
        let list = orchestrator_providers(&detected(&[AgentKind::Agy, AgentKind::Codex]));
        assert_eq!(resolve_active_provider(&list, None).unwrap().id, "codex");
    }

    #[test]
    fn saved_choice_wins_when_available() {
        let list = orchestrator_providers(&detected(&[AgentKind::Claude, AgentKind::Agy]));
        assert_eq!(
            resolve_active_provider(&list, Some(" Agy ")).unwrap().id,
            "agy"
        );
    }

    #[test]
    fn invalid_or_unavailable_saved_choice_falls_back() {
        let list = orchestrator_providers(&detected(&[AgentKind::Codex, AgentKind::Agy]));
        assert_eq!(
            resolve_active_provider(&list, Some("nope")).unwrap().id,
            "codex"
        );
        assert_eq!(
            resolve_active_provider(&list, Some("claude")).unwrap().id,
            "codex"
        );
    }
}
