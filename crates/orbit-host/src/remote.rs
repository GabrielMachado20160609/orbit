//! Pure logic of the Orbit remote protocol (without Iced and without tokio).
//!
//! Shared between the desktop app (`apps/orbit`) and the headless server (`apps/orbit-server`):
//! terminal output credit windows, isolation of read-only guests, payload validation and dispatch
//! of [`RemoteMessage`] behind the [`HostBackend`] trait.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use chrono::DateTime;
use orbit_core::agent_hooks::Decision;
use orbit_core::flow::{FlowView, SessionMetrics};
use orbit_core::orchestrator_history::OrchestratorRunRecord;
use orbit_core::remote::{
    capabilities, error_codes, flow_errors, queue_errors, validate_remote_size, CreditWindow,
    FlowControlAction, FlowNodeDetails, RemoteAgentChoice, RemoteAgentStatus, RemoteMessage,
    RemoteOrchestratorRun, RemotePushTarget, RemoteSessionKind, RemoteSessionSummary,
    RemoteWorkspaceSummary, SequencedChunk, PROTOCOL_VERSION,
};
use orbit_core::{AgentKind, SessionId, Workspace, WorkspaceId};

use crate::approvals;

use crate::sizes::SizeClaims;
use crate::uploads::{Chunk, Uploads};

/// Maximum size of keyboard input sent by a remote device (64 KiB).
pub const MAX_REMOTE_INPUT_BYTES: usize = 64 * 1024;
/// Maximum size of the prompt of an agent started remotely.
pub const MAX_REMOTE_PROMPT_BYTES: usize = 8192;
/// Maximum raw bytes per `TerminalOutput` chunk.
pub const MAX_TERMINAL_CHUNK: usize = 8 * 1024;
/// Maximum chunks queued per subscription before the oldest ones are dropped.
pub const MAX_TERMINAL_QUEUE: usize = 256;
/// Default number of Orchestrator runs returned in `ListOrchestratorRuns`.
pub const DEFAULT_ORCHESTRATOR_RUNS: usize = 20;
/// Cap of Orchestrator runs returned in `ListOrchestratorRuns`.
pub const MAX_ORCHESTRATOR_RUNS: usize = 50;

/// Queue requests remembered so they are not added twice.
const MAX_REMEMBERED_REQUESTS: usize = 256;

/// Shortest time between two flow updates sent to the same device.
pub const FLOW_PUSH_MIN_INTERVAL: Duration = Duration::from_secs(1);

/// What a device asks about the update of the host. It never says what to install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfUpdateRequest {
    Check,
    Start { interrupt_sessions: bool },
}

/// What a [`RemoteMessage::FlowStart`] asks for. It has no permission setting on purpose.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FlowStartRequest {
    pub workspace_id: String,
    pub task: String,
    pub mode: Option<String>,
    pub agent: Option<String>,
    pub max_cost_micros: Option<u64>,
    pub max_tokens: Option<u64>,
    pub max_nodes: Option<u32>,
}

/// What to do with a request from a guest (a device that joined by link).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestDecision {
    /// Answer as for any device (`Hello`, `Ping`, the shared tab).
    Allow,
    /// Answer with the list filtered down to the shared tab.
    FilteredWorkspaces,
    /// Refuse: the guest only reads one tab.
    Deny,
}

/// Guests read the shared tab and nothing else: they do not type, open agents, approve, or see
/// other tabs, files, Git, notes or the Orchestrator.
pub fn guest_decision(message: &RemoteMessage, shared_session: &str) -> GuestDecision {
    match message {
        RemoteMessage::Hello { .. } | RemoteMessage::Ping { .. } => GuestDecision::Allow,
        RemoteMessage::ListWorkspaces => GuestDecision::FilteredWorkspaces,
        RemoteMessage::Subscribe { session_id, .. } | RemoteMessage::Ack { session_id, .. }
            if session_id == shared_session =>
        {
            GuestDecision::Allow
        }
        _ => GuestDecision::Deny,
    }
}

/// Effective run limit for `ListOrchestratorRuns { limit }`.
pub fn orchestrator_runs_limit(limit: Option<u32>) -> usize {
    limit
        .map(|n| usize::try_from(n).unwrap_or(MAX_ORCHESTRATOR_RUNS))
        .unwrap_or(DEFAULT_ORCHESTRATOR_RUNS)
        .min(MAX_ORCHESTRATOR_RUNS)
}

/// `OrchestratorRuns` response ordered from newest to oldest, limited to `limit`.
pub fn orchestrator_runs_message(records: &[OrchestratorRunRecord], limit: usize) -> RemoteMessage {
    let mut sorted: Vec<&OrchestratorRunRecord> = records.iter().collect();
    sorted.sort_by(|a, b| {
        let parse = |s: &str| DateTime::parse_from_rfc3339(s).ok();
        parse(&b.started_at)
            .cmp(&parse(&a.started_at))
            .then_with(|| b.id.cmp(&a.id))
    });
    RemoteMessage::OrchestratorRuns {
        runs: sorted
            .into_iter()
            .take(limit)
            .map(RemoteOrchestratorRun::from)
            .collect(),
    }
}

/// Snapshot of the workspaces and sessions for `ListWorkspaces`.
pub fn workspace_summaries<S: Into<AgentReport>>(
    workspaces: &[Workspace],
    status_of: impl Fn(SessionId) -> Option<S>,
) -> Vec<RemoteWorkspaceSummary> {
    workspaces
        .iter()
        .map(|ws| RemoteWorkspaceSummary {
            id: ws.id.to_string(),
            name: ws.name.clone(),
            path: ws.cwd.display().to_string(),
            sessions: ws
                .sessions
                .iter()
                .map(|s| {
                    let report =
                        status_of(s.id).map_or_else(|| RemoteAgentStatus::Idle.into(), S::into);
                    RemoteSessionSummary {
                        id: s.id.to_string(),
                        title: report.title.unwrap_or_else(|| s.title.clone()),
                        kind: RemoteSessionKind::from(s.kind),
                        status: report.status,
                        finished: report.finished,
                    }
                })
                .collect(),
            hidden: ws.hidden,
        })
        .collect()
}

/// List a guest sees: only the shared tab, without the folder path.
pub fn guest_workspace_summaries<S: Into<AgentReport>>(
    workspaces: &[Workspace],
    session_id: &str,
    status_of: impl Fn(SessionId) -> Option<S>,
) -> Vec<RemoteWorkspaceSummary> {
    filter_guest_workspaces(workspace_summaries(workspaces, status_of), session_id)
}

/// Filters any list of `RemoteWorkspaceSummary` to expose only `session_id`, without paths.
pub fn filter_guest_workspaces(
    workspaces: Vec<RemoteWorkspaceSummary>,
    session_id: &str,
) -> Vec<RemoteWorkspaceSummary> {
    workspaces
        .into_iter()
        .filter_map(|mut ws| {
            ws.sessions.retain(|s| s.id == session_id);
            if ws.sessions.is_empty() {
                return None;
            }
            ws.path = String::new();
            ws.id = String::new();
            ws.hidden = false;
            Some(ws)
        })
        .collect()
}

/// Size notice in characters (`CSI 8 ; rows ; cols t`) read by the remote emulator.
pub fn size_report((cols, rows): (u16, u16)) -> String {
    format!("\x1b[8;{rows};{cols}t")
}

/// Splits `data` into base64 chunks within the credit window, returning those ready to send.
pub fn push_bytes(window: &mut CreditWindow, data: &[u8]) -> Vec<SequencedChunk> {
    data.chunks(MAX_TERMINAL_CHUNK)
        .filter_map(|bytes| {
            let part = base64::engine::general_purpose::STANDARD.encode(bytes);
            window.push_chunk_bounded(part, true, MAX_TERMINAL_QUEUE).0
        })
        .collect()
}

/// Builds a `TerminalOutput` message from the sequenced fields.
pub fn terminal_output(session_id: &str, seq: u64, data: String, is_base64: bool) -> RemoteMessage {
    RemoteMessage::TerminalOutput {
        session_id: session_id.to_string(),
        seq,
        data,
        is_base64,
    }
}

/// What a device that watches the flow has and what it still has to get.
#[derive(Debug, Default)]
struct FlowWatcher {
    sent: Option<Arc<FlowView>>,
    /// Latest view that differs from `sent`. A newer one takes its place, so a device that has
    /// to wait gets only the last.
    pending: Option<Arc<FlowView>>,
}

/// Pure state of the remote protocol: credit windows, reported sizes, connections and last agent
/// statuses sent. No dependency on UI or async runtime.
#[derive(Debug, Default)]
pub struct RemoteProtocolState {
    output_windows: HashMap<(String, String), CreditWindow>,
    output_sizes: HashMap<(String, String), (u16, u16)>,
    /// Devices that fitted a session to their screen. The host applies `take_changed`.
    pub sizes: SizeClaims,
    reported_agent_status: HashMap<String, AgentReport>,
    connected: BTreeSet<String>,
    /// Devices whose app shows the agent requests in full (`capabilities::APPROVALS`).
    shows_approvals: BTreeSet<String>,
    /// Files coming from the devices. `clear_all` does not touch this: the upload resumes on the
    /// new connection.
    uploads: Uploads,
    /// Devices watching the queue, with what each one already received.
    queue_seen: HashMap<String, Option<RemoteMessage>>,
    /// Requests already queued (device, `request_id`). Kept across connections: it is after a drop
    /// that the same request arrives again.
    queued: VecDeque<(String, String)>,
    /// Devices that watch the flow.
    flow_watchers: HashMap<String, FlowWatcher>,
    /// Last flow update of each device. It outlives [`FlowWatcher`]: watching again does not get
    /// around the limit.
    flow_pushed: HashMap<String, Instant>,
    /// Devices whose app follows [`RemoteMessage::SessionMetrics`].
    reads_metrics: BTreeSet<String>,
    /// Runs already started (device, `request_id`, run id), kept like `queued`.
    flow_started: VecDeque<(String, String, String)>,
}

