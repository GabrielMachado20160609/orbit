//! The flow as the devices that watch it see it: open requests, Orchestrator runs, agents with
//! their metrics, and the queue.

use orbit_core::flow::{FlowAgentSummary, FlowView, SessionMetrics};

use super::*;

impl OrbitApp {
    pub(super) fn remote_flow_view(&self) -> FlowView {
        FlowView::build(
            orbit_host::flow_view::asks(&self.approvals.pending, |sid| self.session_tab_title(sid)),
            self.orchestrator.flow_summary(),
            &self.orchestrator.history,
            self.flow_agents(Utc::now(), true),
            orbit_host::flow_view::queue(&self.queue.list),
        )
    }

    /// The parts of [`Self::remote_flow_view`] that decide the activity rail badge.
    pub(super) fn flow_badge_view(&self) -> FlowView {
        FlowView::build(
            orbit_host::flow_view::asks(&self.approvals.pending, |sid| self.session_tab_title(sid)),
            self.orchestrator.flow_summary(),
            &[],
            self.flow_agents(Utc::now(), false),
            Vec::new(),
        )
    }

    pub(super) fn remote_session_metrics(&self) -> Vec<SessionMetrics> {
        let agents = self.flow_agents(Utc::now(), true).into_iter();
        agents.filter_map(|agent| agent.metrics).collect()
    }

    /// Agents that are running, in the order of the tabs.
    fn flow_agents(&self, now: DateTime<Utc>, with_metrics: bool) -> Vec<FlowAgentSummary> {
        let sessions = self
            .workspaces
            .iter()
            .flat_map(|w| w.sessions.iter().map(move |s| (w.id, s.id)));
        sessions
            .filter_map(|(workspace, sid)| {
                let tracker = self.agent_trackers.get(&sid)?;
                if tracker.status().is_exited() {
                    return None;
                }
                let kind = self.session_active_agent(sid).map(AgentKind::id);
                let (session_id, workspace_id) = (sid.to_string(), workspace.to_string());
                let usage = self.agent_usage.get(&sid).filter(|_| with_metrics);
                let metrics = usage.map(|usage| {
                    SessionMetrics::new(&session_id, &workspace_id, kind)
                        .with_usage(usage, self.config.usage.context_warn_pct, now)
                        .with_cost_usd(self.usage_history.tab_cost(sid).map(|(usd, _)| usd))
                });
                Some(FlowAgentSummary {
                    session_id,
                    workspace_id,
                    title: self.session_tab_title(sid),
                    agent_kind: kind.map(str::to_string),
                    status: tracker.into(),
                    finished: tracker.is_finished(),
                    metrics,
                })
            })
            .collect()
    }

    /// Sends the flow to the devices that watch it, if it changed.
    pub(super) fn publish_flow(&mut self) -> Task<Message> {
        if !self.remote.proto.flow_is_watched() {
            return Task::none();
        }
        let view = self.remote_flow_view();
        let guests = self.remote.guest_devices();
        let updates = self
            .remote
            .proto
            .flow_notifications(view, Instant::now(), |id| guests.contains(id));
        Task::batch(
            updates
                .into_iter()
                .map(|(device, message)| self.send_remote_message(device, message)),
        )
    }
}
