//! What the desktop app tells the activity recorder. Only facts leave the UI thread: git, diffs
//! and the file on disk belong to the recorder.

use orbit_core::agent_costs::{estimate, estimate_by_model, price_for};
use orbit_core::agent_usage::{SessionUsage, TokenUsage};
use orbit_host::activity::{ActivityFact, DayUsage};

use super::*;

impl OrbitApp {
    /// An agent stopped: counts one turn when a request was open in its tab.
    pub(super) fn count_turn(&mut self, sid: SessionId) {
        if !self.turns.finished(sid) {
            return;
        }
        if let Some(session) = self.session_ref(sid) {
            self.activity.record(ActivityFact::TurnFinished {
                session: sid,
                cwd: session.cwd.clone(),
            });
        }
    }

    /// Records the daily tokens of an agent tab when its usage changed.
    pub(super) fn record_usage(
        &mut self,
        sid: SessionId,
        reader: &UsageReader,
        usage: &SessionUsage,
        conversation: Option<&str>,
    ) {
        if !self.activity.enabled() || self.agent_usage.get(&sid) == Some(usage) {
            return;
        }
        let Some(session) = self.session_ref(sid) else {
            return;
        };
        let cwd = session.cwd.clone();
        let transcript = match reader {
            UsageReader::Claude(reader) => reader.path().and_then(|p| p.file_stem()),
            _ => None,
        };
        if let Some(transcript) = transcript {
            // Days before the tab opened are the past of a resumed conversation.
            let opened = session
                .created_at
                .with_timezone(&chrono::Local)
                .date_naive();
            let days = usage
                .by_day
                .range(opened..)
                .map(|(day, models)| {
                    let tokens = models.values().map(TokenUsage::total).sum();
                    let cost = estimate_by_model(models).0;
                    let cost_micros = (cost * 1e6) as u64;
                    (
                        *day,
                        DayUsage {
                            tokens,
                            cost_micros,
                        },
                    )
                })
                .collect();
            self.activity.record(ActivityFact::Conversation {
                id: transcript.to_string_lossy().into_owned(),
                cwd,
                days,
            });
        } else {
            // Codex and Antigravity report running totals.
            let cost = self.usage_history.tab_cost(sid).map(|(usd, _)| usd);
            let cost = cost.or_else(|| {
                let price = price_for(usage.model.as_deref()?)?;
                Some(estimate(&usage.totals, price))
            });
            self.activity.record(ActivityFact::Cumulative {
                id: conversation.map_or_else(|| sid.to_string(), str::to_string),
                cwd,
                tokens: usage.totals.total(),
                cost_micros: (cost.unwrap_or(0.0) * 1e6) as u64,
            });
        }
    }

    /// Every editor save goes through here; `before` is the previously saved text.
    pub(super) fn editor_saved(&mut self, id: FileId, before: String) {
        let Some(doc) = self.editors.get(&id) else {
            return;
        };
        let path = doc.path.clone();
        if self.activity.enabled() && before != doc.saved_text() {
            self.activity.record(ActivityFact::EditorSave {
                path: path.clone(),
                folder: self.active_workspace_root(),
                before,
                after: doc.saved_text().to_string(),
            });
        }
        self.note_editor_save(Some(path));
    }
}