impl RemoteProtocolState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn device_connected(&mut self, device_id: String) {
        self.connected.insert(device_id);
    }

    pub fn device_disconnected(&mut self, device_id: &str) {
        self.connected.remove(device_id);
        self.shows_approvals.remove(device_id);
        self.queue_seen.remove(device_id);
        self.flow_watchers.remove(device_id);
        self.flow_pushed.remove(device_id);
        self.reads_metrics.remove(device_id);
        self.sizes.release_device(device_id);
        self.output_windows
            .retain(|(subscribed_device, _), _| subscribed_device != device_id);
        self.output_sizes
            .retain(|(subscribed_device, _), _| subscribed_device != device_id);
    }

    pub fn clear_all(&mut self) {
        self.connected.clear();
        self.shows_approvals.clear();
        self.queue_seen.clear();
        self.flow_watchers.clear();
        self.flow_pushed.clear();
        self.reads_metrics.clear();
        self.sizes.release_all();
        self.output_windows.clear();
        self.output_sizes.clear();
    }

    pub fn is_connected(&self, device_id: &str) -> bool {
        self.connected.contains(device_id)
    }

    pub fn connected_devices(&self) -> &BTreeSet<String> {
        &self.connected
    }

    /// Connected devices that can receive agent requests.
    pub fn approval_devices(&self) -> impl Iterator<Item = &String> {
        self.connected.intersection(&self.shows_approvals)
    }

    /// Some device is watching the request queue.
    pub fn queue_is_watched(&self) -> bool {
        !self.queue_seen.is_empty()
    }

    /// The queue for whoever watches it and does not have this state yet.
    pub fn queue_notifications(&mut self, state: &RemoteMessage) -> Vec<(String, RemoteMessage)> {
        let mut out = Vec::new();
        for (device_id, seen) in &mut self.queue_seen {
            if seen.as_ref() != Some(state) {
                *seen = Some(state.clone());
                out.push((device_id.clone(), state.clone()));
            }
        }
        out
    }

    /// Some device watches the flow.
    pub fn flow_is_watched(&self) -> bool {
        !self.flow_watchers.is_empty()
    }

    /// The flow for whoever watches it and does not have this view yet, at most one update per
    /// device every [`FLOW_PUSH_MIN_INTERVAL`]. What has to wait goes out in the next call of
    /// this or of [`Self::flush_flow`] after that. Devices for which `is_guest` is true stop
    /// watching.
    pub fn flow_notifications(
        &mut self,
        view: FlowView,
        now: Instant,
        is_guest: impl Fn(&str) -> bool,
    ) -> Vec<(String, RemoteMessage)> {
        self.flow_watchers.retain(|device, _| !is_guest(device));
        let view = Arc::new(view);
        for watcher in self.flow_watchers.values_mut() {
            let changed = watcher.sent.as_ref() != Some(&view);
            watcher.pending = changed.then(|| view.clone());
        }
        self.flush_flow(now)
    }

    /// Sends the views that were waiting for [`FLOW_PUSH_MIN_INTERVAL`] to pass.
    pub fn flush_flow(&mut self, now: Instant) -> Vec<(String, RemoteMessage)> {
        self.flush_flow_to(now, |_| true)
    }

    fn flush_flow_to(
        &mut self,
        now: Instant,
        wanted: impl Fn(&str) -> bool,
    ) -> Vec<(String, RemoteMessage)> {
        let mut out = Vec::new();
        for (device_id, watcher) in &mut self.flow_watchers {
            if !wanted(device_id) {
                continue;
            }
            let early = self
                .flow_pushed
                .get(device_id)
                .is_some_and(|at| now.saturating_duration_since(*at) < FLOW_PUSH_MIN_INTERVAL);
            if early {
                continue;
            }
            let Some(view) = watcher.pending.take() else {
                continue;
            };
            let only_metrics = self.reads_metrics.contains(device_id)
                && watcher
                    .sent
                    .as_ref()
                    .is_some_and(|sent| sent.differs_only_in_metrics(&view));
            let message = if only_metrics {
                session_metrics(view.session_metrics())
            } else {
                // The transport cuts what does not fit (`fit_remote_message`).
                RemoteMessage::FlowState {
                    view: (*view).clone(),
                    truncated: false,
                }
            };
            watcher.sent = Some(view);
            self.flow_pushed.insert(device_id.clone(), now);
            out.push((device_id.clone(), message));
        }
        out.sort_by(|(a, _), (b, _)| a.cmp(b));
        out
    }

    /// Run a repeated `FlowStart` of the device already started.
    fn started_run(&self, device_id: &str, request_id: &str) -> Option<String> {
        self.flow_started
            .iter()
            .find(|(device, request, _)| device == device_id && request == request_id)
            .map(|(_, _, run)| run.clone())
    }

    fn remember_started(&mut self, device_id: &str, request_id: &str, run_id: &str) {
        if request_id.is_empty() {
            return;
        }
        if self.flow_started.len() >= MAX_REMEMBERED_REQUESTS {
            self.flow_started.pop_front();
        }
        self.flow_started.push_back((
            device_id.to_string(),
            request_id.to_string(),
            run_id.to_string(),
        ));
    }

    /// `true` if this request from the device was already queued before.
    fn already_queued(&self, device_id: &str, request_id: &str) -> bool {
        self.queued
            .iter()
            .any(|(device, request)| device == device_id && request == request_id)
    }

    fn remember_queued(&mut self, device_id: &str, request_id: String) {
        self.queued.push_back((device_id.to_string(), request_id));
        while self.queued.len() > MAX_REMEMBERED_REQUESTS {
            self.queued.pop_front();
        }
    }

    /// Requests already queued, for a host that needs to remember them after restarting.
    pub fn received(&self) -> impl Iterator<Item = &(String, String)> {
        self.queued.iter()
    }

    pub fn restore_received(&mut self, received: Vec<(String, String)>) {
        self.queued = received.into();
    }

    pub fn connected_count(&self) -> usize {
        self.connected.len()
    }

    /// Starts streaming a session to `device_id`, sending the `snapshot` first.
    pub fn subscribe_terminal(
        &mut self,
        device_id: &str,
        session_id: &str,
        window: u32,
        snapshot: &[u8],
        size: (u16, u16),
    ) -> Vec<RemoteMessage> {
        let window = window.clamp(1, 128);
        let key = (device_id.to_string(), session_id.to_string());
        let mut credit = CreditWindow::new(window);
        let ready = push_bytes(&mut credit, snapshot)
            .into_iter()
            .map(|chunk| terminal_output(session_id, chunk.seq, chunk.data, chunk.is_base64))
            .collect();
        self.output_windows.insert(key.clone(), credit);
        self.output_sizes.insert(key, size);
        ready
    }

    /// Releases credits after an `Ack` and returns the queued chunks ready to send.
    pub fn acknowledge_terminal(
        &mut self,
        device_id: &str,
        session_id: &str,
        seq: u64,
    ) -> Vec<RemoteMessage> {
        let key = (device_id.to_string(), session_id.to_string());
        self.output_windows
            .get_mut(&key)
            .map(|window| {
                window
                    .on_ack(seq)
                    .into_iter()
                    .map(|chunk| {
                        terminal_output(session_id, chunk.seq, chunk.data, chunk.is_base64)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Queues PTY output for every device subscribed to `session_id`, preceded by the size notice
    /// (`CSI 8 ; rows ; cols t`) when the grid changed.
    pub fn publish_terminal_output(
        &mut self,
        session_id: &str,
        data: &[u8],
        size: (u16, u16),
    ) -> Vec<(String, RemoteMessage)> {
        let mut ready = Vec::new();
        for (key, window) in &mut self.output_windows {
            if key.1 != session_id {
                continue;
            }
            let mut bytes = Vec::new();
            if self.output_sizes.insert(key.clone(), size) != Some(size) {
                bytes.extend_from_slice(size_report(size).as_bytes());
            }
            bytes.extend_from_slice(data);
            for chunk in push_bytes(window, &bytes) {
                ready.push((
                    key.0.clone(),
                    terminal_output(session_id, chunk.seq, chunk.data, chunk.is_base64),
                ));
            }
        }
        ready
    }

    /// Notifies the other subscribers of `session_id` about a size change (CSI 8 ; rows ; cols t).
    /// `origin_device` already knows, because it asked for it; empty notifies all.
    pub fn notify_resize(
        &mut self,
        origin_device: &str,
        session_id: &str,
        size: (u16, u16),
    ) -> Vec<(String, RemoteMessage)> {
        let report = size_report(size);
        let mut ready = Vec::new();
        for (key, window) in &mut self.output_windows {
            if key.1 != session_id {
                continue;
            }
            let changed = self.output_sizes.insert(key.clone(), size) != Some(size);
            if key.0 == origin_device || !changed {
                continue;
            }
            for chunk in push_bytes(window, report.as_bytes()) {
                ready.push((
                    key.0.clone(),
                    terminal_output(session_id, chunk.seq, chunk.data, chunk.is_base64),
                ));
            }
        }
        ready
    }

    /// Removes the subscriptions of a closed session.
    pub fn remove_session(&mut self, session_id: &str) {
        self.output_windows.retain(|(_, sid), _| sid != session_id);
        self.output_sizes.retain(|(_, sid), _| sid != session_id);
        self.reported_agent_status.remove(session_id);
        self.sizes.forget(session_id);
    }

    /// Produces `AgentStatus` messages only when the status or the name changes, filtering devices
    /// by `may_see`.
    pub fn status_notifications(
        &mut self,
        session_id: &str,
        report: impl Into<AgentReport>,
        may_see: impl Fn(&str, &str) -> bool,
    ) -> Vec<(String, RemoteMessage)> {
        let report = report.into();
        if self.reported_agent_status.get(session_id) == Some(&report) {
            return Vec::new();
        }
        self.reported_agent_status
            .insert(session_id.to_string(), report.clone());
        self.connected
            .iter()
            .filter(|device_id| may_see(device_id, session_id))
            .map(|device_id| {
                (
                    device_id.clone(),
                    RemoteMessage::AgentStatus {
                        session_id: session_id.to_string(),
                        status: report.status,
                        detail: None,
                        title: report.title.clone(),
                        finished: report.finished,
                    },
                )
            })
            .collect()
    }
}

/// What the devices know about an agent; when it changes, they receive an `AgentStatus`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentReport {
    pub status: RemoteAgentStatus,
    /// Tab name, when it follows the conversation.
    pub title: Option<String>,
    /// It finished the request, instead of stopping to wait for an answer.
    pub finished: bool,
}

impl From<&orbit_core::AgentStateMachine> for AgentReport {
    fn from(agent: &orbit_core::AgentStateMachine) -> Self {
        Self {
            status: agent.into(),
            title: None,
            finished: agent.is_finished(),
        }
    }
}

impl From<orbit_core::AgentStatus> for AgentReport {
    fn from(status: orbit_core::AgentStatus) -> Self {
        RemoteAgentStatus::from(status).into()
    }
}

impl From<RemoteAgentStatus> for AgentReport {
    fn from(status: RemoteAgentStatus) -> Self {
        Self {
            status,
            title: None,
            finished: false,
        }
    }
}

/// What the device chose when opening an agent, already checked by the dispatcher.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartOptions {
    pub skip_permissions: bool,
    /// One of [`HostBackend::agent_models`]; `None` keeps the default.
    pub model: Option<String>,
}

fn session_metrics(sessions: Vec<SessionMetrics>) -> RemoteMessage {
    RemoteMessage::SessionMetrics {
        sessions,
        truncated: false,
    }
}

/// Contract the desktop app and `orbit-server` implement for the remote dispatcher.
pub trait HostBackend {
    /// `host_kind` of the `Hello`: `"server"` or `"desktop"`.
    fn host_kind(&self) -> &'static str {
        "server"
    }

    /// `app_version` of the `Hello`. Defaults to the compiled workspace version.
    fn app_version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    /// A paired device (never a guest) asked about updating this host. `None` when the owner
    /// turned that off or the host does not support it: the device gets an error.
    fn self_update(
        &mut self,
        _device_id: &str,
        _request: SelfUpdateRequest,
    ) -> Option<Vec<(String, RemoteMessage)>> {
        None
    }

    /// Name announced in the reply `Hello` (e.g. `"Orbit Desktop"` or `server_name`).
    fn device_name(&self) -> String;
    /// Optional capabilities announced in `Hello` (v2). Desktop leaves it empty; `orbit-server`
    /// announces `server`, `resize`, `open_shell`, `close_session`, `create_workspace`, etc.
    fn capabilities(&self) -> Vec<String> {
        Vec::new()
    }
    /// Current list of workspaces and sessions.
    fn workspaces(&self) -> Vec<RemoteWorkspaceSummary>;
    /// `true` if the session exists and has a live PTY.
    fn session_running(&self, id: SessionId) -> bool;
    /// Current screen snapshot (`screen_snapshot`) and size `(cols, rows)`.
    fn snapshot(&self, id: SessionId) -> (String, (u16, u16));
    /// Writes keyboard input coming from the remote client to the session PTY.
    fn write(&mut self, id: SessionId, bytes: &[u8]);
    /// Stores (or forgets, with `None`) where to send the notices of a device. `false` when the
    /// host sends no notices or the subscription is unusable.
    fn set_push(&mut self, _device_id: &str, _target: Option<RemotePushTarget>) -> bool {
        false
    }
    /// Folder where the files sent by the devices land (`uploads`). `None` refuses.
    fn uploads_dir(&self) -> Option<PathBuf> {
        None
    }
    /// Pastes into the session the text and the paths of the received files, without Enter.
    fn paste_files(&mut self, _id: SessionId, _text: &str, _files: &[PathBuf]) {}
    /// Starts an agent in the workspace with the initial prompt (may be empty).
    fn start_agent(
        &mut self,
        workspace: WorkspaceId,
        kind: AgentKind,
        prompt: &str,
    ) -> Result<SessionId, String>;
    /// Starts an agent with what the device chose (when the host supports it).
    fn start_agent_with_options(
        &mut self,
        workspace: WorkspaceId,
        kind: AgentKind,
        prompt: &str,
        _options: &StartOptions,
    ) -> Result<SessionId, String> {
        self.start_agent(workspace, kind, prompt)
    }
    /// Creates a worktree and starts the agent in it. Git takes a while, so the host replies to the
    /// device later, with [`agent_started`] or an error. `false` on a host without worktrees.
    fn start_isolated_agent(
        &mut self,
        _device_id: &str,
        _workspace: WorkspaceId,
        _kind: AgentKind,
        _prompt: &str,
        _options: &StartOptions,
    ) -> bool {
        false
    }
    /// Models a device may choose for `kind`. Outside them the request is refused.
    fn agent_models(&self, _kind: AgentKind) -> Vec<String> {
        Vec::new()
    }
    /// The project is in Git, so an agent can have a worktree. `None` on a host without them.
    fn can_isolate(&self, _workspace: WorkspaceId) -> Option<bool> {
        None
    }
    /// Model `kind` uses when nobody chooses, if the host knows it.
    fn default_model(&self, _kind: AgentKind) -> Option<String> {
        None
    }
    /// Starts a new shell in the workspace.
    fn start_terminal(&mut self, workspace: WorkspaceId) -> Result<SessionId, String>;
    /// Opens a shell with optional initial dimensions (`OpenShell`, v2).
    fn open_shell(
        &mut self,
        workspace: WorkspaceId,
        _cols: Option<u16>,
        _rows: Option<u16>,
    ) -> Result<SessionId, String> {
        self.start_terminal(workspace)
    }
    /// Resizes the PTY and emulator of the session (`Resize`, v2).
    fn resize(&mut self, _id: SessionId, _cols: u16, _rows: u16) -> Result<(), String> {
        Err("Resize is not supported by this host.".to_string())
    }
    /// Closes a session on the server (`CloseSession`, v2).
    fn close_session(&mut self, _id: SessionId) -> Result<(), String> {
        Err("Closing sessions is not supported by this host.".to_string())
    }
    /// Registers a new workspace under `allowed_roots` (`CreateWorkspace`, v2).
    fn create_workspace(&mut self, _name: &str, _path: &str) -> Result<(), String> {
        Err("Creating workspaces is not supported by this host.".to_string())
    }
    /// Agents installed and available on this host (in order of preference).
    fn available_agents(&self) -> Vec<AgentKind>;
    /// Recent Orchestrator runs, already ordered and limited to `limit`.
    fn orchestrator_runs(&self, _limit: usize) -> RemoteMessage {
        RemoteMessage::OrchestratorRuns { runs: Vec::new() }
    }
    /// Agent requests awaiting an answer, ready to send to a device.
    fn pending_approvals(&self) -> Vec<RemoteMessage> {
        Vec::new()
    }
    /// Delivers a device's decision to the agent. `false` when the request no longer exists or the
    /// answer does not fit it.
    fn decide_approval(&mut self, _id: &str, _decision: &Decision) -> bool {
        false
    }
    /// The request queue (`QueueState`). `None` on a host without a queue.
    fn queue_state(&self) -> Option<RemoteMessage> {
        None
    }
    /// Puts a request at the end of the queue. The error is one of `queue_errors`.
    fn queue_add(
        &mut self,
        _workspace: WorkspaceId,
        _text: &str,
        _target: Option<SessionId>,
    ) -> Result<(), &'static str> {
        Err(queue_errors::UNSUPPORTED)
    }
    /// Removes from the queue a request that is still waiting.
    fn queue_remove(&mut self, _id: u64) {}
    fn queue_pause(&mut self, _paused: bool) {}
    /// Everything that is going on ([`capabilities::FLOW`]). `None` on a host without it.
    fn flow_view(&self) -> Option<FlowView> {
        None
    }
    /// Starts a Flow run ([`capabilities::FLOW_CONTROL`]) and returns its id. The plan must wait
    /// for approval and no agent may skip permissions. The error is one of [`flow_errors`].
    fn flow_start(&mut self, _request: &FlowStartRequest) -> Result<String, &'static str> {
        Err(flow_errors::UNSUPPORTED)
    }
    /// Approves, stops or reruns the run `run_id`.
    fn flow_control(
        &mut self,
        _run_id: &str,
        _action: FlowControlAction,
        _node_id: Option<&str>,
    ) -> Result<(), &'static str> {
        Err(flow_errors::UNSUPPORTED)
    }
    /// The `FlowNodeDetails` of a step, found by the two ids alone.
    fn read_flow_node(
        &self,
        _request_id: &str,
        _run_id: &str,
        _node_id: &str,
    ) -> Result<RemoteMessage, &'static str> {
        Err(flow_errors::UNSUPPORTED)
    }
    /// Reads the patch of a step. Git takes a while, so on `Ok` the host sends the `FlowDiff`
    /// to the device later.
    fn read_flow_diff(
        &mut self,
        _device_id: &str,
        _request_id: &str,
        _run_id: &str,
        _node_id: &str,
    ) -> Result<(), &'static str> {
        Err(flow_errors::UNSUPPORTED)
    }
    /// Metrics of the open agents ([`capabilities::SESSION_METRICS`]).
    fn session_metrics(&self) -> Vec<SessionMetrics> {
        Vec::new()
    }
    /// Recent access records (`AccessLog`, v2).
    fn access_log(&self, _limit: usize) -> Vec<String> {
        Vec::new()
    }
}

