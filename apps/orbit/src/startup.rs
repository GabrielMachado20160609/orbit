//! App startup: the window appears first and the saved sessions are then restored one at a time.
//!
//! [`StartupRestore`] only decides the order and what can be restored already; `OrbitApp` creates
//! terminals and processes. While a session is here, it exists in the tabs but has no terminal yet:
//! anything that deletes or saves per-session data must account for it (see `pending_session_ids`).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use orbit_core::{AgentKind, CommandBlock, SessionId, SessionKind};

use crate::tabs::FileId;

/// Interval between two restored sessions: one frame, so the window can draw and respond.
pub const TICK: Duration = Duration::from_millis(16);

/// Variable that enables startup timings on stderr (`ORBIT_STARTUP_TRACE=1`).
const TRACE_ENV: &str = "ORBIT_STARTUP_TRACE";

/// Saved session that has no terminal yet.
#[derive(Debug, Clone)]
pub struct PendingSessionRestore {
    pub session_id: SessionId,
    pub kind: SessionKind,
    pub agent_kind: Option<AgentKind>,
    pub custom_agent: Option<String>,
    pub cwd: PathBuf,
    pub blocks: Vec<CommandBlock>,
}

impl PendingSessionRestore {
    /// Built-in agents need the path found by `detect_agents`. Shells and custom agents (which
    /// resolve their own command) do not wait.
    fn needs_agent_detection(&self) -> bool {
        self.kind == SessionKind::Agent && self.custom_agent.is_none()
    }
}

/// Queue of what is left to restore after the window opens.
#[derive(Debug, Default)]
pub struct StartupRestore {
    sessions: VecDeque<PendingSessionRestore>,
    lsp: VecDeque<(FileId, PathBuf)>,
    agents_ready: bool,
    window_ready: bool,
    /// A `StartupRestoreTick` is already on the way.
    ticking: bool,
}

impl StartupRestore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enqueue_session(&mut self, item: PendingSessionRestore) {
        self.sessions.push_back(item);
    }

    /// Moves `ids` to the front of the queue, in this order. The others keep their relative order.
    pub fn prioritize(&mut self, ids: &[SessionId]) {
        for id in ids.iter().rev() {
            if let Some(item) = self.remove(*id) {
                self.sessions.push_front(item);
            }
        }
    }

    pub fn enqueue_lsp(&mut self, file_id: FileId, root: PathBuf) {
        self.lsp.push_back((file_id, root));
    }

    pub fn mark_window_ready(&mut self) {
        self.window_ready = true;
    }

    pub fn window_ready(&self) -> bool {
        self.window_ready
    }

    pub fn mark_agents_ready(&mut self) {
        self.agents_ready = true;
    }

    fn is_ready(&self, item: &PendingSessionRestore) -> bool {
        self.window_ready && (self.agents_ready || !item.needs_agent_detection())
    }

    /// The next session that can be restored. An agent waiting for detection does not hold back the
    /// shells queued after it.
    pub fn next_ready_session(&mut self) -> Option<PendingSessionRestore> {
        let index = self.sessions.iter().position(|s| self.is_ready(s))?;
        self.sessions.remove(index)
    }

    /// Takes `id` out of the queue to restore it now. `None` if it is not queued or cannot be
    /// restored yet; in the latter case it stays queued.
    pub fn take_session(&mut self, id: SessionId) -> Option<PendingSessionRestore> {
        let index = self
            .sessions
            .iter()
            .position(|s| s.session_id == id && self.is_ready(s))?;
        self.sessions.remove(index)
    }

    /// The next file for the language server, only after all sessions.
    pub fn take_lsp(&mut self) -> Option<(FileId, PathBuf)> {
        if !self.window_ready || !self.sessions.is_empty() {
            return None;
        }
        self.lsp.pop_front()
    }

    pub fn contains(&self, id: SessionId) -> bool {
        self.sessions.iter().any(|s| s.session_id == id)
    }

    pub fn pending_session_ids(&self) -> Vec<SessionId> {
        self.sessions.iter().map(|s| s.session_id).collect()
    }

    /// The session was closed or already got a terminal some other way.
    pub fn forget(&mut self, id: SessionId) {
        self.remove(id);
    }

    fn remove(&mut self, id: SessionId) -> Option<PendingSessionRestore> {
        let index = self.sessions.iter().position(|s| s.session_id == id)?;
        self.sessions.remove(index)
    }

    /// Window open, agents detected and queue empty. Nothing is queued again after this.
    pub fn is_done(&self) -> bool {
        self.window_ready && self.agents_ready && self.sessions.is_empty() && self.lsp.is_empty()
    }

    /// Is there anything a tick can restore now?
    fn has_ready_work(&self) -> bool {
        if self.sessions.is_empty() {
            self.window_ready && !self.lsp.is_empty()
        } else {
            self.sessions.iter().any(|s| self.is_ready(s))
        }
    }

    /// `true` when a tick must be scheduled: there is ready work and no tick on the way. While
    /// stalled waiting for detection, the queue only resumes on another call.
    pub fn begin_tick(&mut self) -> bool {
        let start = !self.ticking && self.has_ready_work();
        self.ticking |= start;
        start
    }

    /// The scheduled tick arrived.
    pub fn end_tick(&mut self) {
        self.ticking = false;
    }
}

