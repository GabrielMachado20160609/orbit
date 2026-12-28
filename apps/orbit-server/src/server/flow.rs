//! The flow as the devices that watch it see it. The server runs no Orchestrator and does not
//! read the usage of its agents, so the view has neither runs nor metrics.

use orbit_core::flow::{FlowAgentSummary, FlowView};

use super::*;

/// Time between two looks at the flow while a device watches it.
const FLOW_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Debug, Default)]
pub(super) struct FlowPublisher {
    next_look: Option<Instant>,
}

impl RuntimeCore {
    pub(super) fn flow_view(&self) -> FlowView {
        FlowView::build(
            orbit_host::flow_view::asks(&self.approvals, |sid| self.session_title(sid)),
            None,
            &[],
            self.flow_agents(),
            orbit_host::flow_view::queue(&self.queue.list),
        )
    }

    fn flow_agents(&self) -> Vec<FlowAgentSummary> {
        let mut agents = Vec::new();
        for ws in &self.workspaces {
            for session in &ws.sessions {
                let Some(tracker) = self.trackers.get(&session.id) else {
                    continue;
                };
                if tracker.status().is_exited() {
                    continue;
                }
                agents.push(FlowAgentSummary {
                    session_id: session.id.to_string(),
                    workspace_id: ws.id.to_string(),
                    title: session.title.clone(),
                    agent_kind: session.agent_kind.map(|kind| kind.id().to_string()),
                    status: tracker.into(),
                    finished: tracker.is_finished(),
                    metrics: None,
                });
            }
        }
        agents
    }

    /// Sends the flow to the devices that watch it, if it changed.
    pub(super) fn tick_flow(&mut self, now: Instant) -> Vec<(String, RemoteMessage)> {
        if !self.proto.flow_is_watched() || self.flow.next_look.is_some_and(|at| now < at) {
            return Vec::new();
        }
        self.flow.next_look = Some(now + FLOW_INTERVAL);
        let view = self.flow_view();
        // The server has no share links: every device is an owner.
        self.proto.flow_notifications(view, now, |_| false)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::tests::{boot, temp_dir};
    use super::*;

    #[test]
    fn a_watcher_sees_the_queue_change_and_the_server_promises_only_what_it_has() {
        let base = temp_dir("flow");
        let project = base.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let mut core = boot(&base, &project);
        let offered = ServerBackend { core: &mut core }.capabilities();
        assert!(offered.iter().any(|c| c == capabilities::FLOW));
        for absent in [capabilities::FLOW_CONTROL, capabilities::SESSION_METRICS] {
            assert!(!offered.iter().any(|c| c == absent), "{absent}");
        }

        let mut proto = std::mem::take(&mut core.proto);
        let mut backend = ServerBackend { core: &mut core };
        let watch = RemoteMessage::WatchFlow;
        let out = dispatch_or_passthrough(&mut backend, &mut proto, "phone", None, watch);
        core.proto = proto;
        let DispatchOutcome::Handled(out) = out else {
            panic!("not handled");
        };
        assert!(matches!(
            out.as_slice(),
            [(_, RemoteMessage::FlowState { view, .. })] if *view == FlowView::default()
        ));

        let ws = core.workspaces[0].id;
        core.queue_add(ws, "fix the parser", None).unwrap();
        let later = Instant::now() + orbit_host::remote::FLOW_PUSH_MIN_INTERVAL;
        let out = core.tick_flow(later);
        assert!(matches!(
            out.as_slice(),
            [(_, RemoteMessage::FlowState { view, .. })] if view.queue[0].text == "fix the parser"
        ));
        assert!(core.tick_flow(later + FLOW_INTERVAL).is_empty());
        core.host.close_all();
        let _ = std::fs::remove_dir_all(&base);
    }
}