/// Result of [`dispatch_or_passthrough`]: messages ready to send, or the original message for
/// host-specific extensions (files, Git, notes, usage, etc.).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchOutcome {
    /// Message handled by the protocol core; send each `(device_id, msg)`.
    Handled(Vec<(String, RemoteMessage)>),
    /// Extension message not handled by the core (owners only; guests are already blocked before
    /// with `READ_ONLY`).
    Unhandled(RemoteMessage),
}

/// The replies to a `ResumeConversation` that opened the `session` tab (or found the one already
/// open): the current list and where the conversation is.
pub fn resumed(workspaces: Vec<RemoteWorkspaceSummary>, session: SessionId) -> Vec<RemoteMessage> {
    vec![
        RemoteMessage::Workspaces { workspaces },
        RemoteMessage::SessionStarted {
            session_id: session.to_string(),
        },
    ]
}

/// The replies to a `StartAgent` that opened the `session` tab.
pub fn agent_started(
    workspaces: Vec<RemoteWorkspaceSummary>,
    session: SessionId,
) -> Vec<RemoteMessage> {
    let status = RemoteMessage::AgentStatus {
        session_id: session.to_string(),
        status: RemoteAgentStatus::Running,
        detail: Some(orbit_core::i18n::tr("Sessão do agente iniciada").to_string()),
        title: None,
        finished: false,
    };
    std::iter::once(status)
        .chain(resumed(workspaces, session))
        .collect()
}

/// The reply to `ListAgentOptions`: the installed agents and what each one accepts.
fn agent_options<B: HostBackend>(backend: &B, workspace_id: String) -> RemoteMessage {
    let agents = backend.available_agents().into_iter();
    RemoteMessage::AgentOptions {
        agents: agents
            .map(|kind| RemoteAgentChoice {
                agent: kind.id().to_string(),
                models: backend.agent_models(kind),
                default_model: backend.default_model(kind),
            })
            .collect(),
        worktree: workspace_id
            .parse()
            .ok()
            .and_then(|workspace| backend.can_isolate(workspace)),
        workspace_id,
    }
}

/// Resolves the `AgentKind` requested by the client (`provider`) against the available agents.
pub fn resolve_agent_kind(
    available: &[AgentKind],
    provider: Option<&str>,
) -> Result<AgentKind, (&'static str, &'static str)> {
    let provider = provider.map(str::trim).filter(|s| !s.is_empty());
    match provider {
        Some(wanted) => available
            .iter()
            .copied()
            .find(|kind| {
                kind.binary().eq_ignore_ascii_case(wanted)
                    || kind.tab_title().eq_ignore_ascii_case(wanted)
                    || kind.display_name().eq_ignore_ascii_case(wanted)
            })
            .ok_or((
                error_codes::INVALID_PAYLOAD,
                "The requested agent provider is unavailable.",
            )),
        None => available.first().copied().ok_or((
            error_codes::INTERNAL_ERROR,
            "No agent provider is available.",
        )),
    }
}