/// Startup timings on stderr. When disabled, it only holds a `None`.
pub struct StartupTrace {
    clock: Option<(Instant, Instant)>,
}

impl StartupTrace {
    pub fn from_env() -> Self {
        Self::new(std::env::var_os(TRACE_ENV).is_some_and(|v| v == "1"))
    }

    fn new(enabled: bool) -> Self {
        let now = enabled.then(Instant::now);
        Self {
            clock: now.map(|now| (now, now)),
        }
    }

    /// End of `phase`: prints the total since the start and the time since the previous mark.
    pub fn mark(&mut self, phase: &str) {
        if let Some((start, last)) = self.clock.as_mut() {
            let now = Instant::now();
            eprintln!(
                "orbit startup: {phase}: {:.1} ms (+{:.1} ms)",
                now.duration_since(*start).as_secs_f64() * 1000.0,
                now.duration_since(*last).as_secs_f64() * 1000.0,
            );
            *last = now;
        }
    }

    /// Last mark: nothing is printed after it.
    pub fn finish(&mut self, phase: &str) {
        self.mark(phase);
        self.clock = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn shell() -> PendingSessionRestore {
        PendingSessionRestore {
            session_id: Uuid::new_v4(),
            kind: SessionKind::Shell,
            agent_kind: None,
            custom_agent: None,
            cwd: PathBuf::from("."),
            blocks: Vec::new(),
        }
    }

    fn agent() -> PendingSessionRestore {
        PendingSessionRestore {
            kind: SessionKind::Agent,
            agent_kind: Some(AgentKind::Claude),
            ..shell()
        }
    }

    fn custom_agent() -> PendingSessionRestore {
        PendingSessionRestore {
            kind: SessionKind::Agent,
            custom_agent: Some("mine".to_string()),
            ..shell()
        }
    }

    /// Queue with `items` and their ids, in the same order.
    fn queue(items: Vec<PendingSessionRestore>) -> (StartupRestore, Vec<SessionId>) {
        let ids = items.iter().map(|i| i.session_id).collect();
        let mut restore = StartupRestore::new();
        for item in items {
            restore.enqueue_session(item);
        }
        (restore, ids)
    }

    fn drain(restore: &mut StartupRestore) -> Vec<SessionId> {
        std::iter::from_fn(|| restore.next_ready_session())
            .map(|s| s.session_id)
            .collect()
    }

    #[test]
    fn active_tab_then_active_workspace_then_the_rest() {
        let (mut restore, ids) = queue((0..6).map(|_| shell()).collect());
        // Active workspace: 2, 3 and 4. Active tab: 4 and 3, in this pane order.
        restore.prioritize(&[ids[2], ids[3], ids[4]]);
        restore.prioritize(&[ids[4], ids[3]]);
        restore.mark_window_ready();
        assert_eq!(
            drain(&mut restore),
            [ids[4], ids[3], ids[2], ids[0], ids[1], ids[5]]
        );
    }

    #[test]
    fn prioritize_ignores_unknown_sessions() {
        let (mut restore, ids) = queue(vec![shell(), shell()]);
        restore.prioritize(&[Uuid::new_v4(), ids[1]]);
        assert_eq!(restore.pending_session_ids(), [ids[1], ids[0]]);
    }

    #[test]
    fn nothing_leaves_before_the_window() {
        let (mut restore, ids) = queue(vec![shell(), agent()]);
        restore.enqueue_lsp(Uuid::new_v4(), PathBuf::from("."));
        restore.mark_agents_ready();
        assert!(restore.next_ready_session().is_none());
        assert!(restore.take_session(ids[0]).is_none());
        assert!(restore.take_lsp().is_none());
        assert!(!restore.begin_tick());
        assert_eq!(restore.pending_session_ids(), ids);
    }

    #[test]
    fn shells_and_custom_agents_do_not_wait_for_detection() {
        let (mut restore, ids) = queue(vec![agent(), shell(), custom_agent(), agent()]);
        restore.mark_window_ready();
        assert_eq!(drain(&mut restore), [ids[1], ids[2]]);
        assert_eq!(restore.pending_session_ids(), [ids[0], ids[3]]);
        assert!(!restore.is_done());

        restore.mark_agents_ready();
        assert_eq!(drain(&mut restore), [ids[0], ids[3]]);
        assert!(restore.is_done());
    }

    #[test]
    fn take_session_restores_on_demand_only_once() {
        let (mut restore, ids) = queue(vec![shell(), agent(), shell()]);
        restore.mark_window_ready();
        assert_eq!(
            restore.take_session(ids[2]).map(|s| s.session_id),
            Some(ids[2])
        );
        assert!(restore.take_session(ids[2]).is_none());
        // The agent still without detection stays queued.
        assert!(restore.take_session(ids[1]).is_none());
        assert!(restore.contains(ids[1]));
        restore.mark_agents_ready();
        assert!(restore.take_session(ids[1]).is_some());
        assert_eq!(drain(&mut restore), [ids[0]]);
    }

    #[test]
    fn forget_drops_a_closed_session() {
        let (mut restore, ids) = queue(vec![shell(), shell()]);
        restore.mark_window_ready();
        restore.mark_agents_ready();
        restore.forget(ids[0]);
        restore.forget(ids[0]);
        assert!(!restore.contains(ids[0]));
        assert_eq!(restore.pending_session_ids(), [ids[1]]);
        restore.forget(ids[1]);
        assert!(restore.is_done());
    }

    #[test]
    fn language_servers_come_after_every_session() {
        let (mut restore, _) = queue(vec![shell(), agent()]);
        let file = Uuid::new_v4();
        restore.enqueue_lsp(file, PathBuf::from("project"));
        restore.mark_window_ready();
        assert!(restore.next_ready_session().is_some());
        assert!(restore.take_lsp().is_none());
        restore.mark_agents_ready();
        assert!(restore.next_ready_session().is_some());
        assert!(!restore.is_done());
        assert_eq!(restore.take_lsp(), Some((file, PathBuf::from("project"))));
        assert!(restore.is_done());
    }

    #[test]
    fn is_done_waits_for_window_and_agents_even_with_an_empty_queue() {
        let mut restore = StartupRestore::new();
        assert!(!restore.is_done());
        restore.mark_window_ready();
        assert!(!restore.is_done());
        restore.mark_agents_ready();
        assert!(restore.is_done());
    }

    #[test]
    fn only_one_tick_is_scheduled_and_it_resumes_after_detection() {
        let (mut restore, _) = queue(vec![shell(), agent()]);
        restore.mark_window_ready();
        assert!(restore.begin_tick());
        assert!(!restore.begin_tick());
        restore.end_tick();
        assert!(restore.next_ready_session().is_some());
        // Only the agent waiting for detection is left: no busy looping.
        assert!(!restore.begin_tick());
        restore.mark_agents_ready();
        assert!(restore.begin_tick());
    }

    #[test]
    fn trace_is_silent_when_off_and_stops_after_finish() {
        let mut off = StartupTrace::new(false);
        off.mark("phase");
        assert!(off.clock.is_none());
        let mut on = StartupTrace::new(true);
        on.mark("phase");
        assert!(on.clock.is_some());
        on.finish("end");
        assert!(on.clock.is_none());
    }
}
