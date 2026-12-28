//! Agent requests awaiting an answer. The desktop app and `orbit-server` keep the same list and
//! send the same messages to the devices.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use orbit_core::agent_hooks::{self, Ask, AskKind, Decision};
use orbit_core::remote::{RemoteAsk, RemoteMessage};
use orbit_core::{SessionId, WaitReason};

use crate::notices::NoticeKind;

/// Id of a request, drawn by the hooks listener.
pub type AskId = SessionId;

#[derive(Debug, Clone)]
pub struct PendingAsk {
    pub id: AskId,
    pub session: SessionId,
    pub ask: Arc<Ask>,
    pub since: DateTime<Utc>,
}

/// Discreet record of a request answered automatically by the autonomy policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoApprovedEntry {
    pub session: SessionId,
    pub tab: String,
    pub tool: String,
    pub summary: String,
    pub at: DateTime<Utc>,
}

/// Maximum number of entries kept in the in-memory auto-approval log.
pub const MAX_AUTO_LOG: usize = 30;

/// Open requests, from oldest to newest. How long the list stays still before accepting a click: a
/// new request, or the next one when one leaves, may take the button's place in the middle of a
/// double click.
const SETTLE: Duration = Duration::from_millis(600);

#[derive(Debug, Default)]
pub struct Approvals {
    list: Vec<PendingAsk>,
    /// Last time the requests changed place on screen: one arrived, left or opened.
    changed: Option<Instant>,
    /// Last answer of each agent, for the notice that it finished.
    last_words: HashMap<SessionId, String>,
    /// Recent history of auto-approved requests (newest to oldest).
    auto_log: Vec<AutoApprovedEntry>,
}

impl Approvals {
    pub fn add(&mut self, pending: PendingAsk) {
        self.list.retain(|p| p.id != pending.id);
        self.list.push(pending);
        self.changed = Some(Instant::now());
    }

    /// The cards moved on the screen without a request coming or going.
    pub fn moved(&mut self) {
        self.changed = Some(Instant::now());
    }

    pub fn remove(&mut self, id: AskId) -> Option<PendingAsk> {
        let at = self.list.iter().position(|p| p.id == id)?;
        self.changed = Some(Instant::now());
        Some(self.list.remove(at))
    }

    /// The requests have been on screen long enough for the person to have seen which one they
    /// clicked.
    pub fn settled(&self, now: Instant) -> bool {
        self.changed
            .is_none_or(|at| now.saturating_duration_since(at) >= SETTLE)
    }

    pub fn get(&self, id: AskId) -> Option<&PendingAsk> {
        self.list.iter().find(|p| p.id == id)
    }

    /// The oldest request of the session (an agent with subagents may have several).
    pub fn first_of(&self, session: SessionId) -> Option<&PendingAsk> {
        self.list.iter().find(|p| p.session == session)
    }

    /// The agent finished answering.
    pub fn finished(&mut self, session: SessionId, message: Option<String>) {
        match message {
            Some(message) => self.last_words.insert(session, message),
            None => self.last_words.remove(&session),
        };
    }