/// Dispatches a [`RemoteMessage`], applying guest isolation (`guest_session`), payload validation
/// and credit window control.
///
/// Returns [`DispatchOutcome::Handled`] for base protocol messages (and for any message blocked for
/// guests) or [`DispatchOutcome::Unhandled`] for extensions.
pub fn dispatch_or_passthrough<B: HostBackend>(
    backend: &mut B,
    proto: &mut RemoteProtocolState,
    device_id: &str,
    guest_session: Option<&str>,
    message: RemoteMessage,
) -> DispatchOutcome {
    if let Some(shared_session) = guest_session {
        match guest_decision(&message, shared_session) {
            GuestDecision::Allow => {}
            GuestDecision::FilteredWorkspaces => {
                let workspaces = filter_guest_workspaces(backend.workspaces(), shared_session);
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Workspaces { workspaces },
                )]);
            }
            GuestDecision::Deny => {
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::READ_ONLY.to_string(),
                        message: "This link only shows one tab, read-only.".to_string(),
                    },
                )]);
            }
        }
    }

    match message {
        RemoteMessage::Hello { capabilities, .. } => {
            if capabilities.iter().any(|c| c == capabilities::APPROVALS) {
                proto.shows_approvals.insert(device_id.to_string());
            } else {
                proto.shows_approvals.remove(device_id);
            }
            if capabilities
                .iter()
                .any(|c| c == capabilities::SESSION_METRICS)
            {
                proto.reads_metrics.insert(device_id.to_string());
            } else {
                proto.reads_metrics.remove(device_id);
            }
            DispatchOutcome::Handled(vec![(
                device_id.to_string(),
                RemoteMessage::Hello {
                    version: PROTOCOL_VERSION,
                    device_name: backend.device_name(),
                    capabilities: backend.capabilities(),
                    app_version: Some(backend.app_version()),
                    host_kind: Some(backend.host_kind().to_string()),
                },
            )])
        }
        RemoteMessage::Ping { nonce } => {
            DispatchOutcome::Handled(vec![(device_id.to_string(), RemoteMessage::Pong { nonce })])
        }
        RemoteMessage::ListWorkspaces => {
            // A device that just connected also sees the requests that were already waiting.
            let list = RemoteMessage::Workspaces {
                workspaces: backend.workspaces(),
            };
            let asks = if proto.shows_approvals.contains(device_id) {
                backend.pending_approvals()
            } else {
                Vec::new()
            };
            DispatchOutcome::Handled(
                std::iter::once(list)
                    .chain(asks)
                    .map(|message| (device_id.to_string(), message))
                    .collect(),
            )
        }
        RemoteMessage::ListOrchestratorRuns { limit } => {
            let reply = backend.orchestrator_runs(orchestrator_runs_limit(limit));
            DispatchOutcome::Handled(vec![(device_id.to_string(), reply)])
        }
        RemoteMessage::Subscribe { session_id, window } => {
            let parsed = session_id.parse::<SessionId>().ok();
            if let Some(id) = parsed.filter(|id| backend.session_running(*id)) {
                let (snapshot, size) = backend.snapshot(id);
                let out = proto
                    .subscribe_terminal(device_id, &session_id, window, snapshot.as_bytes(), size)
                    .into_iter()
                    .map(|m| (device_id.to_string(), m))
                    .collect();
                DispatchOutcome::Handled(out)
            } else {
                DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::SESSION_NOT_FOUND.to_string(),
                        message: "The requested session is not running.".to_string(),
                    },
                )])
            }
        }
        RemoteMessage::Ack { session_id, seq } => {
            let out = proto
                .acknowledge_terminal(device_id, &session_id, seq)
                .into_iter()
                .map(|m| (device_id.to_string(), m))
                .collect();
            DispatchOutcome::Handled(out)
        }
        RemoteMessage::Input { session_id, data } => {
            if data.len() > MAX_REMOTE_INPUT_BYTES {
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::INVALID_PAYLOAD.to_string(),
                        message: "Terminal input exceeds 64 KiB.".to_string(),
                    },
                )]);
            }
            let parsed = session_id.parse::<SessionId>().ok();
            if let Some(id) = parsed.filter(|id| backend.session_running(*id)) {
                backend.write(id, data.as_bytes());
                DispatchOutcome::Handled(Vec::new())
            } else {
                DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::SESSION_NOT_FOUND.to_string(),
                        message: "The requested session is not running.".to_string(),
                    },
                )])
            }
        }
        RemoteMessage::StartAgent {
            workspace_id,
            prompt,
            provider,
            skip_permissions,
            model,
            isolate,
        } => {
            if prompt.len() > MAX_REMOTE_PROMPT_BYTES {
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::INVALID_PAYLOAD.to_string(),
                        message: "Agent prompt must be at most 8192 bytes.".to_string(),
                    },
                )]);
            }
            let Some(workspace_id) = workspace_id.parse::<WorkspaceId>().ok() else {
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::WORKSPACE_NOT_FOUND.to_string(),
                        message: "The requested workspace does not exist.".to_string(),
                    },
                )]);
            };
            let available = backend.available_agents();
            let kind = match resolve_agent_kind(&available, provider.as_deref()) {
                Ok(kind) => kind,
                Err((code, message)) => {
                    return DispatchOutcome::Handled(vec![(
                        device_id.to_string(),
                        RemoteMessage::Error {
                            code: code.to_string(),
                            message: message.to_string(),
                        },
                    )]);
                }
            };
            // The name goes into the agent command line: only what the host offers gets through.
            if model
                .as_ref()
                .is_some_and(|m| !backend.agent_models(kind).contains(m))
            {
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::MODEL_UNAVAILABLE.to_string(),
                        message: "The requested model is not offered for this agent.".to_string(),
                    },
                )]);
            }
            let options = StartOptions {
                skip_permissions,
                model,
            };
            if isolate {
                if backend.start_isolated_agent(device_id, workspace_id, kind, &prompt, &options) {
                    return DispatchOutcome::Handled(Vec::new());
                }
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::INVALID_PAYLOAD.to_string(),
                        message: "This host does not open agents in a worktree.".to_string(),
                    },
                )]);
            }
            match backend.start_agent_with_options(workspace_id, kind, &prompt, &options) {
                Ok(session_id) => DispatchOutcome::Handled(
                    agent_started(backend.workspaces(), session_id)
                        .into_iter()
                        .map(|message| (device_id.to_string(), message))
                        .collect(),
                ),
                Err(message) => DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::INTERNAL_ERROR.to_string(),
                        message,
                    },
                )]),
            }
        }
        RemoteMessage::ListAgentOptions { workspace_id } => {
            let reply = agent_options(backend, workspace_id);
            DispatchOutcome::Handled(vec![(device_id.to_string(), reply)])
        }
        RemoteMessage::SetPush { target } => {
            let wanted = target.is_some();
            let active = backend.set_push(device_id, target) && wanted;
            DispatchOutcome::Handled(vec![(
                device_id.to_string(),
                RemoteMessage::PushSet { active },
            )])
        }
        RemoteMessage::UploadChunk {
            upload_id,
            name,
            size,
            offset,
            data,
        } => {
            let chunk = Chunk {
                upload_id: &upload_id,
                name: &name,
                size,
                offset,
                data: &data,
            };
            let reply = proto
                .uploads
                .receive(backend.uploads_dir().as_deref(), device_id, chunk);
            DispatchOutcome::Handled(vec![(device_id.to_string(), reply)])
        }
        RemoteMessage::UploadCancel { upload_id } => {
            proto.uploads.cancel(device_id, &upload_id);
            DispatchOutcome::Handled(Vec::new())
        }
        RemoteMessage::InputWithFiles {
            session_id,
            text,
            uploads,
        } => {
            let id = session_id
                .parse::<SessionId>()
                .ok()
                .filter(|id| backend.session_running(*id));
            let error = match (id, text.len() > MAX_REMOTE_INPUT_BYTES) {
                (None, _) => (
                    error_codes::SESSION_NOT_FOUND,
                    "The requested session is not running.",
                ),
                (_, true) => (
                    error_codes::INVALID_PAYLOAD,
                    "Terminal input exceeds 64 KiB.",
                ),
                (Some(id), false) => match proto.uploads.take(device_id, &uploads) {
                    Some(files) => {
                        backend.paste_files(id, &text, &files);
                        return DispatchOutcome::Handled(Vec::new());
                    }
                    None => (
                        error_codes::UPLOAD_NOT_FOUND,
                        orbit_core::i18n::tr(
                            "O arquivo não está mais no computador. Envie de novo.",
                        ),
                    ),
                },
            };
            DispatchOutcome::Handled(vec![(
                device_id.to_string(),
                RemoteMessage::Error {
                    code: error.0.to_string(),
                    message: error.1.to_string(),
                },
            )])
        }
        RemoteMessage::StartTerminal { workspace_id } => {
            let Some(workspace_id) = workspace_id.parse::<WorkspaceId>().ok() else {
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::WORKSPACE_NOT_FOUND.to_string(),
                        message: "The requested workspace does not exist.".to_string(),
                    },
                )]);
            };
            match backend.start_terminal(workspace_id) {
                Ok(session_id) => {
                    let workspaces = backend.workspaces();
                    DispatchOutcome::Handled(vec![
                        (
                            device_id.to_string(),
                            RemoteMessage::Workspaces { workspaces },
                        ),
                        (
                            device_id.to_string(),
                            RemoteMessage::SessionStarted {
                                session_id: session_id.to_string(),
                            },
                        ),
                    ])
                }
                Err(message) => DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::INTERNAL_ERROR.to_string(),
                        message,
                    },
                )]),
            }
        }
        RemoteMessage::Resize {
            session_id,
            cols,
            rows,
        } => {
            if !backend
                .capabilities()
                .iter()
                .any(|c| c == capabilities::RESIZE)
            {
                return DispatchOutcome::Handled(Vec::new());
            }
            if let Err(message) = validate_remote_size(cols, rows) {
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::INVALID_PAYLOAD.to_string(),
                        message,
                    },
                )]);
            }
            let parsed = session_id.parse::<SessionId>().ok();
            let Some(id) = parsed.filter(|id| backend.session_running(*id)) else {
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::SESSION_NOT_FOUND.to_string(),
                        message: "The requested session is not running.".to_string(),
                    },
                )]);
            };
            match backend.resize(id, cols, rows) {
                Ok(()) => {
                    proto.sizes.claim(&session_id, device_id, (cols, rows));
                    DispatchOutcome::Handled(proto.notify_resize(
                        device_id,
                        &session_id,
                        (cols, rows),
                    ))
                }
                Err(message) => DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::INTERNAL_ERROR.to_string(),
                        message,
                    },
                )]),
            }
        }
        RemoteMessage::ReleaseSize { session_id } => {
            proto.sizes.release(&session_id, device_id);
            DispatchOutcome::Handled(Vec::new())
        }
        RemoteMessage::OpenShell {
            workspace_id,
            cols,
            rows,
        } => {
            if !backend
                .capabilities()
                .iter()
                .any(|c| c == capabilities::OPEN_SHELL)
            {
                return DispatchOutcome::Handled(Vec::new());
            }
            if let (Some(c), Some(r)) = (cols, rows) {
                if let Err(message) = validate_remote_size(c, r) {
                    return DispatchOutcome::Handled(vec![(
                        device_id.to_string(),
                        RemoteMessage::Error {
                            code: error_codes::INVALID_PAYLOAD.to_string(),
                            message,
                        },
                    )]);
                }
            }
            let Some(workspace_id) = workspace_id.parse::<WorkspaceId>().ok() else {
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::WORKSPACE_NOT_FOUND.to_string(),
                        message: "The requested workspace does not exist.".to_string(),
                    },
                )]);
            };
            match backend.open_shell(workspace_id, cols, rows) {
                Ok(session_id) => {
                    let workspaces = backend.workspaces();
                    DispatchOutcome::Handled(vec![
                        (
                            device_id.to_string(),
                            RemoteMessage::Workspaces { workspaces },
                        ),
                        (
                            device_id.to_string(),
                            RemoteMessage::SessionOpened {
                                session_id: session_id.to_string(),
                            },
                        ),
                    ])
                }
                Err(message) => DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::INTERNAL_ERROR.to_string(),
                        message,
                    },
                )]),
            }
        }
        RemoteMessage::CloseSession { session_id } => {
            if !backend
                .capabilities()
                .iter()
                .any(|c| c == capabilities::CLOSE_SESSION)
            {
                return DispatchOutcome::Handled(Vec::new());
            }
            let Some(id) = session_id
                .parse::<SessionId>()
                .ok()
                .filter(|id| backend.session_running(*id))
            else {
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::SESSION_NOT_FOUND.to_string(),
                        message: "The requested session is not running.".to_string(),
                    },
                )]);
            };
            match backend.close_session(id) {
                Ok(()) => {
                    proto.remove_session(&session_id);
                    let workspaces = backend.workspaces();
                    let out = proto
                        .connected_devices()
                        .iter()
                        .map(|dev| {
                            (
                                dev.clone(),
                                RemoteMessage::Workspaces {
                                    workspaces: workspaces.clone(),
                                },
                            )
                        })
                        .collect();
                    DispatchOutcome::Handled(out)
                }
                Err(message) => DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::INTERNAL_ERROR.to_string(),
                        message,
                    },
                )]),
            }
        }
        RemoteMessage::CreateWorkspace { name, path } => {
            if !backend
                .capabilities()
                .iter()
                .any(|c| c == capabilities::CREATE_WORKSPACE)
            {
                return DispatchOutcome::Handled(Vec::new());
            }
            match backend.create_workspace(&name, &path) {
                Ok(()) => {
                    let workspaces = backend.workspaces();
                    DispatchOutcome::Handled(vec![(
                        device_id.to_string(),
                        RemoteMessage::Workspaces { workspaces },
                    )])
                }
                Err(message) => DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::INVALID_PAYLOAD.to_string(),
                        message,
                    },
                )]),
            }
        }
        RemoteMessage::AccessLog { limit } => {
            if !backend
                .capabilities()
                .iter()
                .any(|c| c == capabilities::ACCESS_LOG)
            {
                return DispatchOutcome::Handled(Vec::new());
            }
            let cap = limit.unwrap_or(50).clamp(1, 500) as usize;
            let entries = backend.access_log(cap);
            DispatchOutcome::Handled(vec![(
                device_id.to_string(),
                RemoteMessage::AccessLogResult { entries },
            )])
        }
        RemoteMessage::ApprovalDecision {
            id,
            approve,
            reason,
            answers,
        } => {
            let decision = approvals::decision(approve, reason, answers);
            if backend.decide_approval(&id, &decision) {
                // `ApprovalResolved` goes to everyone when the agent receives the answer.
                return DispatchOutcome::Handled(Vec::new());
            }
            DispatchOutcome::Handled(vec![(
                device_id.to_string(),
                RemoteMessage::Error {
                    code: error_codes::APPROVAL_NOT_FOUND.to_string(),
                    message: format!("No pending approval exists for {id}."),
                },
            )])
        }
        RemoteMessage::WatchQueue => {
            let Some(state) = backend.queue_state() else {
                return DispatchOutcome::Handled(Vec::new());
            };
            proto.queue_seen.insert(device_id.to_string(), None);
            DispatchOutcome::Handled(proto.queue_notifications(&state))
        }
        RemoteMessage::QueueAdd {
            request_id,
            workspace_id,
            text,
            target,
        } => {
            let result = if proto.already_queued(device_id, &request_id) {
                Ok(())
            } else {
                queue_add(backend, &workspace_id, &text, target.as_deref())
                    .inspect(|()| proto.remember_queued(device_id, request_id.clone()))
            };
            let added = RemoteMessage::QueueAdded {
                request_id,
                error: result.err().map(str::to_string),
            };
            let state = backend.queue_state();
            DispatchOutcome::Handled(
                std::iter::once((device_id.to_string(), added))
                    .chain(
                        state
                            .iter()
                            .flat_map(|state| proto.queue_notifications(state)),
                    )
                    .collect(),
            )
        }
        RemoteMessage::QueueRemove { id } => {
            backend.queue_remove(id);
            queue_changed(backend, proto)
        }
        RemoteMessage::QueuePause { paused } => {
            backend.queue_pause(paused);
            queue_changed(backend, proto)
        }
        RemoteMessage::WatchFlow => {
            if !advertises(backend, capabilities::FLOW) {
                return DispatchOutcome::Handled(Vec::new());
            }
            let Some(view) = backend.flow_view() else {
                return DispatchOutcome::Handled(Vec::new());
            };
            // Asking again brings the whole view again. The other devices get theirs when the
            // host publishes.
            let watcher = FlowWatcher {
                sent: None,
                pending: Some(Arc::new(view)),
            };
            proto.flow_watchers.insert(device_id.to_string(), watcher);
            DispatchOutcome::Handled(
                proto.flush_flow_to(Instant::now(), |device| device == device_id),
            )
        }
        RemoteMessage::UnwatchFlow => {
            proto.flow_watchers.remove(device_id);
            DispatchOutcome::Handled(Vec::new())
        }
        RemoteMessage::FlowStart {
            request_id,
            workspace_id,
            task,
            mode,
            agent,
            max_cost_micros,
            max_tokens,
            max_nodes,
        } => {
            let request = FlowStartRequest {
                workspace_id,
                task,
                mode,
                agent,
                max_cost_micros,
                max_tokens,
                max_nodes,
            };
            let result = if !advertises(backend, capabilities::FLOW_CONTROL) {
                Err(flow_errors::UNSUPPORTED)
            } else if let Some(run) = proto.started_run(device_id, &request_id) {
                Ok(run)
            } else {
                backend
                    .flow_start(&request)
                    .inspect(|run| proto.remember_started(device_id, &request_id, run))
            };
            let reply = RemoteMessage::FlowStarted {
                request_id,
                ok: result.is_ok(),
                error: result.as_ref().err().map(|e| e.to_string()),
                run_id: result.ok(),
            };
            DispatchOutcome::Handled(vec![(device_id.to_string(), reply)])
        }
        RemoteMessage::FlowControl {
            request_id,
            run_id,
            action,
            node_id,
        } => {
            let result = if !advertises(backend, capabilities::FLOW_CONTROL) {
                Err(flow_errors::UNSUPPORTED)
            } else if action == FlowControlAction::Unknown {
                Err(flow_errors::UNKNOWN_ACTION)
            } else {
                backend.flow_control(&run_id, action, node_id.as_deref())
            };
            let reply = RemoteMessage::FlowControlAck {
                request_id,
                run_id,
                ok: result.is_ok(),
                error: result.err().map(str::to_string),
            };
            DispatchOutcome::Handled(vec![(device_id.to_string(), reply)])
        }
        RemoteMessage::ReadFlowNode {
            request_id,
            run_id,
            node_id,
        } => {
            let result = if advertises(backend, capabilities::FLOW_CONTROL) {
                backend.read_flow_node(&request_id, &run_id, &node_id)
            } else {
                Err(flow_errors::UNSUPPORTED)
            };
            let reply = result.unwrap_or_else(|error| {
                RemoteMessage::FlowNodeDetails(Box::new(FlowNodeDetails {
                    request_id,
                    run_id,
                    node_id,
                    error: Some(error.to_string()),
                    ..FlowNodeDetails::default()
                }))
            });
            DispatchOutcome::Handled(vec![(device_id.to_string(), reply)])
        }
        RemoteMessage::ReadFlowDiff {
            request_id,
            run_id,
            node_id,
        } => {
            let result = if advertises(backend, capabilities::FLOW_CONTROL) {
                backend.read_flow_diff(device_id, &request_id, &run_id, &node_id)
            } else {
                Err(flow_errors::UNSUPPORTED)
            };
            let Err(error) = result else {
                return DispatchOutcome::Handled(Vec::new());
            };
            let reply = RemoteMessage::FlowDiff {
                request_id,
                run_id,
                node_id,
                commit: None,
                diff: String::new(),
                truncated: false,
                error: Some(error.to_string()),
            };
            DispatchOutcome::Handled(vec![(device_id.to_string(), reply)])
        }
        RemoteMessage::RequestSessionMetrics => {
            if !advertises(backend, capabilities::SESSION_METRICS) {
                return DispatchOutcome::Handled(Vec::new());
            }
            let reply = session_metrics(backend.session_metrics());
            DispatchOutcome::Handled(vec![(device_id.to_string(), reply)])
        }
        RemoteMessage::CheckSelfUpdate => self_update(backend, device_id, SelfUpdateRequest::Check),
        RemoteMessage::StartSelfUpdate { interrupt_sessions } => self_update(
            backend,
            device_id,
            SelfUpdateRequest::Start { interrupt_sessions },
        ),
        other => DispatchOutcome::Unhandled(other),
    }
}

