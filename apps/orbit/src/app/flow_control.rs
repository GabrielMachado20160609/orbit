//! What a paired device asks of the Flow: start a run, approve, stop or rerun it, and read a
//! step (`capabilities::FLOW_CONTROL`). Guests never get here: the dispatcher refuses them.

use orbit_core::remote::flow_errors;
use orbit_core::FlowBudget;
use orbit_host::flow_runner::RunLimits;
use orbit_host::remote::FlowStartRequest;

use super::*;
use crate::orchestrator_ui::RunnerConfig;

/// Longest task a device may send, in bytes.
const MAX_TASK_BYTES: usize = 8 * 1024;

/// What a run started from a device chose.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct RemoteRun {
    /// `None` keeps the mode set on this computer.
    pub(super) mode: Option<OrchestratorMode>,
    /// `None` keeps the planning agent set on this computer.
    pub(super) agent: Option<AgentKind>,
    max_parallel: Option<usize>,
    budget: FlowBudget,
}

impl RemoteRun {
    /// Validates what the device sent. The task comes back trimmed.
    fn parse(request: &FlowStartRequest) -> Result<(String, Self), &'static str> {
        let task = request.task.trim();
        if task.is_empty() {
            return Err(flow_errors::EMPTY_TASK);
        }
        if task.len() > MAX_TASK_BYTES {
            return Err(flow_errors::TASK_TOO_LONG);
        }
        let (mode, max_parallel) = match request.mode.as_deref() {
            None => (None, None),
            Some("sequential") => (Some(OrchestratorMode::Auto), Some(1)),
            Some("parallel") => (Some(OrchestratorMode::Auto), None),
            Some("squad") => (Some(OrchestratorMode::Squad), None),
            Some(_) => return Err(flow_errors::UNKNOWN_MODE),
        };
        let agent = match request.agent.as_deref() {
            None => None,
            Some(id) => Some(AgentKind::from_id(id).ok_or(flow_errors::UNKNOWN_AGENT)?),
        };
        if request.max_cost_micros == Some(0)
            || request.max_tokens == Some(0)
            || request.max_nodes == Some(0)
        {
            return Err(flow_errors::INVALID_BUDGET);
        }
        let budget = FlowBudget {
            max_cost_micros: request.max_cost_micros,
            max_tokens: request.max_tokens,
            max_nodes: request
                .max_nodes
                .map(|n| usize::try_from(n).unwrap_or(usize::MAX)),
        };
        let run = Self {
            mode,
            agent,
            max_parallel,
            budget,
        };
        Ok((task.to_string(), run))
    }

    /// Applies what every run from a device must obey: the plan waits for approval and no
    /// agent skips permissions, whatever this computer is set to.
    pub(super) fn lock_down(&self, cfg: &mut RunnerConfig) {
        cfg.skip_permissions = false;
        cfg.limits = RunLimits {
            require_approval: true,
            max_parallel: self.max_parallel,
            budget: self.budget,
        };
        if let Some(squad) = cfg.squad.as_mut() {
            squad.budget = self.budget;
        }
    }
}

/// The project a device named. There is no fallback to the one on screen.
fn flow_workspace<'a>(
    workspaces: &'a [Workspace],
    workspace_id: &str,
) -> Result<&'a Workspace, &'static str> {
    requested_workspace(workspaces, workspace_id)
        .ok()
        .flatten()
        .ok_or(flow_errors::WORKSPACE_NOT_FOUND)
}