    /// Snippet that explains a notice: what the agent asks for or its answer.
    pub fn detail_of(&self, session: SessionId, kind: NoticeKind) -> Option<&str> {
        match kind {
            NoticeKind::Finished => self.last_words.get(&session).map(String::as_str),
            kind if kind.is_urgent() => self.first_of(session).map(|p| p.ask.summary.as_str()),
            _ => None,
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &PendingAsk> {
        self.list.iter()
    }

    /// Records an auto-approval in the recent history (limited to [`MAX_AUTO_LOG`]).
    pub fn record_auto_approved(&mut self, entry: AutoApprovedEntry) {
        self.auto_log.insert(0, entry);
        if self.auto_log.len() > MAX_AUTO_LOG {
            self.auto_log.truncate(MAX_AUTO_LOG);
        }
    }

    /// Recent auto-approval entries, from newest to oldest.
    pub fn auto_log(&self) -> &[AutoApprovedEntry] {
        &self.auto_log
    }

    /// Clears the auto-approval history.
    pub fn clear_auto_log(&mut self) {
        self.auto_log.clear();
    }

    /// Removes the auto-approval entries tied to a session that was closed.
    pub fn remove_session_auto_log(&mut self, session: SessionId) {
        self.auto_log.retain(|entry| entry.session != session);
    }
}

/// Reason for waiting shown by the agent state.
pub fn wait_reason(ask: &Ask) -> WaitReason {
    match ask.kind {
        AskKind::Tool => WaitReason::Permission,
        AskKind::Question => WaitReason::Question,
        AskKind::Plan => WaitReason::Plan,
    }
}

/// Message that shows the request on a device. `tab` is the tab name.
pub fn request_message(pending: &PendingAsk, tab: &str) -> RemoteMessage {
    let ask = &pending.ask;
    let wants = agent_hooks::wants(ask);
    RemoteMessage::ApprovalRequest {
        id: pending.id.to_string(),
        session_id: pending.session.to_string(),
        summary: format!("{tab} {wants}: {}", ask.summary),
        ask: Some(RemoteAsk {
            kind: ask.kind,
            tab: tab.to_string(),
            wants,
            subject: ask.summary.clone(),
            detail: ask.detail.clone(),
            cut: ask.cut,
            questions: ask.questions.clone(),
        }),
    }
}

/// Decision that came from a device.
pub fn decision(approve: bool, reason: Option<String>, answers: Vec<String>) -> Decision {
    match (approve, answers.is_empty()) {
        (false, _) => Decision::Deny(reason),
        (true, true) => Decision::Allow,
        (true, false) => Decision::Answer(answers),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_core::agent_hooks::Signal;

    fn pending(session: SessionId, tool: &str, input: &str) -> PendingAsk {
        let body = format!(
            r#"{{"hook_event_name":"PermissionRequest","tool_name":"{tool}","tool_input":{input}}}"#
        );
        let Some(Signal::Ask(ask)) = agent_hooks::parse(&serde_json::from_str(&body).unwrap())
        else {
            panic!("pedido");
        };
        PendingAsk {
            id: AskId::new_v4(),
            session,
            ask: Arc::new(*ask),
            since: Utc::now(),
        }
    }

    #[test]
    fn the_oldest_request_of_a_session_comes_first() {
        let session = SessionId::new_v4();
        let mut approvals = Approvals::default();
        let first = pending(session, "Bash", r#"{"command":"ls"}"#);
        let second = pending(session, "Write", r#"{"file_path":"/a","content":"x"}"#);
        approvals.add(first.clone());
        approvals.add(second.clone());
        approvals.add(pending(SessionId::new_v4(), "Bash", "{}"));
        assert_eq!(approvals.first_of(session).map(|p| p.id), Some(first.id));
        assert!(approvals.remove(first.id).is_some());
        assert!(approvals.remove(first.id).is_none());
        assert_eq!(approvals.first_of(session).map(|p| p.id), Some(second.id));
        assert_eq!(approvals.iter().count(), 2);

        // The notice carries the oldest request, or the answer of whoever finished.
        assert_eq!(
            approvals.detail_of(session, NoticeKind::Permission),
            Some("/a")
        );
        assert_eq!(approvals.detail_of(session, NoticeKind::Finished), None);
        approvals.finished(session, Some("Pronto.".into()));
        assert_eq!(
            approvals.detail_of(session, NoticeKind::Finished),
            Some("Pronto.")
        );
        assert_eq!(approvals.detail_of(session, NoticeKind::Waiting), None);
    }

    #[test]
    fn the_phone_gets_the_request_in_words_and_in_parts() {
        let p = pending(SessionId::new_v4(), "Bash", r#"{"command":"npm test"}"#);
        let RemoteMessage::ApprovalRequest { summary, ask, .. } = request_message(&p, "loja")
        else {
            panic!("expected an approval request");
        };
        assert_eq!(summary, "loja wants to run a command: npm test");
        let ask = ask.unwrap();
        assert_eq!(
            (ask.tab.as_str(), ask.subject.as_str()),
            ("loja", "npm test")
        );
        assert_eq!(ask.kind, AskKind::Tool);
        assert_eq!(wait_reason(&p.ask), WaitReason::Permission);
    }

    #[test]
    fn device_decisions_map_to_the_three_answers() {
        assert_eq!(decision(true, None, Vec::new()), Decision::Allow);
        assert_eq!(
            decision(true, None, vec!["A".into()]),
            Decision::Answer(vec!["A".into()])
        );
        assert_eq!(
            decision(false, Some("não".into()), vec!["A".into()]),
            Decision::Deny(Some("não".into()))
        );
    }

    #[test]
    fn auto_approved_log_is_newest_first_and_bounded() {
        let mut approvals = Approvals::default();
        let session = SessionId::new_v4();
        let t0 = Utc::now();
        for i in 0..(MAX_AUTO_LOG + 5) {
            approvals.record_auto_approved(AutoApprovedEntry {
                session,
                tab: "Claude".into(),
                tool: "Bash".into(),
                summary: format!("cmd-{i}"),
                at: t0,
            });
        }
        assert_eq!(approvals.auto_log().len(), MAX_AUTO_LOG);
        assert_eq!(
            approvals.auto_log()[0].summary,
            format!("cmd-{}", MAX_AUTO_LOG + 4)
        );
        let other = SessionId::new_v4();
        approvals.record_auto_approved(AutoApprovedEntry {
            session: other,
            tab: "Codex".into(),
            tool: "Read".into(),
            summary: "lib.rs".into(),
            at: t0,
        });
        approvals.remove_session_auto_log(session);
        assert_eq!(approvals.auto_log().len(), 1);
        assert_eq!(approvals.auto_log()[0].session, other);
        approvals.clear_auto_log();
        assert!(approvals.auto_log().is_empty());
    }
}