fn advertises<B: HostBackend>(backend: &B, capability: &str) -> bool {
    backend.capabilities().iter().any(|c| c == capability)
}

fn self_update<B: HostBackend>(
    backend: &mut B,
    device_id: &str,
    request: SelfUpdateRequest,
) -> DispatchOutcome {
    DispatchOutcome::Handled(backend.self_update(device_id, request).unwrap_or_else(|| {
        vec![(
            device_id.to_string(),
            RemoteMessage::Error {
                code: error_codes::REMOTE_UPDATE_DISABLED.to_string(),
                message: "Remote updates are turned off on this host.".to_string(),
            },
        )]
    }))
}

fn queue_changed<B: HostBackend>(backend: &B, proto: &mut RemoteProtocolState) -> DispatchOutcome {
    DispatchOutcome::Handled(
        backend
            .queue_state()
            .map(|state| proto.queue_notifications(&state))
            .unwrap_or_default(),
    )
}

fn queue_add<B: HostBackend>(
    backend: &mut B,
    workspace: &str,
    text: &str,
    target: Option<&str>,
) -> Result<(), &'static str> {
    let workspace = workspace.parse().map_err(|_| queue_errors::WORKSPACE)?;
    let target = target
        .map(str::parse)
        .transpose()
        .map_err(|_| queue_errors::TARGET)?;
    if text.trim().is_empty() {
        return Err(queue_errors::EMPTY);
    }
    backend.queue_add(workspace, text, target)
}