impl OrbitApp {
    pub(super) fn remote_flow_start(
        &mut self,
        request: &FlowStartRequest,
    ) -> Result<String, &'static str> {
        let workspace = flow_workspace(&self.workspaces, &request.workspace_id)?;
        let (task, run) = RemoteRun::parse(request)?;
        // A start that is still reading notes counts as a run too.
        if self.orchestrator.is_active() || self.flow_start_pending() {
            return Err(flow_errors::BUSY);
        }
        let (vaults, context) = self.remote_flow_vaults(workspace, &task);
        let target = RunTarget {
            cwd: workspace.cwd.clone(),
            workspace_name: workspace.name.clone(),
            vaults,
            session_env: self.workspace_env(Some(workspace)),
        };
        if !self.start_orchestrator_run_with(task, None, target, context, Some(run)) {
            return Err(flow_errors::AGENT_UNAVAILABLE);
        }
        Ok(self.orchestrator.run_id().to_string())
    }

    pub(super) fn remote_flow_node(
        &self,
        request_id: &str,
        run_id: &str,
        node_id: &str,
    ) -> Result<RemoteMessage, &'static str> {
        let record = self
            .orchestrator
            .run_record(run_id)
            .ok_or(flow_errors::RUN_NOT_FOUND)?;
        orbit_host::flow_node::node_details(request_id, &record, node_id)
    }

    /// The task that reads the patch of a step off the UI thread and sends it to the device.
    pub(super) fn remote_flow_diff(
        &self,
        device_id: &str,
        request_id: &str,
        run_id: &str,
        node_id: &str,
    ) -> Result<Task<Message>, &'static str> {
        let record = self
            .orchestrator
            .run_record(run_id)
            .ok_or(flow_errors::RUN_NOT_FOUND)?;
        if !record.subtasks.iter().any(|node| node.id == node_id) {
            return Err(flow_errors::NODE_NOT_FOUND);
        }
        // The folder of the live run first, then the projects open here.
        let live = self
            .orchestrator
            .cfg
            .as_ref()
            .filter(|_| self.orchestrator.run_id() == record.id)
            .map(|cfg| cfg.cwd.clone());
        let repos: Vec<PathBuf> = live
            .into_iter()
            .chain(self.workspaces.iter().map(|w| w.cwd.clone()))
            .collect();
        let (request_id, node_id) = (request_id.to_string(), node_id.to_string());
        Ok(self.run_remote_background(device_id.to_string(), move || {
            let result = orbit_host::flow_node::node_diff(&record, &node_id, &repos);
            let (commit, diff, truncated, error) = match result {
                Ok(done) => (done.commit, done.diff, done.truncated, None),
                Err(error) => (None, String::new(), false, Some(error.to_string())),
            };
            vec![RemoteMessage::FlowDiff {
                request_id,
                run_id: record.id,
                node_id,
                commit,
                diff,
                truncated,
                error,
            }]
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(task: &str) -> FlowStartRequest {
        FlowStartRequest {
            task: task.into(),
            ..FlowStartRequest::default()
        }
    }

    #[test]
    fn an_unknown_or_missing_workspace_never_falls_back() {
        let workspaces = [Workspace::new("api", PathBuf::from("/api"))];
        let id = workspaces[0].id.to_string();
        assert!(flow_workspace(&workspaces, &id).is_ok());
        let unknown = WorkspaceId::new_v4().to_string();
        for bad in ["", "  ", "not-an-id", unknown.as_str()] {
            assert_eq!(
                flow_workspace(&workspaces, bad).map(|w| w.id),
                Err(flow_errors::WORKSPACE_NOT_FOUND),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn start_requests_are_validated() {
        let (task, run) = RemoteRun::parse(&request("  fix it \n")).unwrap();
        assert_eq!((task.as_str(), run), ("fix it", RemoteRun::default()));
        let with = |change: fn(&mut FlowStartRequest)| {
            let mut req = request("t");
            change(&mut req);
            RemoteRun::parse(&req).map(|(_, run)| run)
        };
        assert_eq!(
            RemoteRun::parse(&request(" ")),
            Err(flow_errors::EMPTY_TASK)
        );
        assert_eq!(
            RemoteRun::parse(&request(&"x".repeat(MAX_TASK_BYTES + 1))),
            Err(flow_errors::TASK_TOO_LONG)
        );
        assert_eq!(
            with(|r| r.mode = Some("yolo".into())),
            Err(flow_errors::UNKNOWN_MODE)
        );
        assert_eq!(
            with(|r| r.agent = Some("nope".into())),
            Err(flow_errors::UNKNOWN_AGENT)
        );
        assert_eq!(
            with(|r| r.max_nodes = Some(0)),
            Err(flow_errors::INVALID_BUDGET)
        );
        let sequential = with(|r| r.mode = Some("sequential".into())).unwrap();
        assert_eq!(sequential.max_parallel, Some(1));
        let squad = with(|r| r.mode = Some("squad".into())).unwrap();
        assert_eq!(squad.mode, Some(OrchestratorMode::Squad));
    }

    #[test]
    fn a_run_from_a_device_waits_for_approval_and_keeps_permissions() {
        let mut cfg =
            RunnerConfig::resolve(orchestrator_providers(&[]).first(), std::env::temp_dir())
                .expect("a provider")
                .with_squad(Default::default(), Default::default(), &[]);
        // Even if this computer had allowed everything.
        cfg.skip_permissions = true;
        let mut req = request("t");
        req.max_cost_micros = Some(5);
        req.max_nodes = Some(2);
        let (_, run) = RemoteRun::parse(&req).unwrap();
        run.lock_down(&mut cfg);
        assert!(!cfg.skip_permissions);
        assert!(cfg.limits.require_approval);
        let squad = cfg.squad.expect("squad");
        assert_eq!(squad.budget, cfg.limits.budget);
        assert_eq!(squad.budget.max_cost_micros, Some(5));
        assert_eq!(squad.budget.max_nodes, Some(2));
    }
}