/// Simplified form of [`dispatch_or_passthrough`]: returns the generated messages and ignores
/// unhandled ones.
pub fn dispatch<B: HostBackend>(
    backend: &mut B,
    proto: &mut RemoteProtocolState,
    device_id: &str,
    guest_session: Option<&str>,
    message: RemoteMessage,
) -> Vec<(String, RemoteMessage)> {
    match dispatch_or_passthrough(backend, proto, device_id, guest_session, message) {
        DispatchOutcome::Handled(messages) => messages,
        DispatchOutcome::Unhandled(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_core::flow::FlowAgentSummary;
    use orbit_core::remote::RemoteQueueTask;

    struct FakeBackend {
        ws_id: WorkspaceId,
        sess_id: SessionId,
        written: Vec<(SessionId, Vec<u8>)>,
        started_agents: Vec<(WorkspaceId, AgentKind, String)>,
        started_shells: Vec<WorkspaceId>,
        /// Requested model and whether it was in a worktree, in order.
        started_with: Vec<(Option<String>, bool)>,
        worktrees: bool,
        agents: Vec<AgentKind>,
        /// Open request and what it was answered.
        ask: Option<&'static str>,
        decided: Vec<Decision>,
        /// Request queue; `None` on a host without a queue.
        queue: Option<Vec<String>>,
        paused: bool,
        flow: Option<FlowView>,
        capabilities: Vec<&'static str>,
        /// Update requests that reached the host; `None` when it opted out.
        updates: Option<Vec<(String, SelfUpdateRequest)>>,
        /// Flow control calls that reached the host.
        flow_calls: std::cell::RefCell<Vec<String>>,
    }

    impl FakeBackend {
        fn new() -> Self {
            Self {
                ws_id: WorkspaceId::new_v4(),
                sess_id: SessionId::new_v4(),
                written: Vec::new(),
                started_agents: Vec::new(),
                started_shells: Vec::new(),
                started_with: Vec::new(),
                worktrees: false,
                agents: vec![AgentKind::Claude, AgentKind::Codex],
                ask: None,
                decided: Vec::new(),
                queue: None,
                paused: false,
                flow: None,
                capabilities: Vec::new(),
                updates: Some(Vec::new()),
                flow_calls: Default::default(),
            }
        }
    }

    impl HostBackend for FakeBackend {
        fn self_update(
            &mut self,
            device_id: &str,
            request: SelfUpdateRequest,
        ) -> Option<Vec<(String, RemoteMessage)>> {
            self.updates
                .as_mut()?
                .push((device_id.to_string(), request));
            Some(Vec::new())
        }

        fn device_name(&self) -> String {
            "Orbit Test".to_string()
        }

        fn capabilities(&self) -> Vec<String> {
            self.capabilities.iter().map(|c| c.to_string()).collect()
        }

        fn flow_view(&self) -> Option<FlowView> {
            self.flow.clone()
        }

        fn flow_start(&mut self, request: &FlowStartRequest) -> Result<String, &'static str> {
            let mut calls = self.flow_calls.borrow_mut();
            calls.push(format!("start {}", request.task));
            Ok(format!("run-{}", calls.len()))
        }

        fn flow_control(
            &mut self,
            run_id: &str,
            action: FlowControlAction,
            _node_id: Option<&str>,
        ) -> Result<(), &'static str> {
            let call = format!("{action:?} {run_id}");
            self.flow_calls.borrow_mut().push(call);
            Ok(())
        }

        fn read_flow_node(
            &self,
            _request_id: &str,
            run_id: &str,
            _node_id: &str,
        ) -> Result<RemoteMessage, &'static str> {
            self.flow_calls.borrow_mut().push(format!("node {run_id}"));
            Err(flow_errors::RUN_NOT_FOUND)
        }

        fn read_flow_diff(
            &mut self,
            _device_id: &str,
            _request_id: &str,
            run_id: &str,
            _node_id: &str,
        ) -> Result<(), &'static str> {
            self.flow_calls.borrow_mut().push(format!("diff {run_id}"));
            Ok(())
        }

        fn session_metrics(&self) -> Vec<SessionMetrics> {
            let flow = self.flow.as_ref();
            flow.map(FlowView::session_metrics).unwrap_or_default()
        }

        fn workspaces(&self) -> Vec<RemoteWorkspaceSummary> {
            vec![RemoteWorkspaceSummary {
                id: self.ws_id.to_string(),
                name: "orbit".to_string(),
                path: "/tmp/orbit".to_string(),
                sessions: vec![RemoteSessionSummary {
                    id: self.sess_id.to_string(),
                    title: "Shell 1".to_string(),
                    kind: RemoteSessionKind::Shell,
                    status: RemoteAgentStatus::Idle,
                    finished: false,
                }],
                hidden: false,
            }]
        }

        fn session_running(&self, id: SessionId) -> bool {
            id == self.sess_id
        }

        fn pending_approvals(&self) -> Vec<RemoteMessage> {
            self.ask
                .iter()
                .map(|id| RemoteMessage::ApprovalRequest {
                    id: id.to_string(),
                    session_id: self.sess_id.to_string(),
                    summary: "loja quer rodar um comando: npm test".to_string(),
                    ask: None,
                })
                .collect()
        }

        fn decide_approval(&mut self, id: &str, decision: &Decision) -> bool {
            if self.ask != Some(id) {
                return false;
            }
            self.ask = None;
            self.decided.push(decision.clone());
            true
        }

        fn queue_state(&self) -> Option<RemoteMessage> {
            let queue = self.queue.as_ref()?;
            let tasks = queue.iter().enumerate().map(|(id, text)| RemoteQueueTask {
                id: id as u64,
                workspace_id: self.ws_id.to_string(),
                text: text.clone(),
                truncated: false,
                target: None,
                state: "waiting".to_string(),
                session_id: None,
                started_at: None,
                finished_at: None,
            });
            Some(RemoteMessage::QueueState {
                tasks: tasks.collect(),
                pause: self.paused.then(|| "asked".to_string()),
                agents: Vec::new(),
            })
        }

        fn queue_add(
            &mut self,
            workspace: WorkspaceId,
            text: &str,
            _target: Option<SessionId>,
        ) -> Result<(), &'static str> {
            let queue = self.queue.as_mut().ok_or(queue_errors::UNSUPPORTED)?;
            if workspace != self.ws_id {
                return Err(queue_errors::WORKSPACE);
            }
            queue.push(text.to_string());
            Ok(())
        }

        fn queue_remove(&mut self, id: u64) {
            if let Some(queue) = &mut self.queue {
                queue.remove(id as usize);
            }
        }

        fn queue_pause(&mut self, paused: bool) {
            self.paused = paused;
        }

        fn snapshot(&self, _id: SessionId) -> (String, (u16, u16)) {
            ("\x1b[8;24;80t$ ".to_string(), (80, 24))
        }

        fn write(&mut self, id: SessionId, bytes: &[u8]) {
            self.written.push((id, bytes.to_vec()));
        }

        fn start_agent(
            &mut self,
            workspace: WorkspaceId,
            kind: AgentKind,
            prompt: &str,
        ) -> Result<SessionId, String> {
            self.started_agents
                .push((workspace, kind, prompt.to_string()));
            Ok(SessionId::new_v4())
        }

        fn start_agent_with_options(
            &mut self,
            workspace: WorkspaceId,
            kind: AgentKind,
            prompt: &str,
            options: &StartOptions,
        ) -> Result<SessionId, String> {
            self.started_with.push((options.model.clone(), false));
            self.start_agent(workspace, kind, prompt)
        }

        fn start_isolated_agent(
            &mut self,
            _device_id: &str,
            _workspace: WorkspaceId,
            _kind: AgentKind,
            _prompt: &str,
            options: &StartOptions,
        ) -> bool {
            if self.worktrees {
                self.started_with.push((options.model.clone(), true));
            }
            self.worktrees
        }

        fn can_isolate(&self, _workspace: WorkspaceId) -> Option<bool> {
            self.worktrees.then_some(true)
        }

        fn agent_models(&self, kind: AgentKind) -> Vec<String> {
            orbit_core::agent_options::offered_models(kind, [])
        }

        fn start_terminal(&mut self, workspace: WorkspaceId) -> Result<SessionId, String> {
            self.started_shells.push(workspace);
            Ok(SessionId::new_v4())
        }

        fn available_agents(&self) -> Vec<AgentKind> {
            self.agents.clone()
        }
    }

    const UPDATE_MESSAGES: [RemoteMessage; 3] = [
        RemoteMessage::CheckSelfUpdate,
        RemoteMessage::StartSelfUpdate {
            interrupt_sessions: false,
        },
        RemoteMessage::StartSelfUpdate {
            interrupt_sessions: true,
        },
    ];

    #[test]
    fn guests_cannot_check_or_start_an_update() {
        let mut backend = FakeBackend::new();
        let mut proto = RemoteProtocolState::new();
        let shared = backend.sess_id.to_string();
        for message in UPDATE_MESSAGES {
            assert_eq!(guest_decision(&message, &shared), GuestDecision::Deny);
            let out = dispatch(&mut backend, &mut proto, "guest", Some(&shared), message);
            assert!(matches!(
                out.as_slice(),
                [(_, RemoteMessage::Error { code, .. })] if code == error_codes::READ_ONLY
            ));
        }
        assert_eq!(backend.updates, Some(Vec::new()));
    }

    #[test]
    fn owners_reach_the_update_unless_the_host_opted_out() {
        let mut backend = FakeBackend::new();
        let mut proto = RemoteProtocolState::new();
        for message in UPDATE_MESSAGES {
            dispatch(&mut backend, &mut proto, "phone", None, message);
        }
        let start = |interrupt_sessions| SelfUpdateRequest::Start { interrupt_sessions };
        assert_eq!(
            backend.updates.take().unwrap(),
            [SelfUpdateRequest::Check, start(false), start(true)]
                .map(|request| ("phone".to_string(), request))
        );
        for message in UPDATE_MESSAGES {
            let out = dispatch(&mut backend, &mut proto, "phone", None, message);
            assert!(matches!(
                out.as_slice(),
                [(to, RemoteMessage::Error { code, .. })]
                    if to == "phone" && code == error_codes::REMOTE_UPDATE_DISABLED
            ));
        }
    }

    #[test]
    fn the_queue_reaches_the_phones_that_asked_and_a_repeated_request_enters_once() {
        let mut backend = FakeBackend::new();
        backend.queue = Some(vec!["um".to_string()]);
        let mut proto = RemoteProtocolState::new();
        proto.device_connected("a".to_string());
        proto.device_connected("b".to_string());
        let texts = |messages: &[(String, RemoteMessage)]| {
            messages
                .iter()
                .filter_map(|(device, message)| match message {
                    RemoteMessage::QueueState { tasks, pause, .. } => {
                        let texts: Vec<&str> = tasks.iter().map(|t| t.text.as_str()).collect();
                        Some(format!("{device}:{}:{}", texts.join(","), pause.is_some()))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let watched = dispatch(
            &mut backend,
            &mut proto,
            "a",
            None,
            RemoteMessage::WatchQueue,
        );
        assert_eq!(texts(&watched), ["a:um:false"]);
        assert!(proto.queue_is_watched());

        let add = |id: &str, workspace: &str, text: &str| RemoteMessage::QueueAdd {
            request_id: id.to_string(),
            workspace_id: workspace.to_string(),
            text: text.to_string(),
            target: None,
        };
        let ws = backend.ws_id.to_string();
        let added = |error: Option<&str>| RemoteMessage::QueueAdded {
            request_id: "r1".to_string(),
            error: error.map(str::to_string),
        };
        let out = dispatch(&mut backend, &mut proto, "a", None, add("r1", &ws, "dois"));
        assert_eq!(out[0], ("a".to_string(), added(None)));
        assert_eq!(texts(&out), ["a:um,dois:false"]);
        // Double tap, or the same request after a drop: confirm without adding it again.
        let again = dispatch(&mut backend, &mut proto, "a", None, add("r1", &ws, "dois"));
        assert_eq!(again, [("a".to_string(), added(None))]);
        proto.device_disconnected("a");
        assert!(!proto.queue_is_watched());
        dispatch(&mut backend, &mut proto, "a", None, add("r1", &ws, "dois"));
        assert_eq!(backend.queue.as_ref().unwrap().len(), 2);
        // Another device with the same id is another request.
        dispatch(&mut backend, &mut proto, "b", None, add("r1", &ws, "tres"));
        assert_eq!(backend.queue.as_ref().unwrap().len(), 3);

        // A refused request can be sent again.
        for (workspace, text, error) in [
            ("nada", "x", queue_errors::WORKSPACE),
            (ws.as_str(), "  ", queue_errors::EMPTY),
        ] {
            let out = dispatch(
                &mut backend,
                &mut proto,
                "c",
                None,
                add("r1", workspace, text),
            );
            assert_eq!(out, [("c".to_string(), added(Some(error)))]);
        }

        dispatch(
            &mut backend,
            &mut proto,
            "b",
            None,
            RemoteMessage::WatchQueue,
        );
        let pause = RemoteMessage::QueuePause { paused: true };
        let out = dispatch(&mut backend, &mut proto, "b", None, pause.clone());
        assert_eq!(texts(&out), ["b:um,dois,tres:true"]);
        assert!(dispatch(&mut backend, &mut proto, "b", None, pause).is_empty());
        let out = dispatch(
            &mut backend,
            &mut proto,
            "b",
            None,
            RemoteMessage::QueueRemove { id: 0 },
        );
        assert_eq!(texts(&out), ["b:dois,tres:true"]);
    }

    #[test]
    fn guests_and_hosts_without_a_queue_get_none() {
        let mut backend = FakeBackend::new();
        let mut proto = RemoteProtocolState::new();
        let watch = || RemoteMessage::WatchQueue;
        assert!(dispatch(&mut backend, &mut proto, "a", None, watch()).is_empty());
        assert!(!proto.queue_is_watched());
        backend.queue = Some(Vec::new());
        let shared = backend.sess_id.to_string();
        let out = dispatch(&mut backend, &mut proto, "a", Some(&shared), watch());
        assert!(
            matches!(&out[0].1, RemoteMessage::Error { code, .. } if code == error_codes::READ_ONLY)
        );
        assert!(!proto.queue_is_watched());
    }

    /// One agent called `title`, with `cost` micro-dollars.
    fn flow(title: &str, cost: u64) -> FlowView {
        FlowView {
            agents: vec![FlowAgentSummary {
                session_id: "s".to_string(),
                title: title.to_string(),
                metrics: Some(SessionMetrics {
                    cost_micros: cost,
                    ..SessionMetrics::new("s", "w", Some("claude"))
                }),
                ..FlowAgentSummary::default()
            }],
            ..FlowView::default()
        }
    }

    /// Who got what: `a=title` for a whole view, `a:cost` for metrics.
    fn flow_updates(messages: &[(String, RemoteMessage)]) -> Vec<String> {
        messages
            .iter()
            .map(|(device, message)| match message {
                RemoteMessage::FlowState { view, .. } => {
                    format!("{device}={}", view.agents[0].title)
                }
                RemoteMessage::SessionMetrics { sessions, .. } => {
                    format!("{device}:{}", sessions[0].cost_micros)
                }
                other => panic!("{other:?}"),
            })
            .collect()
    }

    fn flow_host() -> (FakeBackend, RemoteProtocolState) {
        let mut backend = FakeBackend::new();
        backend.capabilities = vec![capabilities::FLOW, capabilities::SESSION_METRICS];
        backend.flow = Some(flow("one", 1));
        (backend, RemoteProtocolState::new())
    }

    fn owner(
        backend: &mut FakeBackend,
        proto: &mut RemoteProtocolState,
        device: &str,
        message: RemoteMessage,
    ) -> Vec<(String, RemoteMessage)> {
        dispatch(backend, proto, device, None, message)
    }

    #[test]
    fn flow_updates_go_out_once_per_second_and_only_the_last_one() {
        let (mut backend, mut proto) = flow_host();
        let nobody = |_: &str| false;
        let watch = || RemoteMessage::WatchFlow;
        // Nobody asked: nothing goes out.
        let start = Instant::now();
        assert!(proto
            .flow_notifications(flow("one", 1), start, nobody)
            .is_empty());
        let out = owner(&mut backend, &mut proto, "a", watch());
        assert_eq!(flow_updates(&out), ["a=one"]);

        // The dispatcher read the clock after `start` and before `t0`.
        let t0 = Instant::now();
        let ms = |ms| t0 + Duration::from_millis(ms);
        let mut publish =
            |title: &str, at| flow_updates(&proto.flow_notifications(flow(title, 1), at, nobody));
        assert!(publish("two", start).is_empty());
        assert!(publish("three", start + Duration::from_millis(900)).is_empty());
        // The window passed: the latest goes, the one in the middle never does.
        assert_eq!(publish("three", ms(1000)), ["a=three"]);
        assert!(publish("three", ms(5000)).is_empty());
        assert_eq!(publish("four", ms(5000)), ["a=four"]);
        assert!(publish("five", ms(5999)).is_empty());
        assert_eq!(flow_updates(&proto.flush_flow(ms(5999))), [""; 0]);
        assert_eq!(flow_updates(&proto.flush_flow(ms(6000))), ["a=five"]);
        assert!(proto.flush_flow(ms(9000)).is_empty());

        // What changed and changed back is not news.
        let mut publish =
            |title: &str, at| flow_updates(&proto.flow_notifications(flow(title, 1), at, nobody));
        assert_eq!(publish("six", ms(10_000)), ["a=six"]);
        assert!(publish("seven", ms(10_100)).is_empty());
        assert!(publish("six", ms(10_200)).is_empty());
        assert!(proto.flush_flow(ms(12_000)).is_empty());
    }

    #[test]
    fn asking_for_the_flow_again_does_not_get_around_the_limit() {
        let (mut backend, mut proto) = flow_host();
        let watch = || RemoteMessage::WatchFlow;
        assert_eq!(
            owner(&mut backend, &mut proto, "a", watch()).len(),
            1,
            "the first answer is immediate"
        );
        owner(&mut backend, &mut proto, "a", RemoteMessage::UnwatchFlow);
        assert!(!proto.flow_is_watched());
        let later = Instant::now() + FLOW_PUSH_MIN_INTERVAL;
        assert!(proto.flush_flow(later).is_empty());
        assert!(owner(&mut backend, &mut proto, "a", watch()).is_empty());
        // Another device has its own window, and its request does not take what `a` waits for.
        let out = owner(&mut backend, &mut proto, "b", watch());
        assert_eq!(flow_updates(&out), ["b=one"]);
        assert_eq!(flow_updates(&proto.flush_flow(later)), ["a=one"]);

        proto.device_disconnected("a");
        assert!(proto.flow_is_watched());
        let updates = proto.flow_notifications(
            flow("two", 1),
            Instant::now() + FLOW_PUSH_MIN_INTERVAL,
            |_| false,
        );
        assert_eq!(flow_updates(&updates), ["b=two"]);
        proto.clear_all();
        assert!(!proto.flow_is_watched());
        assert!(proto.flow_pushed.is_empty() && proto.reads_metrics.is_empty());
        // A new connection starts clean.
        assert_eq!(owner(&mut backend, &mut proto, "a", watch()).len(), 1);
    }

    #[test]
    fn metrics_alone_go_to_the_devices_that_read_them() {
        let (mut backend, mut proto) = flow_host();
        let hello = RemoteMessage::Hello {
            version: PROTOCOL_VERSION,
            device_name: "Orbit Web".to_string(),
            capabilities: vec![capabilities::SESSION_METRICS.to_string()],
            app_version: None,
            host_kind: None,
        };
        owner(&mut backend, &mut proto, "new", hello);
        for device in ["new", "old"] {
            owner(&mut backend, &mut proto, device, RemoteMessage::WatchFlow);
        }
        let t0 = Instant::now();
        let mut publish = |view, secs| {
            let at = t0 + Duration::from_secs(secs);
            flow_updates(&proto.flow_notifications(view, at, |_| false))
        };
        assert_eq!(publish(flow("one", 2), 1), ["new:2", "old=one"]);
        assert_eq!(publish(flow("two", 3), 2), ["new=two", "old=two"]);

        let out = owner(
            &mut backend,
            &mut proto,
            "old",
            RemoteMessage::RequestSessionMetrics,
        );
        assert_eq!(flow_updates(&out), ["old:1"]);
    }

    #[test]
    fn guests_never_get_the_flow() {
        let (mut backend, mut proto) = flow_host();
        let shared = backend.sess_id.to_string();
        for message in [
            RemoteMessage::WatchFlow,
            RemoteMessage::UnwatchFlow,
            RemoteMessage::RequestSessionMetrics,
        ] {
            assert_eq!(guest_decision(&message, &shared), GuestDecision::Deny);
            let out = dispatch(&mut backend, &mut proto, "g", Some(&shared), message);
            assert!(matches!(
                out.as_slice(),
                [(_, RemoteMessage::Error { code, .. })] if code == error_codes::READ_ONLY
            ));
        }
        assert!(!proto.flow_is_watched());

        // Even one that ended up among the watchers.
        for device in ["g", "a"] {
            owner(&mut backend, &mut proto, device, RemoteMessage::WatchFlow);
        }
        let later = Instant::now() + FLOW_PUSH_MIN_INTERVAL;
        let out = proto.flow_notifications(flow("two", 1), later, |device| device == "g");
        assert_eq!(flow_updates(&out), ["a=two"]);
        assert!(!proto.flow_watchers.contains_key("g"));
    }

    #[test]
    fn a_host_without_the_capabilities_does_not_answer() {
        let (mut backend, mut proto) = flow_host();
        backend.capabilities.clear();
        for message in [
            RemoteMessage::WatchFlow,
            RemoteMessage::RequestSessionMetrics,
        ] {
            assert!(owner(&mut backend, &mut proto, "a", message).is_empty());
        }
        assert!(!proto.flow_is_watched());
        backend.capabilities = vec![capabilities::FLOW];
        backend.flow = None;
        assert!(owner(&mut backend, &mut proto, "a", RemoteMessage::WatchFlow).is_empty());
        assert!(!proto.flow_is_watched());
    }

    #[test]
    fn dispatch_handles_input_limits_and_session_lookup() {
        let mut backend = FakeBackend::new();
        let mut proto = RemoteProtocolState::new();
        let sess_id = backend.sess_id.to_string();

        // Input over 64 KiB is rejected.
        let big = "x".repeat(MAX_REMOTE_INPUT_BYTES + 1);
        let out = dispatch(
            &mut backend,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::Input {
                session_id: sess_id.clone(),
                data: big,
            },
        );
        assert!(matches!(
            out.as_slice(),
            [(_, RemoteMessage::Error { code, .. })] if code == error_codes::INVALID_PAYLOAD
        ));
        assert!(backend.written.is_empty());

        // Valid input writes to backend.
        let out = dispatch(
            &mut backend,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::Input {
                session_id: sess_id,
                data: "echo ok\n".to_string(),
            },
        );
        assert!(out.is_empty());
        assert_eq!(backend.written.len(), 1);
        assert_eq!(backend.written[0].1, b"echo ok\n");

        // Unknown session returns SESSION_NOT_FOUND.
        let out = dispatch(
            &mut backend,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::Input {
                session_id: SessionId::new_v4().to_string(),
                data: "ls\n".to_string(),
            },
        );
        assert!(matches!(
            out.as_slice(),
            [(_, RemoteMessage::Error { code, .. })] if code == error_codes::SESSION_NOT_FOUND
        ));
    }

    #[test]
    fn owners_see_and_answer_pending_approvals_and_guests_do_not() {
        let mut backend = FakeBackend::new();
        backend.ask = Some("ask-1");
        let session = backend.sess_id.to_string();
        let mut proto = RemoteProtocolState::new();
        let answer = |id: &str| RemoteMessage::ApprovalDecision {
            id: id.to_string(),
            approve: false,
            reason: Some("use pnpm".to_string()),
            answers: Vec::new(),
        };

        // Guest: neither sees the request nor answers it.
        let list = RemoteMessage::ListWorkspaces;
        let guest = dispatch(&mut backend, &mut proto, "g", Some(&session), list.clone());
        assert!(matches!(
            guest.as_slice(),
            [(_, RemoteMessage::Workspaces { .. })]
        ));
        let denied = dispatch(
            &mut backend,
            &mut proto,
            "g",
            Some(&session),
            answer("ask-1"),
        );
        assert!(matches!(
            denied.as_slice(),
            [(_, RemoteMessage::Error { code, .. })] if code == error_codes::READ_ONLY
        ));
        assert!(backend.decided.is_empty());

        // Old phone app: it would show only the first line of the command.
        let hello = |capabilities: Vec<String>| RemoteMessage::Hello {
            version: PROTOCOL_VERSION,
            device_name: "Orbit Web".to_string(),
            capabilities,
            app_version: None,
            host_kind: None,
        };
        for device in ["d", "old"] {
            proto.device_connected(device.to_string());
        }
        dispatch(&mut backend, &mut proto, "old", None, hello(Vec::new()));
        let old = dispatch(&mut backend, &mut proto, "old", None, list.clone());
        assert!(matches!(
            old.as_slice(),
            [(_, RemoteMessage::Workspaces { .. })]
        ));

        let ready = vec![capabilities::APPROVALS.to_string()];
        dispatch(&mut backend, &mut proto, "d", None, hello(ready));
        assert_eq!(proto.approval_devices().collect::<Vec<_>>(), ["d"]);
        let owner = dispatch(&mut backend, &mut proto, "d", None, list);
        assert!(matches!(
            owner.as_slice(),
            [
                (_, RemoteMessage::Workspaces { .. }),
                (_, RemoteMessage::ApprovalRequest { id, .. })
            ] if id == "ask-1"
        ));
        assert!(dispatch(&mut backend, &mut proto, "d", None, answer("ask-1")).is_empty());
        assert_eq!(
            backend.decided,
            vec![Decision::Deny(Some("use pnpm".to_string()))]
        );
        // Answering again, or a request that is already gone, says it no longer exists.
        let late = dispatch(&mut backend, &mut proto, "d", None, answer("ask-1"));
        assert!(matches!(
            late.as_slice(),
            [(_, RemoteMessage::Error { code, .. })] if code == error_codes::APPROVAL_NOT_FOUND
        ));
        proto.device_disconnected("d");
        assert_eq!(proto.approval_devices().count(), 0);
    }

    #[test]
    fn dispatch_enforces_guest_read_only_isolation() {
        let mut backend = FakeBackend::new();
        let mut proto = RemoteProtocolState::new();
        let shared = backend.sess_id.to_string();

        // Guest ListWorkspaces strips path and id.
        let out = dispatch(
            &mut backend,
            &mut proto,
            "guest-1",
            Some(&shared),
            RemoteMessage::ListWorkspaces,
        );
        let [(_, RemoteMessage::Workspaces { workspaces })] = out.as_slice() else {
            panic!("expected filtered Workspaces");
        };
        assert_eq!(workspaces.len(), 1);
        assert!(workspaces[0].path.is_empty());
        assert!(workspaces[0].id.is_empty());

        // Guest Input, StartAgent, ListDir, GitStatus are all denied with READ_ONLY.
        for msg in [
            RemoteMessage::Input {
                session_id: shared.clone(),
                data: "rm -rf /\n".into(),
            },
            RemoteMessage::StartAgent {
                workspace_id: backend.ws_id.to_string(),
                prompt: "oi".into(),
                provider: None,
                skip_permissions: false,
                model: None,
                isolate: false,
            },
            RemoteMessage::Resize {
                session_id: shared.clone(),
                cols: 120,
                rows: 40,
            },
            RemoteMessage::OpenShell {
                workspace_id: backend.ws_id.to_string(),
                cols: Some(80),
                rows: Some(24),
            },
            RemoteMessage::CloseSession {
                session_id: shared.clone(),
            },
            RemoteMessage::CreateWorkspace {
                name: "x".into(),
                path: "/tmp".into(),
            },
            RemoteMessage::ListDir {
                workspace_id: backend.ws_id.to_string(),
                path: String::new(),
            },
            RemoteMessage::GitStatus {
                workspace_id: backend.ws_id.to_string(),
            },
            RemoteMessage::ListLibrary {
                workspace_id: backend.ws_id.to_string(),
            },
            RemoteMessage::ReadLibraryItem {
                workspace_id: backend.ws_id.to_string(),
                id: "a".into(),
                file: None,
            },
            RemoteMessage::SaveLibraryItem {
                workspace_id: backend.ws_id.to_string(),
                id: "a".into(),
                file: None,
                content: "x".into(),
                revision: "r".into(),
            },
            RemoteMessage::CreateLibraryItem {
                workspace_id: backend.ws_id.to_string(),
                place: "p".into(),
                name: "x".into(),
                description: "x".into(),
            },
            RemoteMessage::DeleteLibraryItem {
                workspace_id: backend.ws_id.to_string(),
                id: "a".into(),
            },
            RemoteMessage::ListConversations {
                workspace_id: backend.ws_id.to_string(),
                query: String::new(),
                everywhere: true,
            },
            RemoteMessage::ReadChat {
                session_id: shared.clone(),
                revision: None,
            },
            RemoteMessage::ListAgentOptions {
                workspace_id: backend.ws_id.to_string(),
            },
            RemoteMessage::StartAgent {
                workspace_id: backend.ws_id.to_string(),
                prompt: String::new(),
                provider: None,
                skip_permissions: false,
                model: Some("opus".into()),
                isolate: true,
            },
            RemoteMessage::ResumeConversation {
                workspace_id: backend.ws_id.to_string(),
                id: "a".into(),
                skip_permissions: true,
            },
            RemoteMessage::Subscribe {
                session_id: SessionId::new_v4().to_string(),
                window: 16,
            },
        ] {
            let out = dispatch(&mut backend, &mut proto, "guest-1", Some(&shared), msg);
            assert!(matches!(
                out.as_slice(),
                [(_, RemoteMessage::Error { code, .. })] if code == error_codes::READ_ONLY
            ));
        }
        assert!(backend.written.is_empty());

        // Guest Subscribe to the shared session succeeds and sends snapshot.
        let out = dispatch(
            &mut backend,
            &mut proto,
            "guest-1",
            Some(&shared),
            RemoteMessage::Subscribe {
                session_id: shared.clone(),
                window: 16,
            },
        );
        assert!(matches!(
            out.as_slice(),
            [(_, RemoteMessage::TerminalOutput { seq: 1, .. })]
        ));
    }

    #[test]
    fn dispatch_saves_files_in_the_host_folder_and_types_them_in_a_session() {
        struct FilesBackend {
            inner: FakeBackend,
            dir: PathBuf,
            pasted: Vec<(SessionId, String, Vec<PathBuf>)>,
        }
        impl HostBackend for FilesBackend {
            fn device_name(&self) -> String {
                self.inner.device_name()
            }
            fn workspaces(&self) -> Vec<RemoteWorkspaceSummary> {
                self.inner.workspaces()
            }
            fn session_running(&self, id: SessionId) -> bool {
                self.inner.session_running(id)
            }
            fn snapshot(&self, id: SessionId) -> (String, (u16, u16)) {
                self.inner.snapshot(id)
            }
            fn write(&mut self, id: SessionId, bytes: &[u8]) {
                self.inner.write(id, bytes);
            }
            fn start_agent(
                &mut self,
                workspace: WorkspaceId,
                kind: AgentKind,
                prompt: &str,
            ) -> Result<SessionId, String> {
                self.inner.start_agent(workspace, kind, prompt)
            }
            fn start_terminal(&mut self, workspace: WorkspaceId) -> Result<SessionId, String> {
                self.inner.start_terminal(workspace)
            }
            fn available_agents(&self) -> Vec<AgentKind> {
                self.inner.available_agents()
            }
            fn uploads_dir(&self) -> Option<PathBuf> {
                Some(self.dir.clone())
            }
            fn paste_files(&mut self, id: SessionId, text: &str, files: &[PathBuf]) {
                self.pasted.push((id, text.to_string(), files.to_vec()));
            }
        }

        let mut proto = RemoteProtocolState::new();
        let mut backend = FilesBackend {
            inner: FakeBackend::new(),
            dir: std::env::temp_dir().join(format!("orbit-files-{}", SessionId::new_v4())),
            pasted: Vec::new(),
        };
        let session = backend.inner.sess_id;
        let chunk = RemoteMessage::UploadChunk {
            upload_id: "u1".into(),
            name: "../../erro.txt".into(),
            size: 3,
            offset: 0,
            data: "b2kK".into(),
        };
        let with_files = |session_id: SessionId| RemoteMessage::InputWithFiles {
            session_id: session_id.to_string(),
            text: "veja".into(),
            uploads: vec!["u1".into()],
        };
        let code_of = |out: Vec<(String, RemoteMessage)>| match out.as_slice() {
            [(_, RemoteMessage::Error { code, .. })] => code.clone(),
            other => panic!("expected an error, got {other:?}"),
        };

        // A guest does not send files or type with them.
        let shared = session.to_string();
        for message in [chunk.clone(), with_files(session)] {
            let out = dispatch(&mut backend, &mut proto, "guest", Some(&shared), message);
            assert_eq!(code_of(out), error_codes::READ_ONLY);
        }
        assert!(!backend.dir.exists());

        let out = dispatch(&mut backend, &mut proto, "d", None, with_files(session));
        assert_eq!(code_of(out), error_codes::UPLOAD_NOT_FOUND);

        let out = dispatch(&mut backend, &mut proto, "d", None, chunk.clone());
        assert!(matches!(
            out.as_slice(),
            [(
                _,
                RemoteMessage::UploadProgress {
                    received: 3,
                    done: true,
                    ..
                }
            )]
        ));
        // A dropped connection does not lose what already arrived.
        proto.clear_all();
        let out = dispatch(
            &mut backend,
            &mut proto,
            "d",
            None,
            with_files(SessionId::new_v4()),
        );
        assert_eq!(code_of(out), error_codes::SESSION_NOT_FOUND);
        let out = dispatch(&mut backend, &mut proto, "d", None, with_files(session));
        assert!(out.is_empty());
        let [(id, text, files)] = backend.pasted.as_slice() else {
            panic!("expected one paste");
        };
        assert_eq!((*id, text.as_str()), (session, "veja"));
        assert_eq!(files[0].parent(), Some(backend.dir.as_path()));
        assert_eq!(std::fs::read(&files[0]).unwrap(), b"oi\n");
        let _ = std::fs::remove_dir_all(&backend.dir);
    }

    #[test]
    fn dispatch_validates_start_agent_prompt_and_provider() {
        let mut backend = FakeBackend::new();
        let mut proto = RemoteProtocolState::new();
        let ws_id = backend.ws_id.to_string();

        // Prompt > 8192 bytes fails.
        let out = dispatch(
            &mut backend,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::StartAgent {
                workspace_id: ws_id.clone(),
                prompt: "a".repeat(MAX_REMOTE_PROMPT_BYTES + 1),
                provider: None,
                skip_permissions: false,
                model: None,
                isolate: false,
            },
        );
        assert!(matches!(
            out.as_slice(),
            [(_, RemoteMessage::Error { code, .. })] if code == error_codes::INVALID_PAYLOAD
        ));

        // Unavailable provider fails.
        let out = dispatch(
            &mut backend,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::StartAgent {
                workspace_id: ws_id.clone(),
                prompt: "oi".into(),
                provider: Some("agy".into()),
                skip_permissions: false,
                model: None,
                isolate: false,
            },
        );
        assert!(matches!(
            out.as_slice(),
            [(_, RemoteMessage::Error { code, .. })] if code == error_codes::INVALID_PAYLOAD
        ));

        // Valid StartAgent emits AgentStatus + Workspaces + SessionStarted.
        let out = dispatch(
            &mut backend,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::StartAgent {
                workspace_id: ws_id,
                prompt: "rodar testes".into(),
                provider: Some("codex".into()),
                skip_permissions: true,
                model: None,
                isolate: false,
            },
        );
        assert_eq!(out.len(), 3);
        assert!(matches!(out[0].1, RemoteMessage::AgentStatus { .. }));
        assert!(matches!(out[1].1, RemoteMessage::Workspaces { .. }));
        assert!(matches!(out[2].1, RemoteMessage::SessionStarted { .. }));
        assert_eq!(backend.started_agents[0].1, AgentKind::Codex);
    }

    #[test]
    fn dispatch_only_starts_models_and_worktrees_the_host_offers() {
        let mut backend = FakeBackend::new();
        let mut proto = RemoteProtocolState::new();
        let mut start = |backend: &mut FakeBackend, provider: &str, model: &str, isolate| {
            let message = RemoteMessage::StartAgent {
                workspace_id: backend.ws_id.to_string(),
                prompt: "oi".into(),
                provider: Some(provider.into()),
                skip_permissions: false,
                model: (!model.is_empty()).then(|| model.to_string()),
                isolate,
            };
            let mut out = dispatch(backend, &mut proto, "dev-1", None, message);
            match out.pop() {
                Some((_, RemoteMessage::Error { code, .. })) => Some(code),
                _ => None,
            }
        };
        for (provider, model) in [
            ("claude", "gpt-5"),
            ("claude", "--dangerously-skip-permissions"),
            ("claude", " opus"),
            ("codex", "opus"),
        ] {
            assert_eq!(
                start(&mut backend, provider, model, false).as_deref(),
                Some(error_codes::MODEL_UNAVAILABLE),
                "{provider} {model}"
            );
        }
        assert!(start(&mut backend, "claude", "opus", true).is_some());
        assert!(backend.started_with.is_empty());

        backend.worktrees = true;
        assert!(start(&mut backend, "claude", "x", true).is_some());
        assert_eq!(start(&mut backend, "claude", "opus", true), None);
        assert_eq!(start(&mut backend, "codex", "gpt-5", false), None);
        assert_eq!(start(&mut backend, "claude", "", false), None);
        assert_eq!(
            backend.started_with,
            [
                (Some("opus".to_string()), true),
                (Some("gpt-5".to_string()), false),
                (None, false)
            ]
        );
        let RemoteMessage::AgentOptions {
            agents, worktree, ..
        } = agent_options(&backend, backend.ws_id.to_string())
        else {
            panic!("expected AgentOptions");
        };
        assert_eq!(agents[1].agent, "codex");
        assert_eq!(agents[1].models, ["gpt-5-mini", "gpt-5"]);
        assert_eq!(worktree, Some(true));
    }

    #[test]
    fn dispatch_passes_through_extension_messages_for_owners() {
        let mut backend = FakeBackend::new();
        let mut proto = RemoteProtocolState::new();
        let ws_id = backend.ws_id.to_string();
        let res = dispatch_or_passthrough(
            &mut backend,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::ListDir {
                workspace_id: ws_id,
                path: "src".into(),
            },
        );
        assert!(matches!(
            res,
            DispatchOutcome::Unhandled(RemoteMessage::ListDir { .. })
        ));
    }

    #[test]
    fn dispatch_v2_capabilities_gate_resize_open_close_and_create() {
        struct ServerBackend {
            ws_id: WorkspaceId,
            sess_id: SessionId,
            resized: Vec<(SessionId, u16, u16)>,
            closed: Vec<SessionId>,
            created: Vec<(String, String)>,
            caps: Vec<String>,
        }
        impl HostBackend for ServerBackend {
            fn device_name(&self) -> String {
                "Oracle Server".into()
            }
            fn capabilities(&self) -> Vec<String> {
                self.caps.clone()
            }
            fn workspaces(&self) -> Vec<RemoteWorkspaceSummary> {
                vec![RemoteWorkspaceSummary {
                    id: self.ws_id.to_string(),
                    name: "orbit".into(),
                    path: "/srv/orbit".into(),
                    sessions: vec![],
                    hidden: false,
                }]
            }
            fn session_running(&self, id: SessionId) -> bool {
                id == self.sess_id
            }
            fn snapshot(&self, _id: SessionId) -> (String, (u16, u16)) {
                (String::new(), (80, 24))
            }
            fn write(&mut self, _id: SessionId, _bytes: &[u8]) {}
            fn start_agent(
                &mut self,
                _w: WorkspaceId,
                _k: AgentKind,
                _p: &str,
            ) -> Result<SessionId, String> {
                Ok(SessionId::new_v4())
            }
            fn start_terminal(&mut self, _w: WorkspaceId) -> Result<SessionId, String> {
                Ok(SessionId::new_v4())
            }
            fn open_shell(
                &mut self,
                _w: WorkspaceId,
                _c: Option<u16>,
                _r: Option<u16>,
            ) -> Result<SessionId, String> {
                Ok(SessionId::new_v4())
            }
            fn resize(&mut self, id: SessionId, cols: u16, rows: u16) -> Result<(), String> {
                self.resized.push((id, cols, rows));
                Ok(())
            }
            fn close_session(&mut self, id: SessionId) -> Result<(), String> {
                self.closed.push(id);
                Ok(())
            }
            fn create_workspace(&mut self, name: &str, path: &str) -> Result<(), String> {
                self.created.push((name.into(), path.into()));
                Ok(())
            }
            fn available_agents(&self) -> Vec<AgentKind> {
                vec![AgentKind::Claude]
            }
        }

        // Desktop-like host without v2 capabilities silently ignores v2 messages.
        let mut desktop = ServerBackend {
            ws_id: WorkspaceId::new_v4(),
            sess_id: SessionId::new_v4(),
            resized: Vec::new(),
            closed: Vec::new(),
            created: Vec::new(),
            caps: Vec::new(),
        };
        let mut proto = RemoteProtocolState::new();
        let sid = desktop.sess_id.to_string();
        assert!(dispatch(
            &mut desktop,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::Resize {
                session_id: sid.clone(),
                cols: 120,
                rows: 40,
            }
        )
        .is_empty());
        assert!(desktop.resized.is_empty());

        // Server host advertises capabilities and handles Resize/OpenShell/CloseSession/CreateWorkspace.
        let mut srv = ServerBackend {
            ws_id: WorkspaceId::new_v4(),
            sess_id: SessionId::new_v4(),
            resized: Vec::new(),
            closed: Vec::new(),
            created: Vec::new(),
            caps: vec![
                capabilities::SERVER.into(),
                capabilities::RESIZE.into(),
                capabilities::OPEN_SHELL.into(),
                capabilities::CLOSE_SESSION.into(),
                capabilities::CREATE_WORKSPACE.into(),
            ],
        };
        let mut proto = RemoteProtocolState::new();
        proto.device_connected("dev-1".into());
        proto.device_connected("dev-2".into());
        let sid = srv.sess_id.to_string();
        let wid = srv.ws_id.to_string();
        let _ = proto.subscribe_terminal("dev-1", &sid, 16, b"", (80, 24));
        let _ = proto.subscribe_terminal("dev-2", &sid, 16, b"", (80, 24));

        // Resize notifies dev-2 (the other subscriber) with CSI 8 ; rows ; cols t.
        let out = dispatch(
            &mut srv,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::Resize {
                session_id: sid.clone(),
                cols: 132,
                rows: 42,
            },
        );
        assert_eq!(srv.resized, vec![(srv.sess_id, 132, 42)]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, "dev-2");

        // dev-2 fits it to its screen, then dev-1 asks for its size again.
        let resize = |cols, rows| RemoteMessage::Resize {
            session_id: sid.clone(),
            cols,
            rows,
        };
        dispatch(&mut srv, &mut proto, "dev-2", None, resize(46, 38));
        let out = dispatch(&mut srv, &mut proto, "dev-1", None, resize(132, 42));
        assert_eq!(srv.resized.last(), Some(&(srv.sess_id, 132, 42)));
        assert!(matches!(out.as_slice(), [(device, _)] if device == "dev-2"));

        // dev-1 leaves: the size of dev-2 is due. A guest can neither resize nor release.
        let release = RemoteMessage::ReleaseSize {
            session_id: sid.clone(),
        };
        for message in [resize(60, 20), release.clone()] {
            let out = dispatch(&mut srv, &mut proto, "dev-2", Some(&sid), message);
            assert!(matches!(
                out.as_slice(),
                [(_, RemoteMessage::Error { code, .. })] if code == error_codes::READ_ONLY
            ));
        }
        assert!(proto.sizes.take_changed().is_empty());
        assert!(dispatch(&mut srv, &mut proto, "dev-1", None, release).is_empty());
        assert_eq!(proto.sizes.take_changed(), [(sid.clone(), Some((46, 38)))]);
        proto.device_disconnected("dev-2");
        assert_eq!(proto.sizes.take_changed(), [(sid.clone(), None)]);
        proto.device_connected("dev-2".into());

        // Out-of-range resize fails.
        let out = dispatch(
            &mut srv,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::Resize {
                session_id: sid.clone(),
                cols: 10,
                rows: 40,
            },
        );
        assert!(matches!(
            out.as_slice(),
            [(_, RemoteMessage::Error { code, .. })] if code == error_codes::INVALID_PAYLOAD
        ));

        // OpenShell replies with Workspaces + SessionOpened.
        let out = dispatch(
            &mut srv,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::OpenShell {
                workspace_id: wid,
                cols: Some(100),
                rows: Some(30),
            },
        );
        assert_eq!(out.len(), 2);
        assert!(matches!(out[1].1, RemoteMessage::SessionOpened { .. }));

        // CreateWorkspace + CloseSession.
        let out = dispatch(
            &mut srv,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::CreateWorkspace {
                name: "demo".into(),
                path: "/srv/demo".into(),
            },
        );
        assert!(matches!(
            out.as_slice(),
            [(_, RemoteMessage::Workspaces { .. })]
        ));
        assert_eq!(srv.created.len(), 1);

        let out = dispatch(
            &mut srv,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::CloseSession { session_id: sid },
        );
        assert_eq!(srv.closed, vec![srv.sess_id]);
        assert_eq!(out.len(), 2);
    }

    fn flow_control_messages() -> [RemoteMessage; 4] {
        let ids = || ("q".to_string(), "run".to_string(), "a".to_string());
        let (request_id, run_id, node_id) = ids();
        let start = RemoteMessage::FlowStart {
            request_id,
            workspace_id: "w".into(),
            task: "do it".into(),
            mode: None,
            agent: None,
            max_cost_micros: None,
            max_tokens: None,
            max_nodes: None,
        };
        let (request_id, run_id_control, _) = ids();
        let control = RemoteMessage::FlowControl {
            request_id,
            run_id: run_id_control,
            action: FlowControlAction::Stop,
            node_id: None,
        };
        let node = RemoteMessage::ReadFlowNode {
            request_id: "q".into(),
            run_id: run_id.clone(),
            node_id: node_id.clone(),
        };
        let diff = RemoteMessage::ReadFlowDiff {
            request_id: "q".into(),
            run_id,
            node_id,
        };
        [start, control, node, diff]
    }

    #[test]
    fn guests_never_reach_flow_control() {
        let mut backend = FakeBackend::new();
        backend.capabilities = vec![capabilities::FLOW_CONTROL];
        let mut proto = RemoteProtocolState::new();
        for message in flow_control_messages() {
            let shared = backend.sess_id.to_string();
            assert_eq!(guest_decision(&message, &shared), GuestDecision::Deny);
            let replies = dispatch(&mut backend, &mut proto, "guest", Some(&shared), message);
            assert!(matches!(
                replies.as_slice(),
                [(_, RemoteMessage::Error { code, .. })] if code == error_codes::READ_ONLY
            ));
        }
        assert!(backend.flow_calls.borrow().is_empty());
    }

    #[test]
    fn a_host_without_flow_control_refuses_each_message() {
        let mut backend = FakeBackend::new();
        backend.capabilities = vec![capabilities::FLOW];
        let mut proto = RemoteProtocolState::new();
        for message in flow_control_messages() {
            let replies = dispatch(&mut backend, &mut proto, "phone", None, message);
            let [(_, reply)] = replies.as_slice() else {
                panic!("one reply: {replies:?}");
            };
            let error = match reply {
                RemoteMessage::FlowStarted { ok, error, .. }
                | RemoteMessage::FlowControlAck { ok, error, .. } => {
                    assert!(!ok);
                    error
                }
                RemoteMessage::FlowNodeDetails(details) => &details.error,
                RemoteMessage::FlowDiff { error, .. } => error,
                other => panic!("{other:?}"),
            };
            assert_eq!(error.as_deref(), Some(flow_errors::UNSUPPORTED));
        }
        assert!(backend.flow_calls.borrow().is_empty());
    }

    #[test]
    fn flow_control_reaches_the_host_and_a_repeated_start_runs_once() {
        let mut backend = FakeBackend::new();
        backend.capabilities = vec![capabilities::FLOW_CONTROL];
        let mut proto = RemoteProtocolState::new();
        let [start, control, node, diff] = flow_control_messages();
        for _ in 0..2 {
            let replies = dispatch(&mut backend, &mut proto, "phone", None, start.clone());
            assert!(matches!(
                replies.as_slice(),
                [(_, RemoteMessage::FlowStarted { ok: true, run_id: Some(run), .. })] if run == "run-1"
            ));
        }
        let ack = dispatch(&mut backend, &mut proto, "phone", None, control);
        assert!(matches!(
            ack.as_slice(),
            [(_, RemoteMessage::FlowControlAck { ok: true, .. })]
        ));
        let details = dispatch(&mut backend, &mut proto, "phone", None, node);
        assert!(matches!(
            details.as_slice(),
            [(_, RemoteMessage::FlowNodeDetails(details))]
                if details.error.as_deref() == Some(flow_errors::RUN_NOT_FOUND)
        ));
        // The patch comes later from the host.
        assert!(dispatch(&mut backend, &mut proto, "phone", None, diff).is_empty());
        assert_eq!(
            *backend.flow_calls.borrow(),
            ["start do it", "Stop run", "node run", "diff run"]
        );
    }
}

#[cfg(test)]
mod activity_guest_tests {
    use super::*;

    #[test]
    fn guests_never_read_the_activity() {
        let message = RemoteMessage::GetActivityMetrics {
            project: None,
            metric: String::new(),
            days: 14,
        };
        assert_eq!(guest_decision(&message, "shared"), GuestDecision::Deny);
    }
}
