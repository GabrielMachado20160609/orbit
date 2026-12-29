//! Versioned application-layer protocol for Orbit Remote (mobile ↔ desktop).
//!
//! All [`RemoteMessage`] payloads are serialized as JSON tagged by `"type"`
//! (`snake_case`) and carried inside end-to-end encrypted envelopes by the
//! relay transport. The relay server never parses or inspects these messages.
//!
//! # Backpressure model
//!
//! Terminal streaming uses an explicit credit window per `(device, session)`:
//! 1. The mobile client sends [`RemoteMessage::Subscribe`] with a `window` size
//!    (maximum number of unacknowledged [`RemoteMessage::TerminalOutput`] chunks
//!    permitted in flight).
//! 2. The desktop creates a [`CreditWindow`] for that subscription and assigns
//!    monotonically increasing sequence numbers (`1, 2, 3, ...`) to outgoing
//!    chunks. While `in_flight < window`, chunks may be transmitted immediately;
//!    otherwise they are buffered in the window queue.
//! 3. As the mobile client consumes chunks, it replies with [`RemoteMessage::Ack`]
//!    carrying the highest contiguous `seq` processed. Calling
//!    [`CreditWindow::on_ack`] advances `last_acked_seq` (ignoring stale or
//!    out-of-range acks) and drains newly eligible chunks up to the window limit.

use crate::i18n::{tr, trf};
use crate::vault_links::VaultAccess;
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::activity_metrics::{ActivityStore, DailyRange, Metric, ProjectKey, Query, Series};
use crate::agent_hooks::{AskKind, AskQuestion};
use crate::flow::{keep_within, FlowView, SessionMetrics, MAX_FLOW_STATE_BYTES};
use crate::orchestrator_history::{OrchestratorRunRecord, RunOutcome, SubtaskRecord};
use crate::orchestrator_run::SubtaskState;
use crate::{AgentStateMachine, AgentStatus, SessionKind, WaitReason};

/// Current Orbit Remote application protocol version.
///
/// Version 2 adds optional capabilities on `Hello`, `Resize`, `OpenShell`,
/// `SessionOpened`, `CloseSession`, `CreateWorkspace`, `AccessLog`, and
/// `StartAgent.skip_permissions`. Version 1 peers stay compatible because all
/// new fields use `serde(default)` and unknown variants are optional.
pub const PROTOCOL_VERSION: u32 = 2;

/// Minimum/maximum terminal dimensions accepted by [`RemoteMessage::Resize`].
pub const MIN_REMOTE_COLS: u16 = 20;
pub const MAX_REMOTE_COLS: u16 = 500;
pub const MIN_REMOTE_ROWS: u16 = 5;
pub const MAX_REMOTE_ROWS: u16 = 200;

/// Capability flags advertised in [`RemoteMessage::Hello::capabilities`].
pub mod capabilities {
    /// Host is a headless `orbit-server` instance.
    pub const SERVER: &str = "server";
    /// Host accepts [`super::RemoteMessage::Resize`] from clients.
    pub const RESIZE: &str = "resize";
    /// Host gives a session its own size back on [`super::RemoteMessage::ReleaseSize`].
    pub const RELEASE_SIZE: &str = "release_size";
    /// Host accepts [`super::RemoteMessage::OpenShell`].
    pub const OPEN_SHELL: &str = "open_shell";
    /// Host accepts [`super::RemoteMessage::CloseSession`].
    pub const CLOSE_SESSION: &str = "close_session";
    /// Host accepts [`super::RemoteMessage::CreateWorkspace`].
    pub const CREATE_WORKSPACE: &str = "create_workspace";
    /// Host supports choosing agent permission mode (`skip_permissions`).
    pub const AGENT_PERMISSIONS: &str = "agent_permissions";
    /// Host supports reading remote access logs (`AccessLog`).
    pub const ACCESS_LOG: &str = "access_log";
    /// Host supports remote file explorer (`ListDir` / `ReadFile`).
    pub const FILES: &str = "files";
    /// Host supports remote Git operations (`Git*`).
    pub const GIT: &str = "git";
    /// Host supports remote Obsidian notes (`ListNotes` / `ReadNote` / `SaveNote`).
    pub const NOTES: &str = "notes";
    /// Client shows agent requests in full ([`super::RemoteAsk`]) and follows
    /// [`super::RemoteMessage::ApprovalResolved`]. Sent by the client in its `Hello`; older
    /// phone apps only show the first line of a command, so they get no requests to approve.
    pub const APPROVALS: &str = "approvals";
    /// Host saves files sent by the client ([`super::RemoteMessage::UploadChunk`]).
    pub const UPLOADS: &str = "uploads";
    /// Host sends notifications to the phone's push service by itself
    /// ([`super::RemoteMessage::SetPush`]).
    pub const PUSH: &str = "push";
    /// Host has a queue of requests for its agents ([`super::RemoteMessage::WatchQueue`]).
    pub const QUEUE: &str = "queue";
    /// Host lists the worktrees of a project with their pull requests
    /// ([`super::RemoteMessage::ListWorktrees`]).
    pub const WORKTREES: &str = "worktrees";
    /// Host lists, creates, edits and deletes the skills, agents and instructions of a project
    /// and of its user ([`super::RemoteMessage::ListLibrary`]).
    pub const LIBRARY: &str = "library";
    /// Host lists the past conversations of its agents and continues one
    /// ([`super::RemoteMessage::ListConversations`]).
    pub const CONVERSATIONS: &str = "conversations";
    /// Host says which models each agent takes and whether it can open one in its own worktree
    /// ([`super::RemoteMessage::ListAgentOptions`]).
    pub const AGENT_OPTIONS: &str = "agent_options";
    /// Host reads the conversation of an agent tab as messages
    /// ([`super::RemoteMessage::ReadChat`]).
    pub const CHAT: &str = "chat";
    /// Host sends one view of the runs, agents, queue and whatever needs the person
    /// ([`super::RemoteMessage::WatchFlow`]).
    pub const FLOW: &str = "flow";
    /// Host lets owner devices start Flow runs, approve their plan, stop them, rerun a step and
    /// read the details and diff of a step ([`super::RemoteMessage::FlowStart`]). A host without
    /// it refuses those messages. No message of this capability can skip agent permissions.
    pub const FLOW_CONTROL: &str = "flow_control";
    /// Host reports the context, prompt cache and cost of its agents
    /// ([`super::RemoteMessage::RequestSessionMetrics`]). A client that sends it in its `Hello`
    /// follows [`super::RemoteMessage::SessionMetrics`] while it watches the flow; the others get
    /// a whole [`super::RemoteMessage::FlowState`] instead.
    pub const SESSION_METRICS: &str = "session_metrics";
    /// Host answers [`super::RemoteMessage::CheckSelfUpdate`] and
    /// [`super::RemoteMessage::StartSelfUpdate`]. Sent even when this installation cannot update
    /// itself, so that the client can say why; absent when the owner of the host opted out.
    pub const REMOTE_UPDATE: &str = "remote_update";
    /// Host records activity and answers [`super::RemoteMessage::GetActivityMetrics`].
    pub const ACTIVITY_METRICS: &str = "activity_metrics";
}

/// Codes in the `error` field of the [`capabilities::FLOW_CONTROL`] replies.
pub mod flow_errors {
    /// The host does not advertise [`super::capabilities::FLOW_CONTROL`].
    pub const UNSUPPORTED: &str = "FLOW_CONTROL_UNSUPPORTED";
    /// No project has the requested id. The project on screen is never used instead.
    pub const WORKSPACE_NOT_FOUND: &str = "WORKSPACE_NOT_FOUND";
    pub const EMPTY_TASK: &str = "EMPTY_TASK";
    pub const TASK_TOO_LONG: &str = "TASK_TOO_LONG";
    pub const UNKNOWN_MODE: &str = "UNKNOWN_MODE";
    pub const UNKNOWN_AGENT: &str = "UNKNOWN_AGENT";
    /// The agent is known, but it is not installed on the host, or no agent is.
    pub const AGENT_UNAVAILABLE: &str = "AGENT_UNAVAILABLE";
    /// A budget limit of zero.
    pub const INVALID_BUDGET: &str = "INVALID_BUDGET";
    /// Another run is active; finish or stop it first.
    pub const BUSY: &str = "ORCHESTRATOR_BUSY";
    pub const RUN_NOT_FOUND: &str = "RUN_NOT_FOUND";
    pub const NODE_NOT_FOUND: &str = "NODE_NOT_FOUND";
    pub const NOT_AWAITING_APPROVAL: &str = "NOT_AWAITING_APPROVAL";
    pub const NOT_RUNNING: &str = "NOT_RUNNING";
    /// The step did not finish, a dependency did not succeed or the budget is used up.
    pub const CANNOT_RERUN: &str = "CANNOT_RERUN";
    /// The run skips agent permissions, so only the computer may move it forward.
    pub const SKIPS_PERMISSIONS: &str = "SKIPS_PERMISSIONS";
    /// An action sent by a newer client.
    pub const UNKNOWN_ACTION: &str = "UNKNOWN_ACTION";
    /// The step has no commit and no uncommitted change to show.
    pub const NO_DIFF: &str = "NO_DIFF";
    pub const DIFF_FAILED: &str = "DIFF_FAILED";
}

/// What [`RemoteMessage::FlowControl`] does to a run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowControlAction {
    /// Run the plan that waits for review.
    ApprovePlan,
    /// Stop the active run. A plan still in review is discarded.
    Stop,
    /// Run one finished step again, and what was skipped because of it.
    Rerun,
    /// Sent by a newer client.
    #[default]
    #[serde(other)]
    Unknown,
}

/// One step of a run ([`RemoteMessage::FlowNodeDetails`]). A refused request has an empty
/// `status` and one of [`flow_errors`] in `error`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowNodeDetails {
    #[serde(default)]
    pub request_id: String,
    #[serde(default)]
    pub run_id: String,
    #[serde(default)]
    pub node_id: String,
    #[serde(default)]
    pub title: String,
    /// Same values as [`crate::flow::FlowNodeState`].
    #[serde(default)]
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<FlowNodeFileStat>,
    /// `"passed: ..."` or `"failed: ..."`, as the step reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests: Option<String>,
    /// End of what the step printed, with secrets masked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub truncated: bool,
}

/// One file changed by a step, as in [`RemoteMessage::FlowNodeDetails`].
pub type FlowNodeFileStat = crate::orchestrator_outcome::FileStat;

/// Default credit window when subscribing to a terminal session if the caller
/// does not specify a custom value.
pub const DEFAULT_TERMINAL_WINDOW: u32 = 32;

/// Well-known application error codes used in [`RemoteMessage::Error`].
pub mod error_codes {
    pub const UNSUPPORTED_VERSION: &str = "unsupported_version";
    pub const SESSION_NOT_FOUND: &str = "session_not_found";
    pub const WORKSPACE_NOT_FOUND: &str = "workspace_not_found";
    pub const APPROVAL_NOT_FOUND: &str = "approval_not_found";
    pub const INVALID_PAYLOAD: &str = "invalid_payload";
    /// The file of an `InputWithFiles` did not arrive whole or was already forgotten.
    pub const UPLOAD_NOT_FOUND: &str = "upload_not_found";
    pub const INTERNAL_ERROR: &str = "internal_error";
    /// The device joined by a share link: it only reads one tab.
    pub const READ_ONLY: &str = "read_only";
    /// The note changed after the client read it, so it was not saved.
    pub const NOTE_CHANGED: &str = "note_changed";
    /// The host does not offer the model asked for in [`super::RemoteMessage::StartAgent`].
    pub const MODEL_UNAVAILABLE: &str = "model_unavailable";
    /// The worktree of [`super::RemoteMessage::StartAgent`] was not created, so no agent opened.
    /// The message says what Git answered.
    pub const WORKTREE_FAILED: &str = "worktree_failed";
    /// The owner of the host turned off updates asked for by paired devices.
    pub const REMOTE_UPDATE_DISABLED: &str = "remote_update_disabled";
}

/// Why a host cannot update itself ([`SelfUpdatePhase::Unsupported`]).
pub mod self_update_reasons {
    /// Installed by winget, which has to do the update.
    pub const WINGET: &str = "winget";
    /// Installed by the package manager of the system.
    pub const SYSTEM_PACKAGE: &str = "system_package";
    /// Runs in a container: the image has to be deployed again.
    pub const CONTAINER: &str = "container";
    /// The folder of the program does not accept writes.
    pub const READ_ONLY: &str = "read_only";
    /// No published file replaces this build.
    pub const PLATFORM: &str = "platform";
}

/// Why a [`RemoteMessage::QueueAdd`] was refused.
pub mod queue_errors {
    /// The project is not open on the computer anymore.
    pub const WORKSPACE: &str = "workspace";
    /// The chosen tab was closed or has no agent.
    pub const TARGET: &str = "target";
    /// The text is empty.
    pub const EMPTY: &str = "empty";
    /// This host has no queue.
    pub const UNSUPPORTED: &str = "unsupported";
}

/// Why a conversation was not continued ([`RemoteMessage::ConversationRefused`]).
pub mod conversation_errors {
    /// The conversation is not there anymore.
    pub const GONE: &str = "gone";
    /// The folder where it ran is not there anymore.
    pub const FOLDER: &str = "folder";
    /// Its agent is not installed on the host.
    pub const AGENT: &str = "agent";
    /// The project is not open on the host anymore.
    pub const WORKSPACE: &str = "workspace";
    /// The host already has as many sessions as it accepts.
    pub const LIMIT: &str = "limit";
    /// The agent did not start.
    pub const START: &str = "start";
}

/// Why the host did not do what a library message asked ([`RemoteMessage::LibraryDone`]).
pub mod library_errors {
    /// The item is not there anymore, or is not the one the client saw.
    pub const GONE: &str = "gone";
    /// The file changed after the client read it.
    pub const CHANGED: &str = "changed";
    /// Another item already has this name.
    pub const EXISTS: &str = "exists";
    /// No agent would accept this name.
    pub const NAME: &str = "name";
    /// Skills and agents need a description.
    pub const DESCRIPTION: &str = "description";
    /// It leads out of the project, or out of the user's folder.
    pub const OUTSIDE: &str = "outside";
    /// Open on the computer with unsaved changes.
    pub const UNSAVED: &str = "unsaved";
    /// Too large to edit from a client.
    pub const SIZE: &str = "size";
    /// Not a text file.
    pub const BINARY: &str = "binary";
    /// The trash refused it, so nothing was deleted.
    pub const TRASH: &str = "trash";
    /// The file could not be read or written.
    pub const DISK: &str = "disk";
}

/// Reasons carried by [`RemoteMessage::UploadFailed`].
pub mod upload_errors {
    /// Empty, or over the host's limit.
    pub const SIZE: &str = "size";
    /// Too many files on the way at once.
    pub const BUSY: &str = "busy";
    /// The host could not write the file.
    pub const DISK: &str = "disk";
    /// The pieces do not add up.
    pub const INVALID: &str = "invalid";
}

/// Kind of terminal session exposed over Orbit Remote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteSessionKind {
    Shell,
    Agent,
}

impl From<SessionKind> for RemoteSessionKind {
    fn from(value: SessionKind) -> Self {
        match value {
            SessionKind::Shell => Self::Shell,
            SessionKind::Agent => Self::Agent,
        }
    }
}

/// Lifecycle state of a remote session / AI agent.
///
/// Decoding is tolerant: a value this version does not know (from a newer host) reads as
/// [`RemoteAgentStatus::Idle`], so it never fails the whole message that carries it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAgentStatus {
    #[default]
    Idle,
    Running,
    AwaitingInput,
    AwaitingApproval,
    Done,
    Error,
}

impl<'de> Deserialize<'de> for RemoteAgentStatus {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match String::deserialize(deserializer)?.as_str() {
            "running" => Self::Running,
            "awaiting_input" => Self::AwaitingInput,
            "awaiting_approval" => Self::AwaitingApproval,
            "done" => Self::Done,
            "error" => Self::Error,
            // "idle" and anything added by a newer version.
            _ => Self::Idle,
        })
    }
}

impl From<AgentStatus> for RemoteAgentStatus {
    fn from(value: AgentStatus) -> Self {
        match value {
            AgentStatus::Idle => Self::Idle,
            AgentStatus::Running => Self::Running,
            AgentStatus::WaitingInput => Self::AwaitingInput,
            AgentStatus::Exited => Self::Done,
        }
    }
}

impl From<&AgentStateMachine> for RemoteAgentStatus {
    fn from(value: &AgentStateMachine) -> Self {
        match value.wait_reason() {
            WaitReason::Permission | WaitReason::Plan => Self::AwaitingApproval,
            _ => value.status().into(),
        }
    }
}

/// Summary of a single session belonging to a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSessionSummary {
    pub id: String,
    pub title: String,
    pub kind: RemoteSessionKind,
    pub status: RemoteAgentStatus,
    /// See `finished` in [`RemoteMessage::AgentStatus`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub finished: bool,
}

/// Summary of a desktop workspace and its sessions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteWorkspaceSummary {
    pub id: String,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub sessions: Vec<RemoteSessionSummary>,
    /// Hidden from the project list on the computer. Omitted when `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

/// State of one Orchestrator subtask as seen by the mobile client.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteSubtaskState {
    Pending,
    Running,
    Done,
    Failed,
    Skipped,
}

impl From<SubtaskState> for RemoteSubtaskState {
    fn from(value: SubtaskState) -> Self {
        match value {
            SubtaskState::Pending => Self::Pending,
            SubtaskState::Running => Self::Running,
            SubtaskState::Done => Self::Done,
            // Released phone clients do not know a separate state.
            SubtaskState::Failed | SubtaskState::Attention => Self::Failed,
            SubtaskState::Skipped => Self::Skipped,
        }
    }
}

/// One node of an Orchestrator run graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSubtask {
    pub id: String,
    pub title: String,
    /// Model tier id (`light`, `standard`, `heavy`).
    pub tier: String,
    pub state: RemoteSubtaskState,
    #[serde(default)]
    pub depends_on: Vec<String>,
}

impl From<&SubtaskRecord> for RemoteSubtask {
    fn from(value: &SubtaskRecord) -> Self {
        Self {
            id: value.id.clone(),
            title: value.title.clone(),
            tier: value.tier.to_id(),
            state: value.state.into(),
            depends_on: value.depends_on.clone(),
        }
    }
}

/// Summary of a persisted Orchestrator run (history entry).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteOrchestratorRun {
    pub id: String,
    pub task: String,
    pub provider: String,
    /// RFC 3339.
    pub started_at: String,
    #[serde(default)]
    pub finished_at: Option<String>,
    #[serde(default)]
    pub stopped: bool,
    /// Overall outcome: `ok`, `failed` or `stopped`.
    pub status: String,
    #[serde(default)]
    pub subtasks: Vec<RemoteSubtask>,
}

/// Wire id for a [`RunOutcome`].
pub fn run_outcome_id(outcome: RunOutcome) -> &'static str {
    match outcome {
        RunOutcome::Ok => "ok",
        RunOutcome::Failed => "failed",
        RunOutcome::Stopped => "stopped",
    }
}

impl From<&OrchestratorRunRecord> for RemoteOrchestratorRun {
    fn from(value: &OrchestratorRunRecord) -> Self {
        Self {
            id: value.id.clone(),
            task: value.task.clone(),
            provider: value.provider.clone(),
            started_at: value.started_at.clone(),
            finished_at: value.finished_at.clone(),
            stopped: value.stopped,
            status: run_outcome_id(value.outcome()).to_string(),
            subtasks: value.subtasks.iter().map(RemoteSubtask::from).collect(),
        }
    }
}

/// Push subscription of the phone, with the VAPID key the phone itself created. Whoever has it can
/// send notices to it: it only travels encrypted and stays in the host's private file.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemotePushTarget {
    pub endpoint: String,
    /// Browser P-256 public key, base64url.
    pub p256dh: String,
    /// Browser secret, base64url.
    pub auth: String,
    /// P-256 private scalar of the VAPID key, base64url.
    pub vapid_key: String,
}

impl std::fmt::Debug for RemotePushTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RemotePushTarget(..)")
    }
}

/// A request in the agents' queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteQueueTask {
    pub id: u64,
    pub workspace_id: String,
    pub text: String,
    /// The text was cut to fit one relay frame.
    #[serde(default, skip_serializing_if = "is_false")]
    pub truncated: bool,
    /// Tab the person picked; `None` is the first free agent of the project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// `"waiting"`, `"running"`, `"done"` or, on an Orbit Server, `"stopped"`: the agent stopped
    /// halfway and nobody was watching. It does not go out again. Clients skip unknown states.
    pub state: String,
    /// Tab the request went to, when it is running or done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
}

/// An open agent that can take requests from the queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteQueueAgent {
    pub session_id: String,
    pub workspace_id: String,
    pub title: String,
    /// Why it can't take a request right now: `"working"`, `"asking"` (waits for the person),
    /// `"draft"` (text typed and not sent) or `"limit"` (the account reached its usage limit).
    /// Clients read an unknown value as `"working"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<String>,
    /// With `"limit"`, when the limit resets, in seconds since the Unix epoch, if it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold_until: Option<i64>,
}

/// A worktree of a project in [`RemoteMessage::WorktreesResult`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteWorktree {
    pub path: String,
    /// `None` with a detached HEAD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The project's own folder, listed when its branch has a pull request.
    #[serde(default, skip_serializing_if = "is_false")]
    pub main: bool,
    /// Commits that are not in the main branch.
    #[serde(default)]
    pub ahead: usize,
    /// Files changed and not committed.
    #[serde(default)]
    pub dirty: usize,
    /// The folder is gone or git could not read it: the numbers above mean nothing.
    #[serde(default, skip_serializing_if = "is_false")]
    pub unreadable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<RemotePr>,
    /// Agent open in this worktree. It may be in another project of the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<RemoteWorktreeAgent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteWorktreeAgent {
    pub session_id: String,
    pub workspace_id: String,
    pub title: String,
}

/// Pull request of a branch and the tests of its last commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemotePr {
    pub number: u64,
    pub title: String,
    pub url: String,
    /// `"open"`, `"merged"` or `"closed"`.
    pub state: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub draft: bool,
    pub head: String,
    #[serde(default)]
    pub passed: usize,
    #[serde(default)]
    pub running: usize,
    #[serde(default)]
    pub failed: usize,
    /// Names of the first [`MAX_REMOTE_FAILED_NAMES`] that failed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_names: Vec<String>,
}

impl From<&crate::github_cli::BranchPr> for RemotePr {
    fn from(pr: &crate::github_cli::BranchPr) -> Self {
        use crate::github_cli::PrState;
        let short = |text: &str, max: usize| -> String {
            text.chars().filter(|c| !c.is_control()).take(max).collect()
        };
        let failed = &pr.checks.failed;
        Self {
            number: pr.number,
            title: short(&pr.title, 200),
            url: pr.url.clone(),
            state: match pr.state {
                PrState::Open => "open",
                PrState::Merged => "merged",
                PrState::Closed => "closed",
            }
            .to_string(),
            draft: pr.draft,
            head: pr.head.clone(),
            passed: pr.checks.passed,
            running: pr.checks.running,
            failed: failed.len(),
            failed_names: failed
                .iter()
                .take(MAX_REMOTE_FAILED_NAMES)
                .map(|name| short(name, 80))
                .collect(),
        }
    }
}

/// What the agent wants, in full, in a [`RemoteMessage::ApprovalRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteAsk {
    pub kind: AskKind,
    /// Tab name.
    pub tab: String,
    /// "wants to run a command", "asked a question".
    pub wants: String,
    /// Command, file or question, in one line.
    pub subject: String,
    /// Whole command, changed snippet or plan.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// `detail` does not carry the whole request: the device asks to open the tab instead of
    /// allowing it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub cut: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<AskQuestion>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

/// A message or a group of actions in [`RemoteMessage::Chat`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RemoteChatItem {
    User {
        text: String,
        /// Only the beginning of the text.
        #[serde(default, skip_serializing_if = "is_false")]
        cut: bool,
    },
    Agent {
        /// Markdown.
        text: String,
        #[serde(default, skip_serializing_if = "is_false")]
        cut: bool,
    },
    /// What the agent did between two messages.
    Actions {
        actions: Vec<RemoteChatAction>,
        /// How many more there were.
        #[serde(default, skip_serializing_if = "is_zero")]
        more: u32,
    },
}

/// One use of a tool, in [`RemoteChatItem::Actions`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteChatAction {
    /// `"read"`, `"edit"`, `"run"`, `"search"`, `"web"`, `"agent"` or `"tool"`.
    pub what: String,
    /// File name, command, pattern, address, task or tool, in one line.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subject: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub failed: bool,
}

/// A skill, agent, command, instruction file, MCP server or hook in [`RemoteMessage::Library`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteLibraryItem {
    /// Made by the host from where the item is. The client only sends it back: the host looks
    /// for the item again and never takes a path.
    pub id: String,
    /// `"skill"`, `"agent"`, `"command"`, `"instructions"`, `"mcp"` or `"hook"`.
    pub kind: String,
    /// `"project"` or `"user"`.
    pub scope: String,
    pub agents: Vec<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Where it is, to show on the screen.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// Other files of a skill, from its folder.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// `"broken_link"`, `"network_link"`, `"unreadable"`, `"invalid"`, `"no_name"` or
    /// `"no_description"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub shadowed: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub off: bool,
    /// The host sends its text with [`RemoteMessage::ReadLibraryItem`].
    #[serde(default, skip_serializing_if = "is_false")]
    pub opens: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub deletes: bool,
    /// A link out of the project: its text stays on the computer.
    #[serde(default, skip_serializing_if = "is_false")]
    pub outside: bool,
}

/// Where [`RemoteMessage::CreateLibraryItem`] can put a new item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteLibraryPlace {
    pub id: String,
    pub kind: String,
    pub scope: String,
    pub agents: Vec<String>,
    pub path: String,
    /// A file with a fixed name, such as `CLAUDE.md`: it takes no name.
    #[serde(default, skip_serializing_if = "is_false")]
    pub single: bool,
}

/// An installed agent and what it can start with, in [`RemoteMessage::AgentOptions`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteAgentChoice {
    /// `"claude"`, `"codex"`, `"agy"`, `"copilot"`, `"opencode"` or `"qwen"`.
    pub agent: String,
    /// Empty when its CLI does not take a model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
    /// Used when the client picks none, if the host knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
}

/// A past conversation of an agent in [`RemoteMessage::Conversations`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteConversation {
    /// Made by the host. The client only sends it back: the host looks for the conversation
    /// again and never takes a path or the id of the CLI.
    pub id: String,
    /// `"claude"`, `"codex"`, `"agy"`, `"copilot"`, `"opencode"` or `"qwen"`.
    pub agent: String,
    /// The name of the conversation, or its first request.
    pub title: String,
    /// Last request, when it is not the title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_prompt: Option<String>,
    /// Passage with the words of the search, when they are only in the text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
    /// Folder where it runs, to show on the screen.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Seconds since 1970.
    pub updated: i64,
    /// It is in a tab of the host, with the agent running.
    #[serde(default, skip_serializing_if = "is_false")]
    pub open: bool,
    /// Its folder is gone, so it can't continue.
    #[serde(default, skip_serializing_if = "is_false")]
    pub missing: bool,
}

/// Parses `major.minor.patch`, with an optional leading `v`. Pre-release and
/// build suffixes (`-rc.1`, `+abc`) are ignored.
fn parse_version(version: &str) -> Option<[u64; 3]> {
    let version = version.trim();
    let version = version.strip_prefix(['v', 'V']).unwrap_or(version);
    let core = version.split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|part| {
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse::<u64>().ok())
            .flatten()
    });
    let parsed = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(parsed)
}

/// Whether `latest` is a higher `major.minor.patch` than `current`. Returns
/// `false` when either string is not a valid version.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    matches!(
        (parse_version(current), parse_version(latest)),
        (Some(current), Some(latest)) if latest > current
    )
}

/// Where the update of a host is, for [`RemoteMessage::SelfUpdate`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelfUpdateStatus {
    pub current_version: String,
    /// Version found or being installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_version: Option<String>,
    /// Agents that the restart would interrupt.
    #[serde(default)]
    pub active_agents: u32,
    /// Commands that the restart would interrupt.
    #[serde(default)]
    pub active_commands: u32,
    /// Files with changes that only the computer can save. They always block the update.
    #[serde(default)]
    pub unsaved_files: u32,
    pub phase: SelfUpdatePhase,
}

/// Step of a [`SelfUpdateStatus`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SelfUpdatePhase {
    Idle,
    Checking,
    /// A newer version was found and this device may start it.
    Available,
    Downloading {
        percent: u8,
    },
    Verifying,
    /// The connection is about to drop. The version in the next `Hello` tells how it went.
    Restarting,
    UpToDate,
    /// Active work or unsaved files; nothing was installed.
    Blocked,
    Unsupported {
        /// One of [`self_update_reasons`].
        reason: String,
        /// Command that updates this installation, for the person to run on the host.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
    },
    Failed {
        /// `offline`, `no_asset`, `signature`, `checksum`, `version_mismatch`, `disk`, `install`
        /// or `rolled_back`.
        code: String,
    },
    /// A step added by a newer host.
    #[serde(other)]
    Unknown,
}

/// Application-layer messages exchanged end-to-end encrypted between the
/// Orbit desktop app and paired mobile devices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RemoteMessage {
    /// Initial handshake greeting identifying protocol version, peer name, and
    /// optional host capabilities (v2+).
    Hello {
        version: u32,
        device_name: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        capabilities: Vec<String>,
        /// Orbit version of the host. Absent in older peers and in clients.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        app_version: Option<String>,
        /// Kind of host: `"desktop"` or `"server"`. Absent in older peers and in clients.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_kind: Option<String>,
    },
    /// Application-level liveness probe.
    Ping { nonce: u64 },
    /// Response to [`RemoteMessage::Ping`] echoing the same nonce.
    Pong { nonce: u64 },
    /// Request the current list of workspaces and sessions from the desktop.
    ListWorkspaces,
    /// Snapshot of desktop workspaces and their sessions.
    Workspaces {
        workspaces: Vec<RemoteWorkspaceSummary>,
    },
    /// Status transition notification for an agent/session.
    AgentStatus {
        session_id: String,
        status: RemoteAgentStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        /// Name of the tab, when it follows the conversation. Older phones ignore it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// The agent finished and is free, unlike one that waits for an answer: both are
        /// `awaiting_input`. Older phones ignore it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        finished: bool,
    },
    /// Subscribe to terminal output for a session with a credit window.
    Subscribe { session_id: String, window: u32 },
    /// Acknowledge receipt of terminal output up to `seq` (inclusive).
    Ack { session_id: String, seq: u64 },
    /// Chunk of terminal output governed by the subscription credit window.
    ///
    /// `data` carries UTF-8 text by default, or standard base64 when
    /// `is_base64` is `true` (for arbitrary binary/non-UTF-8 byte streams).
    TerminalOutput {
        session_id: String,
        seq: u64,
        data: String,
        #[serde(default, skip_serializing_if = "is_false")]
        is_base64: bool,
    },
    /// Raw terminal input sent from the mobile device to a session.
    Input { session_id: String, data: String },
    /// Request user approval on mobile for a sensitive agent action.
    ApprovalRequest {
        id: String,
        session_id: String,
        /// A line that is understandable on its own (old clients show only this).
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ask: Option<RemoteAsk>,
    },
    /// The request was answered elsewhere, or no longer applies.
    ApprovalResolved { id: String },
    /// Mobile user's decision for a pending [`RemoteMessage::ApprovalRequest`].
    ApprovalDecision {
        id: String,
        approve: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// Answers to the questions, in the order of the request.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        answers: Vec<String>,
    },
    /// Request the desktop/server to launch a new agent session in a workspace.
    /// An empty `prompt` opens the agent without typing anything into it.
    StartAgent {
        workspace_id: String,
        #[serde(default)]
        prompt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        skip_permissions: bool,
        /// One of [`RemoteAgentChoice::models`]; `None` leaves it to the host.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// Work in a new branch and folder. Only when [`RemoteMessage::AgentOptions`] offers it.
        #[serde(default, skip_serializing_if = "is_false")]
        isolate: bool,
    },
    /// Ask what an agent can start with in a workspace ([`capabilities::AGENT_OPTIONS`]).
    ListAgentOptions { workspace_id: String },
    /// Reply to [`RemoteMessage::ListAgentOptions`].
    AgentOptions {
        workspace_id: String,
        /// The installed ones; the first is used when the client names none.
        agents: Vec<RemoteAgentChoice>,
        /// Whether the project is in Git, so the agent can have a worktree. `None` on hosts that
        /// don't make them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worktree: Option<bool>,
    },
    /// Request the desktop to open a new shell tab in a workspace's folder.
    StartTerminal { workspace_id: String },
    /// Reply to [`RemoteMessage::StartAgent`] or [`RemoteMessage::StartTerminal`]:
    /// the new tab's session id, sent after an updated [`RemoteMessage::Workspaces`].
    SessionStarted { session_id: String },
    /// Request resizing a session PTY (v2, 20..=500 cols x 5..=200 rows).
    Resize {
        session_id: String,
        cols: u16,
        rows: u16,
    },
    /// The device that sent [`RemoteMessage::Resize`] no longer shows the session (capability
    /// `release_size`): it goes back to the size of the host, or of another device showing it.
    ReleaseSize { session_id: String },
    /// Request opening a new shell session in a workspace with an optional initial size (v2).
    OpenShell {
        workspace_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cols: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rows: Option<u16>,
    },
    /// Reply to [`RemoteMessage::OpenShell`] carrying the newly opened session id (v2).
    SessionOpened { session_id: String },
    /// Request closing an existing session on the server (v2, owner-only).
    CloseSession { session_id: String },
    /// Request registering a new workspace folder inside `allowed_roots` (v2, owner-only).
    CreateWorkspace { name: String, path: String },
    /// Request recent server access log entries (owner-only, no terminal contents).
    AccessLog {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    /// Recent server access log entries.
    AccessLogResult {
        #[serde(default)]
        entries: Vec<String>,
    },
    /// Where the host sends this phone's notifications; `None` turns them off.
    SetPush {
        #[serde(default)]
        target: Option<RemotePushTarget>,
    },
    /// Reply to [`RemoteMessage::SetPush`]: whether notifications are on for this phone.
    PushSet { active: bool },
    /// Asks the host to look for a newer version of itself. The answers are
    /// [`RemoteMessage::SelfUpdate`]. The version found is kept for this device for 10 minutes.
    CheckSelfUpdate,
    /// Installs the version found by this device's last [`RemoteMessage::CheckSelfUpdate`] and
    /// restarts the host. It carries no version or address: the host decides what to install.
    StartSelfUpdate {
        /// The person agreed to interrupt the agents and commands that are running.
        #[serde(default)]
        interrupt_sessions: bool,
    },
    /// Sent to the devices that checked or started an update, on every change.
    SelfUpdate { status: SelfUpdateStatus },
    /// Asks for the agents' queue: the host answers with [`RemoteMessage::QueueState`] and sends
    /// it again whenever something changes, until the client disconnects.
    WatchQueue,
    /// The whole queue, of every open project.
    QueueState {
        #[serde(default)]
        tasks: Vec<RemoteQueueTask>,
        /// `"asked"`, `"restored"` (Orbit was reopened) or `"interrupted"` (an agent stopped
        /// halfway); `None` while the queue is running.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pause: Option<String>,
        #[serde(default)]
        agents: Vec<RemoteQueueAgent>,
    },
    /// Puts a request at the end of the queue. The client picks `request_id` and repeats it when
    /// it sends the same request again, so a double tap or a dropped connection adds only one.
    QueueAdd {
        request_id: String,
        workspace_id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
    },
    /// Reply to [`RemoteMessage::QueueAdd`]; `error` is one of [`queue_errors`].
    QueueAdded {
        request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Takes a request that is still waiting out of the queue.
    QueueRemove { id: u64 },
    /// Pauses or resumes the queue.
    QueuePause { paused: bool },
    /// Asks for the flow: the host answers with [`RemoteMessage::FlowState`] and sends it again
    /// when something changes, at most once per second, until [`RemoteMessage::UnwatchFlow`] or
    /// until the client disconnects.
    WatchFlow,
    /// Stops what [`RemoteMessage::WatchFlow`] started.
    UnwatchFlow,
    /// Everything that is going on in the host. Replaces the previous one.
    FlowState {
        #[serde(default)]
        view: FlowView,
        /// Something was left out to fit one relay frame.
        #[serde(default, skip_serializing_if = "is_false")]
        truncated: bool,
    },
    /// Starts a Flow run in a project ([`capabilities::FLOW_CONTROL`]). The plan always waits
    /// for approval, and there is deliberately no way to skip agent permissions.
    FlowStart {
        /// Chosen by the client and echoed in the reply. A repeated id does not start twice.
        #[serde(default)]
        request_id: String,
        #[serde(default)]
        workspace_id: String,
        #[serde(default)]
        task: String,
        /// `"sequential"`, `"parallel"` or `"squad"`; absent uses the mode of the host.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<String>,
        /// Provider id of the planning agent; absent uses the one of the host.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
        /// Millionths of a US dollar.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_cost_micros: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_tokens: Option<u64>,
        /// Step attempts, reruns included.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_nodes: Option<u32>,
    },
    /// Reply to [`RemoteMessage::FlowStart`].
    FlowStarted {
        #[serde(default)]
        request_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
        #[serde(default)]
        ok: bool,
        /// One of [`flow_errors`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Approves, stops or reruns the run on the host ([`capabilities::FLOW_CONTROL`]).
    FlowControl {
        #[serde(default)]
        request_id: String,
        #[serde(default)]
        run_id: String,
        #[serde(default)]
        action: FlowControlAction,
        /// Step of [`FlowControlAction::Rerun`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        node_id: Option<String>,
    },
    /// Reply to [`RemoteMessage::FlowControl`].
    FlowControlAck {
        #[serde(default)]
        request_id: String,
        #[serde(default)]
        run_id: String,
        #[serde(default)]
        ok: bool,
        /// One of [`flow_errors`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Asks for one step of a current or past run ([`capabilities::FLOW_CONTROL`]).
    ReadFlowNode {
        #[serde(default)]
        request_id: String,
        #[serde(default)]
        run_id: String,
        #[serde(default)]
        node_id: String,
    },
    /// Reply to [`RemoteMessage::ReadFlowNode`], boxed because it is much larger than the rest.
    FlowNodeDetails(Box<FlowNodeDetails>),
    /// Asks for the patch of one step ([`capabilities::FLOW_CONTROL`]). The host finds it by the
    /// run and step ids alone: no path or git revision comes from the client.
    ReadFlowDiff {
        #[serde(default)]
        request_id: String,
        #[serde(default)]
        run_id: String,
        #[serde(default)]
        node_id: String,
    },
    /// Reply to [`RemoteMessage::ReadFlowDiff`].
    FlowDiff {
        #[serde(default)]
        request_id: String,
        #[serde(default)]
        run_id: String,
        #[serde(default)]
        node_id: String,
        /// Absent when the patch is of changes not committed yet.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commit: Option<String>,
        #[serde(default)]
        diff: String,
        #[serde(default, skip_serializing_if = "is_false")]
        truncated: bool,
        /// One of [`flow_errors`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Asks once for the metrics of the open agents ([`capabilities::SESSION_METRICS`]).
    RequestSessionMetrics,
    /// Metrics of the open agents: the reply to [`RemoteMessage::RequestSessionMetrics`], and
    /// what a client that watches the flow gets when nothing else changed. An agent that is not
    /// listed has none.
    SessionMetrics {
        #[serde(default)]
        sessions: Vec<SessionMetrics>,
        /// Some sessions were left out to fit one relay frame.
        #[serde(default, skip_serializing_if = "is_false")]
        truncated: bool,
    },
    /// One piece of a file going from the phone to the host. The host picks the folder and the
    /// final name; `name` is only a hint. A piece whose `offset` is not what the host has so
    /// far is ignored and answered with the current [`RemoteMessage::UploadProgress`], so an
    /// empty `data` asks where to resume after a dropped connection.
    UploadChunk {
        upload_id: String,
        name: String,
        /// Size of the whole file, in bytes.
        size: u64,
        offset: u64,
        /// Standard base64.
        #[serde(default)]
        data: String,
    },
    /// How much of a file the host has; `done` once it is saved.
    UploadProgress {
        upload_id: String,
        received: u64,
        #[serde(default, skip_serializing_if = "is_false")]
        done: bool,
    },
    /// The host gave up on a file. `code` is one of [`upload_errors`].
    UploadFailed { upload_id: String, code: String },
    /// Drop a file that was not used in a message yet.
    UploadCancel { upload_id: String },
    /// Type `text` and the paths of saved files into a session, as one paste and without Enter.
    InputWithFiles {
        session_id: String,
        #[serde(default)]
        text: String,
        uploads: Vec<String>,
    },
    /// Request recent Orchestrator runs (newest first). `limit` defaults to
    /// 20 on the desktop and is capped at 50.
    ListOrchestratorRuns {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    /// Snapshot of recent Orchestrator runs, newest first.
    OrchestratorRuns {
        #[serde(default)]
        runs: Vec<RemoteOrchestratorRun>,
    },
    /// Request a directory listing inside a workspace (path relative to workspace root).
    ListDir {
        workspace_id: String,
        #[serde(default)]
        path: String,
    },
    /// Directory listing inside a workspace.
    DirListing {
        workspace_id: String,
        path: String,
        entries: Vec<RemoteDirEntry>,
        #[serde(default, skip_serializing_if = "is_false")]
        truncated: bool,
    },
    /// Request the text content of a file inside a workspace (path relative to workspace root).
    ReadFile { workspace_id: String, path: String },
    /// Content of a file inside a workspace (truncated to `MAX_REMOTE_FILE_BYTES`).
    FileContent {
        workspace_id: String,
        path: String,
        content: String,
        size: u64,
        #[serde(default, skip_serializing_if = "is_false")]
        truncated: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        binary: bool,
    },
    /// Request git status (branch, ahead/behind, staged/unstaged/untracked/conflicted) for a workspace.
    GitStatus { workspace_id: String },
    /// Git status snapshot for a workspace.
    GitStatusResult {
        workspace_id: String,
        is_repo: bool,
        /// Folder the paths start from; it is not always the project's folder.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        root: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        upstream: Option<String>,
        #[serde(default)]
        ahead: u32,
        #[serde(default)]
        behind: u32,
        #[serde(default)]
        staged: Vec<RemoteGitChange>,
        #[serde(default)]
        unstaged: Vec<RemoteGitChange>,
        #[serde(default)]
        untracked: Vec<RemoteGitChange>,
        #[serde(default)]
        conflicted: Vec<RemoteGitChange>,
        #[serde(default, skip_serializing_if = "is_false")]
        truncated: bool,
    },
    /// Request unified diff for a working-tree file or a commit file.
    GitDiff {
        workspace_id: String,
        path: String,
        /// `"staged"`, `"unstaged"`, `"untracked"`, or `"commit"`.
        #[serde(default)]
        side: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        orig_path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commit_oid: Option<String>,
    },
    /// Unified diff lines for one file.
    GitDiffResult {
        workspace_id: String,
        path: String,
        side: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commit_oid: Option<String>,
        lines: Vec<RemoteDiffLine>,
        #[serde(default)]
        additions: u32,
        #[serde(default)]
        deletions: u32,
        #[serde(default, skip_serializing_if = "is_false")]
        truncated: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        binary: bool,
    },
    /// Request git history log with branch graph layout.
    GitLog {
        workspace_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    /// Git history commits with precomputed graph lanes and edges.
    GitLogResult {
        workspace_id: String,
        commits: Vec<RemoteGitCommit>,
        #[serde(default)]
        max_lanes: usize,
    },
    /// Request details and changed files of a specific commit.
    GitCommitFiles { workspace_id: String, oid: String },
    /// Details and changed files of a specific commit.
    GitCommitFilesResult {
        workspace_id: String,
        oid: String,
        subject: String,
        #[serde(default)]
        body: String,
        author: String,
        time: i64,
        files: Vec<RemoteGitChange>,
    },
    /// Stage or unstage one file (or all files when `path` is `None`).
    GitStage {
        workspace_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        stage: bool,
    },
    /// Create a git commit from staged changes.
    GitCommit {
        workspace_id: String,
        message: String,
        #[serde(default, skip_serializing_if = "is_false")]
        force_with_secrets: bool,
    },
    /// Run a remote sync operation (`"fetch"`, `"pull"`, or `"push"`).
    GitSync { workspace_id: String, op: String },
    /// Request the worktrees of a project, with the pull request and the tests of each one
    /// ([`capabilities::WORKTREES`]).
    ListWorktrees { workspace_id: String },
    WorktreesResult {
        workspace_id: String,
        /// Main branch, without the remote's name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
        worktrees: Vec<RemoteWorktree>,
        /// Why there are no pull requests: `"cli"` (the GitHub CLI is missing or signed out) or
        /// `"remote"` (the repository is not on GitHub).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        no_prs: Option<String>,
        /// What git said when it could not list them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Request the skills, agents and instructions of a project and of the host's user
    /// ([`capabilities::LIBRARY`]).
    ListLibrary { workspace_id: String },
    /// What there is, and where a new item can go.
    Library {
        workspace_id: String,
        items: Vec<RemoteLibraryItem>,
        places: Vec<RemoteLibraryPlace>,
        /// Settings files with an error, without what the error says: it would quote them.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        unreadable: Vec<String>,
        /// There are more items than fit one message.
        #[serde(default, skip_serializing_if = "is_false")]
        truncated: bool,
    },
    /// Request the text of an item, or of one of its other files.
    ReadLibraryItem {
        workspace_id: String,
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
    },
    /// Reply to [`RemoteMessage::ReadLibraryItem`].
    LibraryText {
        workspace_id: String,
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
        content: String,
        /// Goes back in [`RemoteMessage::SaveLibraryItem`]. Empty when the text was cut, and
        /// then it can't be saved.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        revision: String,
    },
    /// Write the text of an item, if the file is still the one that was read.
    SaveLibraryItem {
        workspace_id: String,
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
        content: String,
        revision: String,
    },
    /// Create an item. It never writes over what is already there.
    CreateLibraryItem {
        workspace_id: String,
        /// [`RemoteLibraryPlace::id`].
        place: String,
        #[serde(default)]
        name: String,
        #[serde(default)]
        description: String,
    },
    /// Move an item to the trash; of a link, only the link goes.
    DeleteLibraryItem { workspace_id: String, id: String },
    /// What became of a library message. A new [`RemoteMessage::Library`] follows.
    LibraryDone {
        workspace_id: String,
        /// `"read"`, `"save"`, `"create"` or `"delete"`.
        op: String,
        /// The item, which is a new one after `"create"`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        /// One of [`library_errors`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// What the system said, when it says something the client can't.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// Request the past conversations of the agents ([`capabilities::CONVERSATIONS`]).
    ListConversations {
        workspace_id: String,
        /// Words to look for in the titles, requests, folders and text.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        query: String,
        /// Every folder, instead of only the project's.
        #[serde(default, skip_serializing_if = "is_false")]
        everywhere: bool,
    },
    /// Reply to [`RemoteMessage::ListConversations`], newest first. Those found by their text
    /// come after the others.
    Conversations {
        workspace_id: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        query: String,
        #[serde(default, skip_serializing_if = "is_false")]
        everywhere: bool,
        items: Vec<RemoteConversation>,
        /// There are more than fit one message.
        #[serde(default, skip_serializing_if = "is_false")]
        truncated: bool,
        /// The host stopped before reading the text of all of them.
        #[serde(default, skip_serializing_if = "is_false")]
        partial: bool,
    },
    /// Request the conversation of the agent in a tab ([`capabilities::CHAT`]).
    ReadChat {
        session_id: String,
        /// The one of the last [`RemoteMessage::Chat`]: the same conversation is not sent again.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<String>,
    },
    /// Reply to [`RemoteMessage::ReadChat`]. No `revision` when the host does not know which
    /// conversation is in the tab, or nothing was said in it yet: the client shows the terminal.
    Chat {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<String>,
        /// Oldest first. Absent when nothing changed since the requested revision.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        items: Option<Vec<RemoteChatItem>>,
        /// There is more before the first item.
        #[serde(default, skip_serializing_if = "is_false")]
        earlier: bool,
    },
    /// Continue a conversation in a tab, or go to the tab where it already is. The reply is
    /// [`RemoteMessage::SessionStarted`] or [`RemoteMessage::ConversationRefused`].
    ResumeConversation {
        workspace_id: String,
        id: String,
        /// Only on hosts with [`capabilities::AGENT_PERMISSIONS`].
        #[serde(default, skip_serializing_if = "is_false")]
        skip_permissions: bool,
    },
    ConversationRefused {
        workspace_id: String,
        id: String,
        /// One of [`conversation_errors`].
        code: String,
    },
    /// Request branches, tags, and stashes for a workspace.
    GitRefs { workspace_id: String },
    /// Branches, tags, and stashes for a workspace.
    GitRefsResult {
        workspace_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head_branch: Option<String>,
        #[serde(default)]
        locals: Vec<RemoteBranchRef>,
        #[serde(default)]
        remotes: Vec<RemoteBranchRef>,
        #[serde(default)]
        tags: Vec<String>,
        #[serde(default)]
        stashes: Vec<RemoteStashEntry>,
    },
    /// Switch to a local or remote branch.
    GitCheckout {
        workspace_id: String,
        branch: String,
        #[serde(default, skip_serializing_if = "is_false")]
        is_remote: bool,
    },
    /// Result of a git mutation (`stage`, `commit`, `fetch`, `pull`, `push`, `checkout`).
    GitOpResult {
        workspace_id: String,
        op: String,
        ok: bool,
        message: String,
        #[serde(default, skip_serializing_if = "is_false")]
        secret_warning: bool,
    },
    /// Request notes from the workspace's linked Obsidian vaults (or global vaults).
    ListNotes { workspace_id: String },
    /// List of Markdown notes available for a workspace.
    NotesList {
        workspace_id: String,
        #[serde(default)]
        vault_name: String,
        #[serde(default)]
        notes: Vec<RemoteNoteSummary>,
    },
    /// Request the Markdown content of one note inside a vault.
    ReadNote {
        workspace_id: String,
        path: String,
        #[serde(default)]
        vault_index: usize,
    },
    /// Markdown content of a note.
    NoteContent {
        workspace_id: String,
        path: String,
        #[serde(default)]
        vault_index: usize,
        title: String,
        content: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tags: Vec<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        truncated: bool,
        /// Goes back in [`RemoteMessage::SaveNote`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<String>,
    },
    /// Save an existing note or create a new note inside the vault.
    SaveNote {
        workspace_id: String,
        path: String,
        content: String,
        #[serde(default)]
        vault_index: usize,
        #[serde(default, skip_serializing_if = "is_false")]
        create: bool,
        /// What the client read. If the note changed since, the host refuses to write over it
        /// ([`error_codes::NOTE_CHANGED`]). Older clients do not send it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<String>,
    },
    /// Confirmation after saving or creating a note.
    NoteSaved {
        workspace_id: String,
        path: String,
        #[serde(default)]
        vault_index: usize,
    },
    /// Request current live Orchestrator state and queued follow-up messages.
    GetOrchestratorState,
    /// Start a new Orchestrator run or enqueue a follow-up message if active.
    SendOrchestratorTask {
        workspace_id: String,
        message: String,
    },
    /// Current live Orchestrator state and queued messages.
    OrchestratorStateUpdate {
        active: bool,
        phase: String,
        #[serde(default)]
        task: String,
        #[serde(default)]
        queued: Vec<String>,
    },
    /// Asks for the activity insights ([`capabilities::ACTIVITY_METRICS`]). `metric` picks the
    /// heatmap value (`contributions`, `lines`, `tokens` or `cost`), `days` is 14 or 30 and
    /// `project` is an id of a previous reply.
    GetActivityMetrics {
        #[serde(default)]
        project: Option<String>,
        #[serde(default)]
        metric: String,
        #[serde(default)]
        days: u32,
    },
    /// Reply to [`RemoteMessage::GetActivityMetrics`], echoing `project` and `metric`.
    ActivityMetricsResult {
        /// The day of the host; clients use it instead of their own date.
        today: String,
        #[serde(default)]
        tracked_since: Option<String>,
        #[serde(default)]
        project: Option<String>,
        metric: String,
        heatmap: Box<RemoteActivityHeatmap>,
        daily: Box<RemoteActivitySeries>,
        monthly: Box<RemoteActivitySeries>,
        #[serde(default)]
        projects: Vec<RemoteActivityProject>,
    },
    /// Request agent quota & usage summary (Claude, Antigravity, recent sessions).
    GetAgentUsage,
    /// Agent quota & usage summary matching desktop "Custos e uso".
    AgentUsageResult {
        #[serde(default)]
        providers: Vec<RemoteProviderUsage>,
        #[serde(default)]
        today_cents: u64,
        #[serde(default)]
        week_cents: u64,
        #[serde(default)]
        month_cents: u64,
        #[serde(default)]
        total_sessions: usize,
        #[serde(default)]
        recent: Vec<RemoteUsageSession>,
    },
    /// Structured application-level error.
    Error { code: String, message: String },
}

/// One file or folder returned by [`RemoteMessage::DirListing`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteDirEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    #[serde(default)]
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_status: Option<String>,
}

/// Worktrees sent to a client.
pub const MAX_REMOTE_WORKTREES: usize = 60;
/// Names of failed tests sent for each pull request.
pub const MAX_REMOTE_FAILED_NAMES: usize = 10;
/// Requests of the queue sent to a client.
pub const MAX_REMOTE_QUEUE: usize = 200;
/// Maximum number of entries returned in a single [`RemoteMessage::DirListing`].
pub const MAX_REMOTE_DIR_ENTRIES: usize = 300;
/// Maximum number of bytes read for a single [`RemoteMessage::FileContent`].
pub const MAX_REMOTE_FILE_BYTES: usize = 256 * 1024;
/// Largest serialized message sent through the relay. Encrypted and in base64 it grows by a
/// third and still has to fit the relay's 256 KiB frame: the relay closes the connection of
/// whoever goes over it, which takes every paired device down at once.
pub const MAX_REMOTE_MESSAGE_BYTES: usize = 180 * 1024;
/// Part of [`MAX_REMOTE_MESSAGE_BYTES`] a file, note or diff may take; the rest is for the
/// other fields.
pub(crate) const MAX_REMOTE_TEXT_JSON: usize = 170 * 1024;
/// Parts of [`RemoteMessage::FlowNodeDetails`] when it does not fit one frame. Together they
/// stay under [`MAX_REMOTE_TEXT_JSON`].
const MAX_NODE_TITLE_JSON: usize = 2 * 1024;
const MAX_NODE_SUMMARY_JSON: usize = 16 * 1024;
const MAX_NODE_OUTPUT_JSON: usize = 90 * 1024;
const MAX_NODE_FILES_JSON: usize = 40 * 1024;
/// Longest diff line sent whole (a minified file is a single line).
const MAX_REMOTE_DIFF_LINE_JSON: usize = 8 * 1024;

/// Room for the fields around the content of a flow message: its type and `truncated`.
const FLOW_ENVELOPE_BYTES: usize = 64;

/// Bytes `value` takes as JSON; the maximum if it cannot be serialized.
pub(crate) fn json_len<T: Serialize>(value: &T) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |json| json.len())
}

/// Bytes `c` takes inside a JSON string.
fn json_char_len(c: char) -> usize {
    match c {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        c if c < ' ' => 6,
        c => c.len_utf8(),
    }
}

/// Cuts `text` so that it takes at most `max` bytes inside JSON. `true` when it was cut.
pub(crate) fn truncate_json_text(text: &mut String, max: usize) -> bool {
    let mut used = 0;
    for (at, c) in text.char_indices() {
        used += json_char_len(c);
        if used > max {
            text.truncate(at);
            return true;
        }
    }
    false
}

/// Cuts the start of `text` so that it takes at most `max` bytes inside JSON. `true` when it
/// was cut.
fn keep_json_tail(text: &mut String, max: usize) -> bool {
    let mut used = 0;
    for (at, c) in text.char_indices().rev() {
        used += json_char_len(c);
        if used > max {
            text.drain(..at + c.len_utf8());
            return true;
        }
    }
    false
}

/// Shrinks a file, note, diff, queue or flow that would not fit one relay frame, marking it `truncated`.
/// Anything else that is too large becomes an [`RemoteMessage::Error`].
pub fn fit_remote_message(mut message: RemoteMessage) -> RemoteMessage {
    let fits = |message: &RemoteMessage| json_len(message) <= MAX_REMOTE_MESSAGE_BYTES;
    if fits(&message) {
        return message;
    }
    match &mut message {
        RemoteMessage::FileContent {
            content, truncated, ..
        }
        | RemoteMessage::NoteContent {
            content, truncated, ..
        } => {
            *truncated |= truncate_json_text(content, MAX_REMOTE_TEXT_JSON);
        }
        RemoteMessage::GitDiffResult {
            lines, truncated, ..
        } => {
            let mut used = 0;
            let mut keep = 0;
            for line in lines.iter_mut() {
                *truncated |= truncate_json_text(&mut line.text, MAX_REMOTE_DIFF_LINE_JSON);
                // Kind, line numbers and punctuation take less than 80 bytes.
                used += 80 + line.text.chars().map(json_char_len).sum::<usize>();
                if used > MAX_REMOTE_TEXT_JSON {
                    break;
                }
                keep += 1;
            }
            *truncated |= keep < lines.len();
            lines.truncate(keep);
        }
        RemoteMessage::QueueState { tasks, .. } => {
            let share = MAX_REMOTE_TEXT_JSON / 2 / tasks.len().max(1);
            for task in tasks {
                task.truncated |= truncate_json_text(&mut task.text, share);
            }
        }
        RemoteMessage::FlowNodeDetails(details) => {
            let FlowNodeDetails {
                title,
                summary,
                files,
                tests,
                output,
                error,
                truncated,
                ..
            } = details.as_mut();
            *truncated |= truncate_json_text(title, MAX_NODE_TITLE_JSON);
            for (text, max) in [
                (summary, MAX_NODE_SUMMARY_JSON),
                (tests, MAX_NODE_TITLE_JSON),
                (error, MAX_NODE_SUMMARY_JSON),
            ] {
                if let Some(text) = text {
                    *truncated |= truncate_json_text(text, max);
                }
            }
            if let Some(text) = output {
                // The end of the output says how the step went.
                *truncated |= keep_json_tail(text, MAX_NODE_OUTPUT_JSON);
            }
            let all = files.len();
            keep_within(files, MAX_NODE_FILES_JSON);
            *truncated |= files.len() < all;
        }
        RemoteMessage::FlowDiff {
            diff, truncated, ..
        } => {
            *truncated |= truncate_json_text(diff, MAX_REMOTE_TEXT_JSON);
        }
        RemoteMessage::FlowState { view, truncated } => {
            let (fitted, cut) = view.fit_bytes(MAX_FLOW_STATE_BYTES - FLOW_ENVELOPE_BYTES);
            *view = fitted;
            *truncated |= cut;
        }
        RemoteMessage::SessionMetrics {
            sessions,
            truncated,
        } => {
            let all = sessions.len();
            keep_within(sessions, MAX_FLOW_STATE_BYTES - FLOW_ENVELOPE_BYTES);
            *truncated |= sessions.len() < all;
        }
        _ => {}
    }
    if fits(&message) {
        return message;
    }
    RemoteMessage::Error {
        code: error_codes::INTERNAL_ERROR.to_string(),
        message: tr("Resposta grande demais para o acesso remoto.").to_string(),
    }
}

/// Normalizes a relative workspace path to forward slashes, rejecting absolute
/// paths, `..` traversal, Windows drive prefixes, and NUL bytes.
pub fn sanitize_relative_path(rel: &str) -> Result<String, String> {
    let trimmed = rel.trim().replace('\\', "/");
    if trimmed.contains('\0') {
        return Err("Invalid path.".to_string());
    }
    if trimmed.starts_with('/')
        || (trimmed.len() >= 2
            && trimmed.as_bytes()[0].is_ascii_alphabetic()
            && trimmed.as_bytes()[1] == b':')
    {
        return Err("Absolute paths are not allowed.".to_string());
    }
    let clean = trimmed.trim_start_matches("./").trim_end_matches('/');
    if clean.is_empty() || clean == "." {
        return Ok(String::new());
    }
    let mut parts = Vec::new();
    for comp in Path::new(clean).components() {
        match comp {
            Component::Normal(s) => {
                let text = s
                    .to_str()
                    .ok_or_else(|| "Path contains invalid UTF-8.".to_string())?;
                if text.is_empty() {
                    continue;
                }
                parts.push(text);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err("Path escapes workspace root.".to_string());
            }
        }
    }
    Ok(parts.join("/"))
}

/// Resolves `rel` inside `root` after canonicalizing both paths, ensuring
/// symlinks cannot escape the workspace root.
pub fn resolve_workspace_path(root: &Path, rel: &str) -> Result<(String, PathBuf), String> {
    let clean = sanitize_relative_path(rel)?;
    let canon_root =
        std::fs::canonicalize(root).map_err(|_| "Workspace folder is unavailable.".to_string())?;
    let candidate = if clean.is_empty() {
        canon_root.clone()
    } else {
        canon_root.join(&clean)
    };
    let canon_target =
        std::fs::canonicalize(&candidate).map_err(|_| "Path does not exist.".to_string())?;
    if !canon_target.starts_with(&canon_root) {
        return Err("Path escapes workspace root.".to_string());
    }
    // Without the `\\?\` prefix `canonicalize` adds on Windows: the path also goes to the
    // editor, which would open the same file twice.
    Ok((clean, dunce::simplified(&canon_target).to_path_buf()))
}

fn git_status_map(root: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(status) = crate::git::read_status(root) else {
        return map;
    };
    for entry in &status.entries {
        let code = if entry.is_conflicted() {
            "U".to_string()
        } else if entry.is_untracked() {
            "?".to_string()
        } else if let Some(k) = entry.worktree.or(entry.index) {
            k.letter().to_string()
        } else {
            "M".to_string()
        };
        let norm = entry.path.replace('\\', "/");
        map.insert(norm.clone(), code.clone());
        // Mark ancestor folders with "M" so modified files bubble up in the tree.
        let mut prefix = norm.as_str();
        while let Some((parent, _)) = prefix.rsplit_once('/') {
            map.entry(parent.to_string())
                .or_insert_with(|| "M".to_string());
            prefix = parent;
        }
    }
    map
}

/// Lists one directory inside a workspace, sorted folders-first, ignoring `.git`.
pub fn list_workspace_dir(
    root: &Path,
    rel: &str,
) -> Result<(String, Vec<RemoteDirEntry>, bool), String> {
    let (clean, dir) = resolve_workspace_path(root, rel)?;
    if !dir.is_dir() {
        return Err("Target path is not a directory.".to_string());
    }
    let git_map = git_status_map(root);
    let read_dir =
        std::fs::read_dir(&dir).map_err(|_| "Failed to read workspace directory.".to_string())?;
    let mut entries = Vec::new();
    for item in read_dir.flatten() {
        let file_name = item.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if name == ".git" {
            continue;
        }
        let Ok(meta) = item.metadata() else {
            continue;
        };
        let is_dir = meta.is_dir();
        let entry_path = if clean.is_empty() {
            name.to_string()
        } else {
            format!("{clean}/{name}")
        };
        let git_status = git_map.get(&entry_path).cloned();
        entries.push(RemoteDirEntry {
            name: name.to_string(),
            path: entry_path,
            is_dir,
            size: if is_dir { 0 } else { meta.len() },
            git_status,
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        })
    });
    let truncated = entries.len() > MAX_REMOTE_DIR_ENTRIES;
    if truncated {
        entries.truncate(MAX_REMOTE_DIR_ENTRIES);
    }
    Ok((clean, entries, truncated))
}

/// Reads a text file inside a workspace up to [`MAX_REMOTE_FILE_BYTES`].
/// Binary files (containing NUL bytes in the first 8 KiB) return `binary = true`
/// with empty content.
pub fn read_workspace_file(
    root: &Path,
    rel: &str,
) -> Result<(String, String, u64, bool, bool), String> {
    let (clean, target) = resolve_workspace_path(root, rel)?;
    if clean.is_empty() || target.is_dir() {
        return Err("Target path is not a file.".to_string());
    }
    let meta = std::fs::metadata(&target).map_err(|_| "Failed to inspect file.".to_string())?;
    let size = meta.len();
    let mut file = std::fs::File::open(&target).map_err(|_| "Failed to open file.".to_string())?;
    let mut buf = Vec::with_capacity((size as usize).min(MAX_REMOTE_FILE_BYTES + 1));
    file.by_ref()
        .take((MAX_REMOTE_FILE_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|_| "Failed to read file.".to_string())?;
    let truncated = buf.len() > MAX_REMOTE_FILE_BYTES;
    if truncated {
        buf.truncate(MAX_REMOTE_FILE_BYTES);
    }
    let probe = &buf[..buf.len().min(8192)];
    if probe.contains(&0) {
        return Ok((clean, String::new(), size, false, true));
    }
    let content = String::from_utf8_lossy(&buf).into_owned();
    Ok((clean, content, size, truncated, false))
}

/// One changed file in [`RemoteMessage::GitStatusResult`] or [`RemoteMessage::GitCommitFilesResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteGitChange {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orig_path: Option<String>,
    /// Single-letter status code (`M`, `A`, `D`, `R`, `U`, `?`).
    pub status: String,
}

/// One line in [`RemoteMessage::GitDiffResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteDiffLine {
    /// `"meta"`, `"hunk"`, `"context"`, `"added"`, `"removed"`, or `"no_newline"`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_no: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_no: Option<u32>,
    pub text: String,
}

/// Ref badge attached to a commit in [`RemoteMessage::GitLogResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteGitRefLabel {
    pub name: String,
    /// `"local"`, `"remote"`, or `"tag"`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_head: bool,
}

/// One line segment in a commit's branch graph row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteGraphEdge {
    /// `"top"` or `"bottom"`.
    pub half: String,
    pub from: usize,
    pub to: usize,
    pub color: usize,
}

/// One commit row with precomputed graph lanes in [`RemoteMessage::GitLogResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteGitCommit {
    pub oid: String,
    pub short: String,
    pub subject: String,
    pub author: String,
    pub time: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parents: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<RemoteGitRefLabel>,
    pub lane: usize,
    pub color: usize,
    pub width: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edges: Vec<RemoteGraphEdge>,
}

/// Branch entry in [`RemoteMessage::GitRefsResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteBranchRef {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    #[serde(default)]
    pub ahead: u32,
    #[serde(default)]
    pub behind: u32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_head: bool,
}

/// Stash entry in [`RemoteMessage::GitRefsResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteStashEntry {
    pub selector: String,
    pub title: String,
    pub time: i64,
}

/// Maximum number of diff lines sent in a single [`RemoteMessage::GitDiffResult`].
pub const MAX_REMOTE_DIFF_LINES: usize = 800;
/// Maximum number of commits returned in a single [`RemoteMessage::GitLogResult`].
pub const MAX_REMOTE_GIT_LOG: usize = 100;
/// Maximum number of changed files per section in [`RemoteMessage::GitStatusResult`].
pub const MAX_REMOTE_GIT_STATUS: usize = 250;

fn git_root_or_err(cwd: &Path) -> Result<PathBuf, crate::git::GitError> {
    crate::git::discover_root(cwd)
}

/// Reads git status for a workspace into a [`RemoteMessage::GitStatusResult`].
pub fn git_workspace_status(cwd: &Path, workspace_id: String) -> RemoteMessage {
    let root = match git_root_or_err(cwd) {
        Ok(r) => r,
        Err(crate::git::GitError::NotARepository) => {
            return RemoteMessage::GitStatusResult {
                workspace_id,
                is_repo: false,
                root: None,
                branch: None,
                upstream: None,
                ahead: 0,
                behind: 0,
                staged: Vec::new(),
                unstaged: Vec::new(),
                untracked: Vec::new(),
                conflicted: Vec::new(),
                truncated: false,
            };
        }
        Err(e) => {
            return RemoteMessage::Error {
                code: error_codes::INTERNAL_ERROR.to_string(),
                message: e.to_string(),
            };
        }
    };
    let status = match crate::git::read_status(&root) {
        Ok(s) => s,
        Err(e) => {
            return RemoteMessage::Error {
                code: error_codes::INTERNAL_ERROR.to_string(),
                message: e.to_string(),
            };
        }
    };
    let mut truncated = status.truncated;
    let map_change = |e: &crate::git::StatusEntry, code: char| RemoteGitChange {
        path: e.path.clone(),
        orig_path: e.orig_path.clone(),
        status: code.to_string(),
    };
    let mut collect_capped = |iter: Vec<RemoteGitChange>| -> Vec<RemoteGitChange> {
        if iter.len() > MAX_REMOTE_GIT_STATUS {
            truncated = true;
            iter.into_iter().take(MAX_REMOTE_GIT_STATUS).collect()
        } else {
            iter
        }
    };
    let staged = collect_capped(
        status
            .staged()
            .map(|e| map_change(e, e.index.map(|k| k.letter()).unwrap_or('M')))
            .collect(),
    );
    let unstaged = collect_capped(
        status
            .unstaged()
            .map(|e| map_change(e, e.worktree.map(|k| k.letter()).unwrap_or('M')))
            .collect(),
    );
    let untracked = collect_capped(status.untracked().map(|e| map_change(e, '?')).collect());
    let conflicted = collect_capped(status.conflicted().map(|e| map_change(e, 'U')).collect());
    let branch = Some(status.branch.display_name());
    RemoteMessage::GitStatusResult {
        workspace_id,
        is_repo: true,
        root: Some(root.display().to_string()),
        branch,
        upstream: status.branch.upstream,
        ahead: status.branch.ahead,
        behind: status.branch.behind,
        staged,
        unstaged,
        untracked,
        conflicted,
        truncated,
    }
}

/// Reads unified diff for a working-tree change or a commit file.
pub fn git_workspace_diff(
    cwd: &Path,
    workspace_id: String,
    path: &str,
    side: &str,
    orig_path: Option<&str>,
    commit_oid: Option<&str>,
) -> RemoteMessage {
    let root = match git_root_or_err(cwd) {
        Ok(r) => r,
        Err(e) => {
            return RemoteMessage::Error {
                code: error_codes::INVALID_PAYLOAD.to_string(),
                message: e.to_string(),
            };
        }
    };
    let clean_path = match sanitize_relative_path(path) {
        Ok(p) if !p.is_empty() => p,
        Ok(_) => {
            return RemoteMessage::Error {
                code: error_codes::INVALID_PAYLOAD.to_string(),
                message: "File path is required.".to_string(),
            };
        }
        Err(msg) => {
            return RemoteMessage::Error {
                code: error_codes::INVALID_PAYLOAD.to_string(),
                message: msg,
            };
        }
    };
    let clean_orig = match orig_path {
        Some(o) if !o.trim().is_empty() => match sanitize_relative_path(o) {
            Ok(p) if !p.is_empty() => Some(p),
            _ => None,
        },
        _ => None,
    };
    let diff = if let Some(oid) = commit_oid.filter(|o| !o.trim().is_empty()) {
        match crate::git_history::read_commit(&root, oid).and_then(|detail| {
            crate::git_history::commit_file_diff(&root, &detail, &clean_path, clean_orig.as_deref())
        }) {
            Ok(d) => d,
            Err(e) => {
                return RemoteMessage::Error {
                    code: error_codes::INVALID_PAYLOAD.to_string(),
                    message: e.to_string(),
                };
            }
        }
    } else {
        let diff_side = match side {
            "staged" => crate::git::DiffSide::Staged,
            "untracked" => crate::git::DiffSide::Untracked,
            _ => crate::git::DiffSide::Unstaged,
        };
        match crate::git::read_diff(&root, &clean_path, clean_orig.as_deref(), diff_side) {
            Ok(d) => d,
            Err(e) => {
                return RemoteMessage::Error {
                    code: error_codes::INVALID_PAYLOAD.to_string(),
                    message: e.to_string(),
                };
            }
        }
    };
    let mut additions = 0u32;
    let mut deletions = 0u32;
    for l in &diff.lines {
        match l.kind {
            crate::git::DiffLineKind::Added => additions = additions.saturating_add(1),
            crate::git::DiffLineKind::Removed => deletions = deletions.saturating_add(1),
            _ => {}
        }
    }
    let truncated = diff.truncated || diff.lines.len() > MAX_REMOTE_DIFF_LINES;
    let lines = diff
        .lines
        .into_iter()
        .take(MAX_REMOTE_DIFF_LINES)
        .map(|l| RemoteDiffLine {
            kind: match l.kind {
                crate::git::DiffLineKind::Meta => "meta",
                crate::git::DiffLineKind::Hunk => "hunk",
                crate::git::DiffLineKind::Context => "context",
                crate::git::DiffLineKind::Added => "added",
                crate::git::DiffLineKind::Removed => "removed",
                crate::git::DiffLineKind::NoNewline => "no_newline",
            }
            .to_string(),
            old_no: l.old_no,
            new_no: l.new_no,
            text: l.text,
        })
        .collect();
    RemoteMessage::GitDiffResult {
        workspace_id,
        path: clean_path,
        side: if commit_oid.is_some() {
            "commit".to_string()
        } else {
            side.to_string()
        },
        commit_oid: commit_oid.map(str::to_string),
        lines,
        additions,
        deletions,
        truncated,
        binary: diff.binary,
    }
}

/// Reads git commit history + branch graph for a workspace.
pub fn git_workspace_log(cwd: &Path, workspace_id: String, limit: Option<u32>) -> RemoteMessage {
    let root = match git_root_or_err(cwd) {
        Ok(r) => r,
        Err(crate::git::GitError::NotARepository) => {
            return RemoteMessage::GitLogResult {
                workspace_id,
                commits: Vec::new(),
                max_lanes: 0,
            };
        }
        Err(e) => {
            return RemoteMessage::Error {
                code: error_codes::INTERNAL_ERROR.to_string(),
                message: e.to_string(),
            };
        }
    };
    let cap = limit
        .map(|l| l as usize)
        .unwrap_or(40)
        .clamp(1, MAX_REMOTE_GIT_LOG);
    let commits = match crate::git_history::read_log(&root, 0, cap) {
        Ok(c) => c,
        Err(e) => {
            return RemoteMessage::Error {
                code: error_codes::INTERNAL_ERROR.to_string(),
                message: e.to_string(),
            };
        }
    };
    let labels_map = crate::git_history::read_refs(&root)
        .map(|r| r.labels_by_oid())
        .unwrap_or_default();
    let rows = crate::git_history::build_graph(&commits);
    let mut max_lanes = 0usize;
    let out = commits
        .into_iter()
        .zip(rows)
        .map(|(c, row)| {
            max_lanes = max_lanes.max(row.width);
            let refs = labels_map
                .get(&c.oid)
                .map(|list| {
                    list.iter()
                        .map(|r| RemoteGitRefLabel {
                            name: r.name.clone(),
                            kind: match r.kind {
                                crate::git_history::RefKind::Local => "local",
                                crate::git_history::RefKind::Remote => "remote",
                                crate::git_history::RefKind::Tag => "tag",
                            }
                            .to_string(),
                            is_head: r.is_head,
                        })
                        .collect()
                })
                .unwrap_or_default();
            let edges = row
                .edges
                .into_iter()
                .map(|e| RemoteGraphEdge {
                    half: match e.half {
                        crate::git_history::Half::Top => "top",
                        crate::git_history::Half::Bottom => "bottom",
                    }
                    .to_string(),
                    from: e.from,
                    to: e.to,
                    color: e.color,
                })
                .collect();
            let short = c.short().to_string();
            RemoteGitCommit {
                oid: c.oid,
                short,
                subject: c.subject,
                author: c.author,
                time: c.time,
                parents: c.parents,
                refs,
                lane: row.lane,
                color: row.color,
                width: row.width,
                edges,
            }
        })
        .collect();
    RemoteMessage::GitLogResult {
        workspace_id,
        commits: out,
        max_lanes,
    }
}

/// Reads commit details and its changed files.
pub fn git_workspace_commit_files(cwd: &Path, workspace_id: String, oid: &str) -> RemoteMessage {
    let root = match git_root_or_err(cwd) {
        Ok(r) => r,
        Err(e) => {
            return RemoteMessage::Error {
                code: error_codes::INVALID_PAYLOAD.to_string(),
                message: e.to_string(),
            };
        }
    };
    let detail = match crate::git_history::read_commit(&root, oid) {
        Ok(d) => d,
        Err(e) => {
            return RemoteMessage::Error {
                code: error_codes::INVALID_PAYLOAD.to_string(),
                message: e.to_string(),
            };
        }
    };
    let scope = match crate::git_history::commit_files(&root, &detail) {
        Ok(s) => s,
        Err(e) => {
            return RemoteMessage::Error {
                code: error_codes::INTERNAL_ERROR.to_string(),
                message: e.to_string(),
            };
        }
    };
    let files = scope
        .files
        .into_iter()
        .take(MAX_REMOTE_GIT_STATUS)
        .map(|f| RemoteGitChange {
            path: f.path,
            orig_path: f.orig_path,
            status: f.kind.letter().to_string(),
        })
        .collect();
    RemoteMessage::GitCommitFilesResult {
        workspace_id,
        oid: detail.oid,
        subject: detail.subject,
        body: detail.body,
        author: detail.author,
        time: detail.author_time,
        files,
    }
}

/// Stages or unstages one path (or all changes when `path` is `None`) and returns
/// the operation result plus an updated status snapshot.
pub fn git_workspace_stage(
    cwd: &Path,
    workspace_id: String,
    path: Option<&str>,
    stage: bool,
) -> Vec<RemoteMessage> {
    let op = if stage { "stage" } else { "unstage" }.to_string();
    let root = match git_root_or_err(cwd) {
        Ok(r) => r,
        Err(e) => {
            return vec![RemoteMessage::GitOpResult {
                workspace_id,
                op,
                ok: false,
                message: e.to_string(),
                secret_warning: false,
            }];
        }
    };
    let status = crate::git::read_status(&root).ok();
    let has_head = status
        .as_ref()
        .map(|s| s.branch.oid.is_some())
        .unwrap_or(true);
    let res = match (path, stage) {
        (Some(p), true) => match sanitize_relative_path(p) {
            Ok(clean) if !clean.is_empty() => crate::git::stage(&root, &[clean]),
            Ok(_) => Err(crate::git::GitError::Failed("Invalid path.".into())),
            Err(m) => Err(crate::git::GitError::Failed(m)),
        },
        (Some(p), false) => match sanitize_relative_path(p) {
            Ok(clean) if !clean.is_empty() => crate::git::unstage(&root, &[clean], has_head),
            Ok(_) => Err(crate::git::GitError::Failed("Invalid path.".into())),
            Err(m) => Err(crate::git::GitError::Failed(m)),
        },
        (None, true) => {
            let paths: Vec<String> = status
                .as_ref()
                .map(|s| {
                    s.entries
                        .iter()
                        .filter(|e| e.is_unstaged() || e.is_untracked())
                        .map(|e| e.path.clone())
                        .collect()
                })
                .unwrap_or_default();
            if paths.is_empty() {
                Ok(())
            } else {
                crate::git::stage(&root, &paths)
            }
        }
        (None, false) => crate::git::unstage_all(&root, has_head),
    };
    match res {
        Ok(()) => vec![git_workspace_status(&root, workspace_id)],
        Err(e) => vec![
            RemoteMessage::GitOpResult {
                workspace_id: workspace_id.clone(),
                op,
                ok: false,
                message: e.to_string(),
                secret_warning: false,
            },
            git_workspace_status(&root, workspace_id),
        ],
    }
}

/// Commits staged changes (checking for accidental secrets unless `force_with_secrets` is set).
pub fn git_workspace_commit(
    cwd: &Path,
    workspace_id: String,
    message: &str,
    force_with_secrets: bool,
) -> Vec<RemoteMessage> {
    git_workspace_commit_with_oid(cwd, workspace_id, message, force_with_secrets).0
}

/// Like [`git_workspace_commit`], also returning the repository root and the new commit.
pub fn git_workspace_commit_with_oid(
    cwd: &Path,
    workspace_id: String,
    message: &str,
    force_with_secrets: bool,
) -> (Vec<RemoteMessage>, Option<(PathBuf, String)>) {
    let root = match git_root_or_err(cwd) {
        Ok(r) => r,
        Err(e) => {
            return (
                vec![RemoteMessage::GitOpResult {
                    workspace_id,
                    op: "commit".to_string(),
                    ok: false,
                    message: e.to_string(),
                    secret_warning: false,
                }],
                None,
            );
        }
    };
    if !force_with_secrets {
        if let Ok(secrets) = crate::git::staged_secrets(&root) {
            if let Some(first) = secrets.first() {
                let extra = if secrets.len() > 1 {
                    format!(" (+{})", secrets.len() - 1)
                } else {
                    String::new()
                };
                return (
                    vec![RemoteMessage::GitOpResult {
                        workspace_id,
                        op: "commit".to_string(),
                        ok: false,
                        message: trf(
                            "Possível segredo em {path}:{line}{extra}",
                            &[
                                ("path", &first.path),
                                ("line", &first.line),
                                ("extra", &extra),
                            ],
                        ),
                        secret_warning: true,
                    }],
                    None,
                );
            }
        }
    }
    match crate::git::commit(&root, message) {
        Ok(short) => (
            vec![
                RemoteMessage::GitOpResult {
                    workspace_id: workspace_id.clone(),
                    op: "commit".to_string(),
                    ok: true,
                    message: trf("Commit {hash} criado", &[("hash", &short)]),
                    secret_warning: false,
                },
                git_workspace_status(&root, workspace_id.clone()),
                git_workspace_log(&root, workspace_id, Some(40)),
            ],
            Some((root, short)),
        ),
        Err(e) => (
            vec![RemoteMessage::GitOpResult {
                workspace_id,
                op: "commit".to_string(),
                ok: false,
                message: e.to_string(),
                secret_warning: false,
            }],
            None,
        ),
    }
}

/// Executes `fetch`, `pull`, or `push` and returns the operation result plus refreshed status.
pub fn git_workspace_sync(cwd: &Path, workspace_id: String, op: &str) -> Vec<RemoteMessage> {
    let root = match git_root_or_err(cwd) {
        Ok(r) => r,
        Err(e) => {
            return vec![RemoteMessage::GitOpResult {
                workspace_id,
                op: op.to_string(),
                ok: false,
                message: e.to_string(),
                secret_warning: false,
            }];
        }
    };
    let result = match op {
        "fetch" => crate::git_history::fetch_all(&root).map(|()| tr("Fetch concluído").to_string()),
        "pull" => crate::git_history::pull(&root, false).map(|()| tr("Pull concluído").to_string()),
        "push" => match crate::git_history::read_refs(&root) {
            Ok(refs) => {
                let Some(head) = refs.head_ref() else {
                    return vec![RemoteMessage::GitOpResult {
                        workspace_id,
                        op: "push".to_string(),
                        ok: false,
                        message: tr("HEAD destacado: selecione uma branch antes de enviar.")
                            .to_string(),
                        secret_warning: false,
                    }];
                };
                let remote = refs.default_remote();
                crate::git_history::push(&root, &head.name, head.upstream.is_some(), remote, false)
                    .map(|()| trf("Push de {branch} concluído", &[("branch", &head.name)]))
            }
            Err(e) => Err(e),
        },
        _ => {
            return vec![RemoteMessage::GitOpResult {
                workspace_id,
                op: op.to_string(),
                ok: false,
                message: trf("Operação inválida: {op}", &[("op", &op)]),
                secret_warning: false,
            }];
        }
    };
    match result {
        Ok(message) => vec![
            RemoteMessage::GitOpResult {
                workspace_id: workspace_id.clone(),
                op: op.to_string(),
                ok: true,
                message,
                secret_warning: false,
            },
            git_workspace_status(&root, workspace_id.clone()),
            git_workspace_log(&root, workspace_id, Some(40)),
        ],
        Err(e) => vec![
            RemoteMessage::GitOpResult {
                workspace_id: workspace_id.clone(),
                op: op.to_string(),
                ok: false,
                message: e.to_string(),
                secret_warning: false,
            },
            git_workspace_status(&root, workspace_id),
        ],
    }
}

/// Lists local/remote branches, tags, and stashes for a workspace.
pub fn git_workspace_refs(cwd: &Path, workspace_id: String) -> RemoteMessage {
    let root = match git_root_or_err(cwd) {
        Ok(r) => r,
        Err(crate::git::GitError::NotARepository) => {
            return RemoteMessage::GitRefsResult {
                workspace_id,
                head_branch: None,
                locals: Vec::new(),
                remotes: Vec::new(),
                tags: Vec::new(),
                stashes: Vec::new(),
            };
        }
        Err(e) => {
            return RemoteMessage::Error {
                code: error_codes::INTERNAL_ERROR.to_string(),
                message: e.to_string(),
            };
        }
    };
    let refs = match crate::git_history::read_refs(&root) {
        Ok(r) => r,
        Err(e) => {
            return RemoteMessage::Error {
                code: error_codes::INTERNAL_ERROR.to_string(),
                message: e.to_string(),
            };
        }
    };
    let stashes = crate::git_history::read_stashes(&root)
        .unwrap_or_default()
        .into_iter()
        .take(50)
        .map(|s| RemoteStashEntry {
            title: s.title().to_string(),
            selector: s.selector,
            time: s.time,
        })
        .collect();
    let map_branch = |b: crate::git_history::BranchRef| RemoteBranchRef {
        name: b.name,
        upstream: b.upstream,
        ahead: b.ahead,
        behind: b.behind,
        is_head: b.is_head,
    };
    RemoteMessage::GitRefsResult {
        workspace_id,
        head_branch: refs.head_branch,
        locals: refs.locals.into_iter().take(100).map(map_branch).collect(),
        remotes: refs.remotes.into_iter().take(100).map(map_branch).collect(),
        tags: refs.tags.into_iter().take(100).map(|t| t.name).collect(),
        stashes,
    }
}

/// Switches to a local or remote branch and refreshes status + log + refs.
pub fn git_workspace_checkout(
    cwd: &Path,
    workspace_id: String,
    branch: &str,
    is_remote: bool,
) -> Vec<RemoteMessage> {
    let root = match git_root_or_err(cwd) {
        Ok(r) => r,
        Err(e) => {
            return vec![RemoteMessage::GitOpResult {
                workspace_id,
                op: "checkout".to_string(),
                ok: false,
                message: e.to_string(),
                secret_warning: false,
            }];
        }
    };
    let res = if is_remote {
        let local_short = branch.split_once('/').map(|(_, b)| b).unwrap_or(branch);
        let local_exists = crate::git_history::read_refs(&root)
            .map(|r| r.locals.iter().any(|b| b.name == local_short))
            .unwrap_or(false);
        crate::git_history::checkout_remote(&root, branch, local_exists)
    } else {
        crate::git::switch_branch(&root, branch).map(|()| branch.to_string())
    };
    match res {
        Ok(switched) => vec![
            RemoteMessage::GitOpResult {
                workspace_id: workspace_id.clone(),
                op: "checkout".to_string(),
                ok: true,
                message: trf("Branch atual: {branch}", &[("branch", &switched)]),
                secret_warning: false,
            },
            git_workspace_status(&root, workspace_id.clone()),
            git_workspace_log(&root, workspace_id.clone(), Some(40)),
            git_workspace_refs(&root, workspace_id),
        ],
        Err(e) => vec![RemoteMessage::GitOpResult {
            workspace_id,
            op: "checkout".to_string(),
            ok: false,
            message: e.to_string(),
            secret_warning: false,
        }],
    }
}

/// One note item in [`RemoteMessage::NotesList`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteNoteSummary {
    pub path: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default)]
    pub vault_index: usize,
}

/// Heatmap of [`RemoteMessage::ActivityMetricsResult`]: one value and level per day.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteActivityHeatmap {
    pub start: String,
    pub values: Vec<u64>,
    /// One digit (0 to 4) per value.
    pub levels: String,
    pub current_streak: u32,
    pub longest_streak: u32,
    pub active_days: u32,
}

/// Dense columns from `start`, one day or one month per entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteActivitySeries {
    pub start: String,
    pub commits: Vec<u32>,
    pub turns: Vec<u32>,
    pub files: Vec<u32>,
    pub added: Vec<u64>,
    pub removed: Vec<u64>,
    pub tokens: Vec<u64>,
    pub cost_micros: Vec<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteActivityProject {
    pub id: String,
    pub name: String,
}

/// Most projects listed in one activity reply, and the longest name of each.
const ACTIVITY_PROJECTS: usize = 20;
const ACTIVITY_NAME_CHARS: usize = 40;

/// Answers [`RemoteMessage::GetActivityMetrics`] from the recorded activity.
pub fn activity_metrics_message(
    store: &ActivityStore,
    project: Option<String>,
    metric: &str,
    days: u32,
    today: chrono::NaiveDate,
) -> RemoteMessage {
    let (kind, metric) = match metric {
        "lines" => (Metric::Lines, "lines"),
        "tokens" => (Metric::Tokens, "tokens"),
        "cost" => (Metric::Cost, "cost"),
        _ => (Metric::Contributions, "contributions"),
    };
    let wanted = project.clone().map(ProjectKey);
    if wanted
        .as_ref()
        .is_some_and(|key| !store.projects.contains_key(key))
    {
        return RemoteMessage::Error {
            code: "invalid_payload".to_string(),
            message: "Unknown activity project".to_string(),
        };
    }
    let insights = store.insights(&Query {
        today,
        project: wanted,
        metric: kind,
        daily: if days > 14 {
            DailyRange::D30
        } else {
            DailyRange::D14
        },
    });
    let series = |series: Series| {
        let rows = &series.rows;
        RemoteActivitySeries {
            start: series.start.to_string(),
            commits: rows.iter().map(|r| r.commits).collect(),
            turns: rows.iter().map(|r| r.turns).collect(),
            files: rows.iter().map(|r| r.files).collect(),
            added: rows.iter().map(|r| r.added).collect(),
            removed: rows.iter().map(|r| r.removed).collect(),
            tokens: rows.iter().map(|r| r.tokens).collect(),
            cost_micros: rows.iter().map(|r| r.cost_micros).collect(),
        }
    };
    let heatmap = insights.heatmap;
    RemoteMessage::ActivityMetricsResult {
        today: today.to_string(),
        tracked_since: insights.tracked_since.map(|day| day.to_string()),
        project,
        metric: metric.to_string(),
        heatmap: Box::new(RemoteActivityHeatmap {
            start: heatmap.start.to_string(),
            values: heatmap.values,
            levels: heatmap
                .levels
                .iter()
                .map(|level| char::from(b'0' + (*level).min(4)))
                .collect(),
            current_streak: heatmap.current_streak,
            longest_streak: heatmap.longest_streak,
            active_days: heatmap.active_days,
        }),
        daily: Box::new(series(insights.daily)),
        monthly: Box::new(series(insights.monthly)),
        projects: store
            .projects
            .iter()
            .take(ACTIVITY_PROJECTS)
            .map(|(key, name)| RemoteActivityProject {
                id: key.0.clone(),
                name: name.chars().take(ACTIVITY_NAME_CHARS).collect(),
            })
            .collect(),
    }
}

/// Quota and cost summary for one agent provider in [`RemoteMessage::AgentUsageResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteProviderUsage {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub five_hour_pct: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub five_hour_reset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seven_day_pct: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seven_day_reset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<String>,
    #[serde(default)]
    pub sessions: usize,
    #[serde(default)]
    pub tokens: u64,
    #[serde(default)]
    pub week_cents: u64,
}

/// One recent session row in [`RemoteMessage::AgentUsageResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteUsageSession {
    pub agent: String,
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default)]
    pub tokens: u64,
    #[serde(default)]
    pub cost_cents: u64,
    pub updated_at: String,
}

/// Maximum number of notes listed in [`RemoteMessage::NotesList`].
pub const MAX_REMOTE_NOTES: usize = 200;

/// The notes a paired device may reach for one workspace.
#[derive(Debug, Clone, Default)]
pub struct NoteScope {
    /// Vaults, in the order their index is sent to the device.
    pub roots: Vec<PathBuf>,
    /// The linked content, when the project links less than its vaults.
    pub limit: Option<VaultAccess>,
}

impl NoteScope {
    /// Every note of `vaults`.
    pub fn all(vaults: Vec<PathBuf>) -> Self {
        Self {
            roots: vaults,
            limit: None,
        }
    }

    /// Only the linked content. `configured` tells which vault holds a linked folder or file.
    pub fn linked(access: VaultAccess, configured: &[PathBuf]) -> Self {
        let mut roots = access.vaults.clone();
        for vault in configured
            .iter()
            .filter_map(|v| dunce::canonicalize(v).ok())
        {
            let holds = access
                .folders
                .iter()
                .chain(&access.files)
                .any(|p| p.starts_with(&vault));
            if holds && !roots.contains(&vault) {
                roots.push(vault);
            }
        }
        Self {
            roots,
            limit: Some(access),
        }
    }

    /// Whether the note at `relative` inside `root` may be reached.
    fn allows(&self, root: &Path, relative: &str) -> bool {
        match &self.limit {
            None => true,
            Some(access) => {
                dunce::canonicalize(root.join(relative)).is_ok_and(|real| access.allows(&real))
            }
        }
    }

    /// Whether a note may be created at `path`, which does not exist yet.
    fn allows_new(&self, path: &Path) -> bool {
        let Some(access) = &self.limit else {
            return true;
        };
        path.parent()
            .and_then(|p| dunce::canonicalize(p).ok())
            .is_some_and(|parent| access.dirs().any(|d| parent.starts_with(d)))
    }
}

fn outside_scope() -> RemoteMessage {
    RemoteMessage::Error {
        code: error_codes::INVALID_PAYLOAD.to_string(),
        message: tr("Caminho fora do vault.").to_string(),
    }
}

/// Scans the vaults of `scope` and builds a [`RemoteMessage::NotesList`].
pub fn list_vault_notes(scope: &NoteScope, workspace_id: String) -> RemoteMessage {
    let vaults = &scope.roots;
    if vaults.is_empty() {
        return RemoteMessage::NotesList {
            workspace_id,
            vault_name: String::new(),
            notes: Vec::new(),
        };
    }
    let index = crate::notes::VaultIndex::scan(vaults);
    let vault_name = vaults
        .first()
        .and_then(|v| v.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("Vault")
        .to_string();
    let mut notes: Vec<RemoteNoteSummary> = index
        .notes()
        .iter()
        .filter(|n| {
            vaults
                .get(n.vault_index)
                .is_some_and(|root| scope.allows(root, &n.relative_path))
        })
        .map(|n| RemoteNoteSummary {
            path: n.relative_path.clone(),
            title: n.title.clone(),
            tags: n.tags.clone(),
            vault_index: n.vault_index,
        })
        .collect();
    notes.sort_by(|a, b| {
        a.title
            .to_ascii_lowercase()
            .cmp(&b.title.to_ascii_lowercase())
    });
    notes.truncate(MAX_REMOTE_NOTES);
    RemoteMessage::NotesList {
        workspace_id,
        vault_name,
        notes,
    }
}

/// Reads one Markdown note from a vault of `scope` with path canonicalization.
pub fn read_vault_note(
    scope: &NoteScope,
    workspace_id: String,
    vault_index: usize,
    rel_path: &str,
) -> RemoteMessage {
    let Some(vault_root) = scope.roots.get(vault_index) else {
        return RemoteMessage::Error {
            code: error_codes::INVALID_PAYLOAD.to_string(),
            message: tr("Nenhum vault de notas configurado.").to_string(),
        };
    };
    match read_workspace_file(vault_root, rel_path) {
        Ok((clean, ..)) if !scope.allows(vault_root, &clean) => outside_scope(),
        Ok((clean, content, _size, truncated, binary)) => {
            if binary {
                return RemoteMessage::Error {
                    code: error_codes::INVALID_PAYLOAD.to_string(),
                    message: tr("Arquivo binário não pode ser aberto como nota.").to_string(),
                };
            }
            let title = content
                .lines()
                .find_map(|l| l.trim().strip_prefix("# ").map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    Path::new(&clean)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&clean)
                        .to_string()
                });
            let revision =
                (!truncated).then(|| crate::remote_library::revision_of(content.as_bytes()));
            RemoteMessage::NoteContent {
                revision,
                workspace_id,
                path: clean,
                vault_index,
                title,
                content,
                tags: Vec::new(),
                truncated,
            }
        }
        Err(message) => RemoteMessage::Error {
            code: error_codes::INVALID_PAYLOAD.to_string(),
            message,
        },
    }
}

/// Whoever edits a note remotely got all of it. Otherwise saving would erase the part that was
/// cut (too large for one message) or replaced (not UTF-8).
fn note_was_sent_whole(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|bytes| {
        std::str::from_utf8(&bytes).is_ok_and(|text| {
            text.chars().map(json_char_len).sum::<usize>() <= MAX_REMOTE_TEXT_JSON
        })
    })
}

/// Saves an existing note or creates a new Markdown note inside `vaults[vault_index]`.
pub fn save_vault_note(
    scope: &NoteScope,
    workspace_id: String,
    vault_index: usize,
    rel_path: &str,
    content: &str,
    create: bool,
    revision: Option<&str>,
) -> Vec<RemoteMessage> {
    let Some(vault_root) = scope.roots.get(vault_index) else {
        return vec![RemoteMessage::Error {
            code: error_codes::INVALID_PAYLOAD.to_string(),
            message: tr("Nenhum vault de notas configurado.").to_string(),
        }];
    };
    if content.len() > MAX_REMOTE_FILE_BYTES {
        return vec![RemoteMessage::Error {
            code: error_codes::INVALID_PAYLOAD.to_string(),
            message: tr("Nota excede o limite de 256 KiB.").to_string(),
        }];
    }
    let saved_rel = if create {
        if crate::notes::note_file_name(rel_path).is_ok_and(|name| vault_root.join(name).exists()) {
            return vec![RemoteMessage::Error {
                code: error_codes::INVALID_PAYLOAD.to_string(),
                message: tr("Já existe uma nota com esse nome.").to_string(),
            }];
        }
        let new_note = crate::notes::note_file_name(rel_path).map(|name| vault_root.join(name));
        if new_note.is_ok_and(|path| !scope.allows_new(&path)) {
            return vec![outside_scope()];
        }
        match crate::notes::create_note_in_vault(vault_root, rel_path, None) {
            Ok(full_path) => {
                // `create_note_in_vault` also uses `dunce`: `std::fs::canonicalize` would add
                // `\\?\` on Windows and no note would ever be inside the vault.
                let Ok(canon_root) = dunce::canonicalize(vault_root) else {
                    return vec![RemoteMessage::Error {
                        code: error_codes::INTERNAL_ERROR.to_string(),
                        message: tr("Vault indisponível.").to_string(),
                    }];
                };
                if !full_path.starts_with(&canon_root) {
                    return vec![RemoteMessage::Error {
                        code: error_codes::INVALID_PAYLOAD.to_string(),
                        message: tr("Caminho fora do vault.").to_string(),
                    }];
                }
                if !content.trim().is_empty() {
                    if let Err(e) = crate::storage::atomic_write(&full_path, content.as_bytes()) {
                        return vec![RemoteMessage::Error {
                            code: error_codes::INTERNAL_ERROR.to_string(),
                            message: e.to_string(),
                        }];
                    }
                }
                full_path
                    .strip_prefix(&canon_root)
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_else(|_| rel_path.to_string())
            }
            Err(e) => {
                return vec![RemoteMessage::Error {
                    code: error_codes::INVALID_PAYLOAD.to_string(),
                    message: e.to_string(),
                }];
            }
        }
    } else {
        let (clean, target) = match resolve_workspace_path(vault_root, rel_path) {
            Ok(pair) if !pair.0.is_empty() && !scope.allows(vault_root, &pair.0) => {
                return vec![outside_scope()];
            }
            Ok(pair) if !pair.0.is_empty() && !pair.1.is_dir() => pair,
            Ok(_) => {
                return vec![RemoteMessage::Error {
                    code: error_codes::INVALID_PAYLOAD.to_string(),
                    message: tr("Caminho de nota inválido.").to_string(),
                }];
            }
            Err(message) => {
                return vec![RemoteMessage::Error {
                    code: error_codes::INVALID_PAYLOAD.to_string(),
                    message,
                }];
            }
        };
        if !note_was_sent_whole(&target) {
            return vec![RemoteMessage::Error {
                code: error_codes::INVALID_PAYLOAD.to_string(),
                message: tr(
                    "Esta nota é grande demais para editar daqui. Abra no Orbit do computador.",
                )
                .to_string(),
            }];
        }
        let old = std::fs::read(&target).unwrap_or_default();
        let new = crate::remote_library::keep_form(&String::from_utf8_lossy(&old), content);
        let changed = revision.is_some_and(|seen| seen != crate::remote_library::revision_of(&old));
        if changed && new.as_bytes() != old {
            return vec![RemoteMessage::Error {
                code: error_codes::NOTE_CHANGED.to_string(),
                message: tr("A nota mudou depois de aberta. Nada foi gravado.").to_string(),
            }];
        }
        if let Err(e) = crate::storage::atomic_write(&target, new.as_bytes()) {
            return vec![RemoteMessage::Error {
                code: error_codes::INTERNAL_ERROR.to_string(),
                message: e.to_string(),
            }];
        }
        clean
    };

    vec![
        RemoteMessage::NoteSaved {
            workspace_id: workspace_id.clone(),
            path: saved_rel.clone(),
            vault_index,
        },
        list_vault_notes(scope, workspace_id.clone()),
        read_vault_note(scope, workspace_id, vault_index, &saved_rel),
    ]
}

fn usd_to_cents(usd: f64) -> u64 {
    if !usd.is_finite() || usd <= 0.0 {
        return 0;
    }
    (usd * 100.0).round() as u64
}

fn pct_to_u8(pct: f64) -> u8 {
    if !pct.is_finite() {
        return 0;
    }
    pct.round().clamp(0.0, 100.0) as u8
}

/// Builds [`RemoteMessage::AgentUsageResult`] from desktop's [`crate::agent_costs::UsageHistory`].
pub fn agent_usage_message(
    history: &crate::agent_costs::UsageHistory,
    now: chrono::DateTime<chrono::Utc>,
) -> RemoteMessage {
    use crate::agent::AgentKind;
    use crate::agent_costs::LimitsSnapshot;

    let day_ago = now - chrono::Duration::hours(24);
    let week_ago = now - chrono::Duration::days(7);
    let month_ago = now - chrono::Duration::days(30);

    let today = history.totals(Some(day_ago), |_| true);
    let week = history.totals(Some(week_ago), |_| true);
    let month = history.totals(Some(month_ago), |_| true);

    let build_provider = |id: &str, name: &str, kind: AgentKind| -> RemoteProviderUsage {
        let snap = history.limits_for(kind);
        let five = snap.and_then(|s| LimitsSnapshot::current(s.limits.five_hour.as_ref(), now));
        let seven = snap.and_then(|s| LimitsSnapshot::current(s.limits.seven_day.as_ref(), now));
        let mut sessions = 0usize;
        let mut tokens = 0u64;
        for r in &history.records {
            if r.agent == kind && r.updated_at >= week_ago {
                sessions += 1;
                tokens = tokens.saturating_add(r.tokens.total());
            }
        }
        let pweek = history.totals(Some(week_ago), |r| r.agent == kind);
        RemoteProviderUsage {
            id: id.to_string(),
            name: name.to_string(),
            five_hour_pct: five.map(|w| pct_to_u8(w.used_percent)),
            five_hour_reset: five.and_then(|w| w.resets_at.map(|t| t.to_rfc3339())),
            seven_day_pct: seven.map(|w| pct_to_u8(w.used_percent)),
            seven_day_reset: seven.and_then(|w| w.resets_at.map(|t| t.to_rfc3339())),
            observed_at: snap.map(|s| s.observed_at.to_rfc3339()),
            sessions,
            tokens,
            week_cents: usd_to_cents(pweek.usd),
        }
    };

    let providers = vec![
        build_provider("claude", "Claude Code", AgentKind::Claude),
        build_provider("agy", "Antigravity", AgentKind::Agy),
    ];

    let recent = history
        .recent(12)
        .into_iter()
        .map(|r| RemoteUsageSession {
            agent: match r.agent {
                AgentKind::Agy => "Antigravity".to_string(),
                AgentKind::Codex => "Codex".to_string(),
                AgentKind::Claude => "Claude".to_string(),
                other => other.display_name().to_string(),
            },
            project: r.project.clone(),
            model: r.model.clone(),
            tokens: r.tokens.total(),
            cost_cents: r.cost().map(|(c, _)| usd_to_cents(c)).unwrap_or(0),
            updated_at: r.updated_at.to_rfc3339(),
        })
        .collect();

    RemoteMessage::AgentUsageResult {
        providers,
        today_cents: usd_to_cents(today.usd),
        week_cents: usd_to_cents(week.usd),
        month_cents: usd_to_cents(month.usd),
        total_sessions: history.records.len(),
        recent,
    }
}

/// Validates terminal dimensions for [`RemoteMessage::Resize`] (`20..=500` x `5..=200`).
pub fn validate_remote_size(cols: u16, rows: u16) -> Result<(u16, u16), String> {
    if !(MIN_REMOTE_COLS..=MAX_REMOTE_COLS).contains(&cols) {
        return Err(format!(
            "Terminal columns must be between {MIN_REMOTE_COLS} and {MAX_REMOTE_COLS}."
        ));
    }
    if !(MIN_REMOTE_ROWS..=MAX_REMOTE_ROWS).contains(&rows) {
        return Err(format!(
            "Terminal rows must be between {MIN_REMOTE_ROWS} and {MAX_REMOTE_ROWS}."
        ));
    }
    Ok((cols, rows))
}

/// Resolves `path` with `canonicalize` and verifies it is an existing directory
/// contained within at least one canonicalized entry of `allowed_roots`.
pub fn validate_allowed_path(path: &str, allowed_roots: &[PathBuf]) -> Result<PathBuf, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err("Workspace path is invalid.".to_string());
    }
    if allowed_roots.is_empty() {
        return Err("No allowed_roots configured on this server.".to_string());
    }
    let canon_target =
        std::fs::canonicalize(trimmed).map_err(|_| "Workspace path does not exist.".to_string())?;
    if !canon_target.is_dir() {
        return Err("Workspace path is not a directory.".to_string());
    }
    let inside = allowed_roots.iter().any(|root| {
        std::fs::canonicalize(root)
            .map(|canon_root| canon_target.starts_with(&canon_root))
            .unwrap_or(false)
    });
    if !inside {
        return Err("Workspace path is outside allowed_roots.".to_string());
    }
    Ok(dunce::simplified(&canon_target).to_path_buf())
}

/// Chunk ready to be transmitted over the wire as [`RemoteMessage::TerminalOutput`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SequencedChunk {
    pub seq: u64,
    pub data: String,
    pub is_base64: bool,
}

/// Credit-based sliding window for terminal output backpressure.
///
/// The desktop maintains one `CreditWindow` per `(device_id, session_id)`
/// subscription. At most `window` chunks may remain unacknowledged
/// (`sent_seq - last_acked_seq <= window`) at any time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreditWindow {
    window: u32,
    next_seq: u64,
    last_acked_seq: u64,
    pending: VecDeque<(String, bool)>,
}

impl CreditWindow {
    /// Creates a new credit window allowing up to `window` unacknowledged chunks.
    pub fn new(window: u32) -> Self {
        Self {
            window,
            next_seq: 1,
            last_acked_seq: 0,
            pending: VecDeque::new(),
        }
    }

    /// Configured window size (maximum in-flight chunks).
    pub fn window(&self) -> u32 {
        self.window
    }

    /// Next sequence number that will be assigned to an outgoing chunk.
    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }

    /// Highest sequence number sent so far (`0` if nothing has been sent).
    pub fn last_sent_seq(&self) -> u64 {
        self.next_seq.saturating_sub(1)
    }

    /// Highest sequence number acknowledged by the peer.
    pub fn last_acked_seq(&self) -> u64 {
        self.last_acked_seq
    }

    /// Number of sent chunks awaiting acknowledgement.
    pub fn in_flight(&self) -> u64 {
        self.last_sent_seq().saturating_sub(self.last_acked_seq)
    }

    /// Number of additional chunks that can be sent right now without waiting
    /// for another [`RemoteMessage::Ack`].
    pub fn available_credits(&self) -> u32 {
        let cap = u64::from(self.window);
        let avail = cap.saturating_sub(self.in_flight());
        u32::try_from(avail).unwrap_or(u32::MAX)
    }

    /// Returns `true` if at least one credit is available to send immediately.
    pub fn can_send(&self) -> bool {
        self.available_credits() > 0
    }

    /// Number of buffered chunks waiting for credits.
    pub fn queued_len(&self) -> usize {
        self.pending.len()
    }

    /// Attempts to consume one credit and allocate the next sequence number.
    /// Returns `None` when the window is full (`in_flight >= window`).
    pub fn try_take_seq(&mut self) -> Option<u64> {
        if !self.can_send() {
            return None;
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        Some(seq)
    }

    /// Updates the window size (e.g. on a renewed [`RemoteMessage::Subscribe`])
    /// and drains any queued chunks that now fit within the new window.
    pub fn set_window(&mut self, window: u32) -> Vec<SequencedChunk> {
        self.window = window;
        self.drain_ready()
    }

    /// Submits an outgoing chunk of terminal output.
    ///
    /// If credits are available and no earlier chunks are queued, returns
    /// `Some(SequencedChunk)` ready to transmit immediately. Otherwise buffers
    /// the chunk in FIFO order until [`Self::on_ack`] frees credits.
    pub fn push_chunk(
        &mut self,
        data: impl Into<String>,
        is_base64: bool,
    ) -> Option<SequencedChunk> {
        if self.pending.is_empty() {
            if let Some(seq) = self.try_take_seq() {
                return Some(SequencedChunk {
                    seq,
                    data: data.into(),
                    is_base64,
                });
            }
        }
        self.pending.push_back((data.into(), is_base64));
        None
    }

    /// Submits an outgoing chunk while capping the internal buffer to
    /// `max_queue` entries, dropping the oldest queued chunks if exceeded.
    ///
    /// Returns `(maybe_immediate_chunk, dropped_count)`.
    pub fn push_chunk_bounded(
        &mut self,
        data: impl Into<String>,
        is_base64: bool,
        max_queue: usize,
    ) -> (Option<SequencedChunk>, usize) {
        if let Some(chunk) = self.push_chunk(data, is_base64) {
            return (Some(chunk), 0);
        }
        let mut dropped = 0;
        while self.pending.len() > max_queue {
            self.pending.pop_front();
            dropped += 1;
        }
        (None, dropped)
    }

    /// Processes an incoming [`RemoteMessage::Ack`] for `seq` and drains any
    /// queued chunks now permitted by the freed credits.
    ///
    /// Duplicate or out-of-order acks (`seq <= last_acked_seq`) are ignored.
    /// Acks ahead of `last_sent_seq` are clamped to `last_sent_seq` so a
    /// misbehaving peer cannot fabricate extra credits.
    pub fn on_ack(&mut self, seq: u64) -> Vec<SequencedChunk> {
        let clamped = seq.min(self.last_sent_seq());
        if clamped > self.last_acked_seq {
            self.last_acked_seq = clamped;
        }
        self.drain_ready()
    }

    /// Drains queued chunks while credits are available.
    pub fn drain_ready(&mut self) -> Vec<SequencedChunk> {
        let mut out = Vec::new();
        while !self.pending.is_empty() && self.can_send() {
            if let (Some(seq), Some((data, is_base64))) =
                (self.try_take_seq(), self.pending.pop_front())
            {
                out.push(SequencedChunk {
                    seq,
                    data,
                    is_base64,
                });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_huge_queue_still_fits_and_says_what_was_cut() {
        let task = |id, text: String| RemoteQueueTask {
            id,
            workspace_id: "w".into(),
            text,
            truncated: false,
            target: None,
            state: "waiting".into(),
            session_id: None,
            started_at: None,
            finished_at: None,
        };
        let state = RemoteMessage::QueueState {
            tasks: vec![task(1, "\n".repeat(200_000)), task(2, "curto".into())],
            pause: None,
            agents: Vec::new(),
        };
        let fitted = fit_remote_message(state);
        assert!(serde_json::to_vec(&fitted).unwrap().len() <= MAX_REMOTE_MESSAGE_BYTES);
        let RemoteMessage::QueueState { tasks, .. } = fitted else {
            panic!("not a queue");
        };
        assert!(tasks[0].truncated && !tasks[1].truncated);
        assert_eq!(tasks[1].text, "curto");
    }

    #[test]
    fn flow_control_messages_roundtrip_in_version_2() {
        assert_eq!(PROTOCOL_VERSION, 2);
        assert_eq!(capabilities::FLOW_CONTROL, "flow_control");
        let id = || "r".to_string();
        for (message, tag) in [
            (
                RemoteMessage::FlowStart {
                    request_id: id(),
                    workspace_id: "w".into(),
                    task: "t".into(),
                    mode: Some("squad".into()),
                    agent: Some("claude".into()),
                    max_cost_micros: Some(1),
                    max_tokens: Some(2),
                    max_nodes: Some(3),
                },
                "flow_start",
            ),
            (
                RemoteMessage::FlowStarted {
                    request_id: id(),
                    run_id: Some("run".into()),
                    ok: true,
                    error: None,
                },
                "flow_started",
            ),
            (
                RemoteMessage::FlowControl {
                    request_id: id(),
                    run_id: "run".into(),
                    action: FlowControlAction::Rerun,
                    node_id: Some("a".into()),
                },
                "flow_control",
            ),
            (
                RemoteMessage::FlowControlAck {
                    request_id: id(),
                    run_id: "run".into(),
                    ok: false,
                    error: Some(flow_errors::NOT_RUNNING.into()),
                },
                "flow_control_ack",
            ),
            (
                RemoteMessage::ReadFlowNode {
                    request_id: id(),
                    run_id: "run".into(),
                    node_id: "a".into(),
                },
                "read_flow_node",
            ),
            (
                node_details("done".into(), vec![file("src/lib.rs")]),
                "flow_node_details",
            ),
            (
                RemoteMessage::ReadFlowDiff {
                    request_id: id(),
                    run_id: "run".into(),
                    node_id: "a".into(),
                },
                "read_flow_diff",
            ),
            (
                RemoteMessage::FlowDiff {
                    request_id: id(),
                    run_id: "run".into(),
                    node_id: "a".into(),
                    commit: Some("abc1234".into()),
                    diff: "+x".into(),
                    truncated: false,
                    error: None,
                },
                "flow_diff",
            ),
        ] {
            let json = serde_json::to_value(&message).unwrap();
            assert_eq!(json["type"], tag);
            assert!(json.get("skip_permissions").is_none());
            let back: RemoteMessage = serde_json::from_value(json).unwrap();
            assert_eq!(back, message);
        }
        for (action, text) in [
            (FlowControlAction::ApprovePlan, "approve_plan"),
            (FlowControlAction::Stop, "stop"),
            (FlowControlAction::Rerun, "rerun"),
        ] {
            assert_eq!(serde_json::to_value(action).unwrap(), text);
        }
    }

    #[test]
    fn flow_control_tolerates_other_versions_and_never_takes_skip_permissions() {
        let with_skip = r#"{"type":"flow_start","request_id":"r","workspace_id":"w","task":"t",
            "skip_permissions":true,"later":1}"#;
        let message: RemoteMessage = serde_json::from_str(with_skip).unwrap();
        assert_eq!(
            message,
            RemoteMessage::FlowStart {
                request_id: "r".into(),
                workspace_id: "w".into(),
                task: "t".into(),
                mode: None,
                agent: None,
                max_cost_micros: None,
                max_tokens: None,
                max_nodes: None,
            }
        );
        let json = serde_json::to_string(&message).unwrap();
        assert!(!json.contains("skip_permissions"), "{json}");
        let newer = r#"{"type":"flow_control","run_id":"run","action":"pause"}"#;
        let RemoteMessage::FlowControl { action, .. } = serde_json::from_str(newer).unwrap() else {
            panic!("not a control");
        };
        assert_eq!(action, FlowControlAction::Unknown);
    }

    fn file(path: &str) -> FlowNodeFileStat {
        FlowNodeFileStat {
            path: path.into(),
            additions: 1,
            deletions: 0,
        }
    }

    fn node_details(text: String, files: Vec<FlowNodeFileStat>) -> RemoteMessage {
        RemoteMessage::FlowNodeDetails(Box::new(FlowNodeDetails {
            request_id: "r".into(),
            run_id: "run".into(),
            node_id: "a".into(),
            title: text.clone(),
            status: "done".into(),
            role: Some("coder".into()),
            agent: Some("claude".into()),
            summary: Some(text.clone()),
            verdict: None,
            commit: None,
            files,
            tests: Some(text.clone()),
            output: Some(format!("{text}END")),
            error: Some(text),
            truncated: false,
        }))
    }

    #[test]
    fn huge_flow_node_and_diff_are_cut_and_say_so() {
        let huge = "\u{1}\n\"".repeat(100_000);
        let files = (0..5000).map(|n| file(&format!("src/{n}.rs"))).collect();
        let fitted = fit_remote_message(node_details(huge.clone(), files));
        assert!(json_len(&fitted) <= MAX_REMOTE_MESSAGE_BYTES);
        let RemoteMessage::FlowNodeDetails(details) = fitted else {
            panic!("not the details");
        };
        let FlowNodeDetails {
            output,
            files,
            truncated,
            ..
        } = *details;
        assert!(truncated && !files.is_empty() && files.len() < 5000);
        assert!(output.is_some_and(|o| o.ends_with("END")));

        let fitted = fit_remote_message(RemoteMessage::FlowDiff {
            request_id: "r".into(),
            run_id: "run".into(),
            node_id: "a".into(),
            commit: None,
            diff: huge,
            truncated: false,
            error: None,
        });
        assert!(json_len(&fitted) <= MAX_REMOTE_MESSAGE_BYTES);
        assert!(matches!(
            fitted,
            RemoteMessage::FlowDiff {
                truncated: true,
                ..
            }
        ));
    }

    #[test]
    fn flow_messages_extend_version_2_without_breaking_it() {
        assert_eq!(PROTOCOL_VERSION, 2);
        let metrics = SessionMetrics::new("s", "w", Some("claude"));
        for (message, tag) in [
            (RemoteMessage::WatchFlow, "watch_flow"),
            (RemoteMessage::UnwatchFlow, "unwatch_flow"),
            (
                RemoteMessage::FlowState {
                    view: FlowView::default(),
                    truncated: true,
                },
                "flow_state",
            ),
            (
                RemoteMessage::RequestSessionMetrics,
                "request_session_metrics",
            ),
            (
                RemoteMessage::SessionMetrics {
                    sessions: vec![metrics],
                    truncated: false,
                },
                "session_metrics",
            ),
        ] {
            let json = serde_json::to_value(&message).unwrap();
            assert_eq!(json["type"], tag);
            let back: RemoteMessage = serde_json::from_value(json).unwrap();
            assert_eq!(back, message);
        }
        // Fields a peer does not send, or that this version does not know.
        assert_eq!(
            serde_json::from_str::<RemoteMessage>(r#"{"type":"flow_state","later":1}"#).unwrap(),
            RemoteMessage::FlowState {
                view: FlowView::default(),
                truncated: false,
            }
        );
        assert_eq!(
            serde_json::from_str::<RemoteMessage>(r#"{"type":"session_metrics"}"#).unwrap(),
            RemoteMessage::SessionMetrics {
                sessions: Vec::new(),
                truncated: false,
            }
        );
    }

    #[test]
    fn huge_flow_messages_are_cut_and_say_so() {
        let agent = |n: usize| crate::FlowAgentSummary {
            session_id: n.to_string(),
            title: "🚀\n".repeat(50),
            metrics: Some(SessionMetrics::new(&n.to_string(), "w", Some("claude"))),
            ..Default::default()
        };
        let view = FlowView {
            agents: (0..2000).map(agent).collect(),
            ..FlowView::default()
        };
        let sessions = view.session_metrics();
        for message in [
            RemoteMessage::FlowState {
                view,
                truncated: false,
            },
            RemoteMessage::SessionMetrics {
                sessions,
                truncated: false,
            },
        ] {
            let fitted = fit_remote_message(message);
            assert!(json_len(&fitted) <= MAX_FLOW_STATE_BYTES);
            let (kept, truncated) = match fitted {
                RemoteMessage::FlowState { view, truncated } => (view.agents.len(), truncated),
                RemoteMessage::SessionMetrics {
                    sessions,
                    truncated,
                } => (sessions.len(), truncated),
                other => panic!("{other:?}"),
            };
            assert!(truncated && kept > 0 && kept < 2000);
        }
    }

    #[test]
    fn hello_without_version_fields_still_deserializes() {
        let json = r#"{"type":"hello","version":2,"device_name":"Old","capabilities":["server"]}"#;
        let hello: RemoteMessage = serde_json::from_str(json).unwrap();
        assert!(matches!(
            &hello,
            RemoteMessage::Hello {
                app_version: None,
                host_kind: None,
                ..
            }
        ));
        let value = serde_json::to_value(&hello).unwrap();
        assert!(value.get("app_version").is_none());
        assert!(value.get("host_kind").is_none());
    }

    #[test]
    fn newer_version_compares_numeric_components() {
        assert!(is_newer_version("0.103.0", "0.104.0"));
        assert!(is_newer_version("0.9.9", "0.10.0"));
        assert!(is_newer_version("v1.2.3", "V1.2.4"));
        assert!(is_newer_version("1.9.9", "2.0.0"));
        assert!(!is_newer_version("1.2.3", "1.2.3"));
        assert!(!is_newer_version("1.2.4", "1.2.3"));
        assert!(!is_newer_version("1.2.3", "1.2.3-rc.1"));
        assert!(is_newer_version("1.2.3+build", "1.2.4-rc.1"));
    }

    #[test]
    fn newer_version_rejects_invalid_strings() {
        for invalid in [
            "", "v", "1.2", "1.2.3.4", "a.b.c", "1..3", "1.+2.3", "latest",
        ] {
            assert!(!is_newer_version("1.0.0", invalid), "{invalid:?}");
            assert!(!is_newer_version(invalid, "9.0.0"), "{invalid:?}");
        }
    }

    #[test]
    fn serde_round_trip_all_remote_messages() {
        let samples = vec![
            RemoteMessage::Hello {
                version: PROTOCOL_VERSION,
                device_name: "iPhone do Caio".to_string(),
                capabilities: vec![capabilities::SERVER.to_string()],
                app_version: Some("1.2.3".to_string()),
                host_kind: Some("server".to_string()),
            },
            RemoteMessage::Ping { nonce: 42 },
            RemoteMessage::Pong { nonce: 42 },
            RemoteMessage::ListWorkspaces,
            RemoteMessage::Workspaces {
                workspaces: vec![RemoteWorkspaceSummary {
                    id: "ws-1".to_string(),
                    name: "orbit".to_string(),
                    path: "/home/node/workspace/orbit".to_string(),
                    sessions: vec![
                        RemoteSessionSummary {
                            id: "sess-1".to_string(),
                            title: "PowerShell".to_string(),
                            kind: RemoteSessionKind::Shell,
                            status: RemoteAgentStatus::Idle,
                            finished: false,
                        },
                        RemoteSessionSummary {
                            id: "sess-2".to_string(),
                            title: "claude".to_string(),
                            kind: RemoteSessionKind::Agent,
                            status: RemoteAgentStatus::AwaitingApproval,
                            finished: false,
                        },
                    ],
                    hidden: true,
                }],
            },
            RemoteMessage::AgentStatus {
                session_id: "sess-2".to_string(),
                status: RemoteAgentStatus::AwaitingInput,
                detail: Some("Confirm git push?".to_string()),
                title: Some("Fix the login".to_string()),
                finished: true,
            },
            RemoteMessage::AgentStatus {
                session_id: "sess-2".to_string(),
                status: RemoteAgentStatus::Done,
                detail: None,
                title: None,
                finished: false,
            },
            RemoteMessage::Subscribe {
                session_id: "sess-1".to_string(),
                window: 16,
            },
            RemoteMessage::Ack {
                session_id: "sess-1".to_string(),
                seq: 12,
            },
            RemoteMessage::TerminalOutput {
                session_id: "sess-1".to_string(),
                seq: 13,
                data: "hello world\n".to_string(),
                is_base64: false,
            },
            RemoteMessage::TerminalOutput {
                session_id: "sess-1".to_string(),
                seq: 14,
                data: "G1szMm1vaxtbMG0=".to_string(),
                is_base64: true,
            },
            RemoteMessage::Input {
                session_id: "sess-1".to_string(),
                data: "cargo test\n".to_string(),
            },
            RemoteMessage::ApprovalRequest {
                id: "apr-1".to_string(),
                session_id: "sess-2".to_string(),
                summary: "Run rm -rf target".to_string(),
                ask: None,
            },
            RemoteMessage::ApprovalRequest {
                id: "apr-3".to_string(),
                session_id: "sess-2".to_string(),
                summary: "Loja fez uma pergunta: Qual banco?".to_string(),
                ask: Some(RemoteAsk {
                    kind: AskKind::Question,
                    tab: "Loja".to_string(),
                    wants: "fez uma pergunta".to_string(),
                    subject: "Qual banco?".to_string(),
                    detail: String::new(),
                    cut: true,
                    questions: vec![AskQuestion {
                        question: "Qual banco?".to_string(),
                        options: vec![crate::agent_hooks::AskOption {
                            label: "SQLite".to_string(),
                            description: "simples".to_string(),
                        }],
                        multi_select: true,
                    }],
                }),
            },
            RemoteMessage::ApprovalResolved {
                id: "apr-3".to_string(),
            },
            RemoteMessage::ApprovalDecision {
                id: "apr-1".to_string(),
                approve: true,
                reason: None,
                answers: Vec::new(),
            },
            RemoteMessage::ApprovalDecision {
                id: "apr-2".to_string(),
                approve: false,
                reason: Some("Too risky".to_string()),
                answers: Vec::new(),
            },
            RemoteMessage::ApprovalDecision {
                id: "apr-3".to_string(),
                approve: true,
                reason: None,
                answers: vec!["SQLite".to_string()],
            },
            RemoteMessage::StartAgent {
                workspace_id: "ws-1".to_string(),
                prompt: "Fix failing clippy lint".to_string(),
                provider: Some("claude".to_string()),
                skip_permissions: true,
                model: None,
                isolate: false,
            },
            RemoteMessage::StartAgent {
                workspace_id: "ws-1".to_string(),
                prompt: "Run tests".to_string(),
                provider: None,
                skip_permissions: false,
                model: None,
                isolate: false,
            },
            RemoteMessage::StartAgent {
                workspace_id: "ws-1".to_string(),
                prompt: String::new(),
                provider: None,
                skip_permissions: false,
                model: None,
                isolate: false,
            },
            RemoteMessage::StartAgent {
                workspace_id: "ws-1".to_string(),
                prompt: String::new(),
                provider: Some("claude".to_string()),
                skip_permissions: false,
                model: Some("opus".to_string()),
                isolate: true,
            },
            RemoteMessage::ListAgentOptions {
                workspace_id: "ws-1".to_string(),
            },
            RemoteMessage::AgentOptions {
                workspace_id: "ws-1".to_string(),
                agents: vec![
                    RemoteAgentChoice {
                        agent: "claude".to_string(),
                        models: vec!["opus".to_string()],
                        default_model: Some("opus".to_string()),
                    },
                    RemoteAgentChoice {
                        agent: "agy".to_string(),
                        ..RemoteAgentChoice::default()
                    },
                ],
                worktree: Some(false),
            },
            RemoteMessage::StartTerminal {
                workspace_id: "ws-1".to_string(),
            },
            RemoteMessage::ReadChat {
                session_id: "sess-2".to_string(),
                revision: Some("abc".to_string()),
            },
            RemoteMessage::Chat {
                session_id: "sess-2".to_string(),
                revision: Some("abd".to_string()),
                items: Some(vec![
                    RemoteChatItem::User {
                        text: "Corrige o parser".to_string(),
                        cut: false,
                    },
                    RemoteChatItem::Actions {
                        actions: vec![RemoteChatAction {
                            what: "run".to_string(),
                            subject: "cargo test".to_string(),
                            failed: true,
                        }],
                        more: 2,
                    },
                    RemoteChatItem::Agent {
                        text: "Pronto".to_string(),
                        cut: true,
                    },
                ]),
                earlier: true,
            },
            RemoteMessage::Chat {
                session_id: "sess-2".to_string(),
                revision: None,
                items: None,
                earlier: false,
            },
            RemoteMessage::SessionStarted {
                session_id: "sess-9".to_string(),
            },
            RemoteMessage::Resize {
                session_id: "sess-1".to_string(),
                cols: 120,
                rows: 40,
            },
            RemoteMessage::ReleaseSize {
                session_id: "sess-1".to_string(),
            },
            RemoteMessage::OpenShell {
                workspace_id: "ws-1".to_string(),
                cols: Some(120),
                rows: Some(40),
            },
            RemoteMessage::SessionOpened {
                session_id: "sess-10".to_string(),
            },
            RemoteMessage::CloseSession {
                session_id: "sess-10".to_string(),
            },
            RemoteMessage::CreateWorkspace {
                name: "demo".to_string(),
                path: "/srv/projects/demo".to_string(),
            },
            RemoteMessage::AccessLog { limit: Some(25) },
            RemoteMessage::AccessLogResult {
                entries: vec!["2026-12-20T00:00:00Z pair dev-1".to_string()],
            },
            RemoteMessage::ListOrchestratorRuns { limit: Some(20) },
            RemoteMessage::ListOrchestratorRuns { limit: None },
            RemoteMessage::OrchestratorRuns {
                runs: vec![RemoteOrchestratorRun {
                    id: "run-1".to_string(),
                    task: "Refatorar parser".to_string(),
                    provider: "claude".to_string(),
                    started_at: "2026-12-11T10:00:00-03:00".to_string(),
                    finished_at: None,
                    stopped: false,
                    status: "failed".to_string(),
                    subtasks: vec![
                        RemoteSubtask {
                            id: "a".to_string(),
                            title: "Ler".to_string(),
                            tier: "light".to_string(),
                            state: RemoteSubtaskState::Done,
                            depends_on: vec![],
                        },
                        RemoteSubtask {
                            id: "b".to_string(),
                            title: "Editar".to_string(),
                            tier: "heavy".to_string(),
                            state: RemoteSubtaskState::Running,
                            depends_on: vec!["a".to_string()],
                        },
                    ],
                }],
            },
            RemoteMessage::OrchestratorRuns { runs: vec![] },
            RemoteMessage::Error {
                code: error_codes::SESSION_NOT_FOUND.to_string(),
                message: "Session does not exist".to_string(),
            },
        ];

        for msg in samples {
            let json = serde_json::to_string(&msg).expect("serialize RemoteMessage");
            let value: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
            assert!(
                value.get("type").and_then(|v| v.as_str()).is_some(),
                "missing type tag in {json}"
            );
            let decoded: RemoteMessage =
                serde_json::from_str(&json).expect("deserialize RemoteMessage");
            assert_eq!(decoded, msg);
        }
    }

    #[test]
    fn serde_json_tag_and_optional_fields_match_wire_contract() {
        let out = RemoteMessage::TerminalOutput {
            session_id: "s1".to_string(),
            seq: 1,
            data: "hi".to_string(),
            is_base64: false,
        };
        let v = serde_json::to_value(&out).unwrap();
        assert_eq!(v["type"], "terminal_output");
        assert_eq!(v["session_id"], "s1");
        assert_eq!(v["seq"], 1);
        assert_eq!(v["data"], "hi");
        assert!(v.get("is_base64").is_none());

        let decision = RemoteMessage::ApprovalDecision {
            id: "a1".to_string(),
            approve: true,
            reason: None,
            answers: Vec::new(),
        };
        let dv = serde_json::to_value(&decision).unwrap();
        assert_eq!(dv["type"], "approval_decision");
        assert!(dv.get("reason").is_none());

        // Decoding without optional fields works.
        let parsed: RemoteMessage =
            serde_json::from_str(r#"{"type":"start_agent","workspace_id":"w1","prompt":"go"}"#)
                .unwrap();
        assert_eq!(
            parsed,
            RemoteMessage::StartAgent {
                workspace_id: "w1".to_string(),
                prompt: "go".to_string(),
                provider: None,
                skip_permissions: false,
                model: None,
                isolate: false,
            }
        );

        // v1 Hello without capabilities deserializes cleanly and omits empty capabilities.
        let v1_hello: RemoteMessage =
            serde_json::from_str(r#"{"type":"hello","version":1,"device_name":"Phone"}"#).unwrap();
        assert_eq!(
            v1_hello,
            RemoteMessage::Hello {
                version: 1,
                device_name: "Phone".to_string(),
                capabilities: Vec::new(),
                app_version: None,
                host_kind: None,
            }
        );
        let hv = serde_json::to_value(&v1_hello).unwrap();
        assert!(hv.get("capabilities").is_none());
    }

    #[test]
    fn protocol_v2_size_and_allowed_roots_validation() {
        assert_eq!(validate_remote_size(80, 24).unwrap(), (80, 24));
        assert_eq!(validate_remote_size(20, 5).unwrap(), (20, 5));
        assert_eq!(validate_remote_size(500, 200).unwrap(), (500, 200));
        assert!(validate_remote_size(19, 24).is_err());
        assert!(validate_remote_size(501, 24).is_err());
        assert!(validate_remote_size(80, 4).is_err());
        assert!(validate_remote_size(80, 201).is_err());

        let base = std::env::temp_dir().join(format!("orbit-allowed-roots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let allowed = base.join("projects");
        let child = allowed.join("app");
        let outside = base.join("secret");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        assert!(
            validate_allowed_path(child.to_str().unwrap(), std::slice::from_ref(&allowed)).is_ok()
        );
        assert!(
            validate_allowed_path(outside.to_str().unwrap(), std::slice::from_ref(&allowed))
                .is_err()
        );
        assert!(validate_allowed_path(
            &format!("{}/../secret", allowed.display()),
            std::slice::from_ref(&allowed)
        )
        .is_err());
        #[cfg(unix)]
        {
            let link = allowed.join("escape");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert!(
                validate_allowed_path(link.to_str().unwrap(), std::slice::from_ref(&allowed))
                    .is_err()
            );
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn orchestrator_messages_match_wire_contract() {
        let parsed: RemoteMessage =
            serde_json::from_str(r#"{"type":"list_orchestrator_runs"}"#).unwrap();
        assert_eq!(parsed, RemoteMessage::ListOrchestratorRuns { limit: None });
        let parsed: RemoteMessage =
            serde_json::from_str(r#"{"type":"list_orchestrator_runs","limit":5}"#).unwrap();
        assert_eq!(
            parsed,
            RemoteMessage::ListOrchestratorRuns { limit: Some(5) }
        );

        // Optional fields may be omitted by older/newer peers.
        let parsed: RemoteMessage = serde_json::from_str(
            r#"{"type":"orchestrator_runs","runs":[{"id":"r","task":"t","provider":"codex",
                "started_at":"2026-12-11T10:00:00Z","status":"ok",
                "subtasks":[{"id":"a","title":"x","tier":"light","state":"skipped"}]}]}"#,
        )
        .unwrap();
        let RemoteMessage::OrchestratorRuns { runs } = parsed else {
            panic!("wrong variant");
        };
        assert_eq!(runs[0].finished_at, None);
        assert!(!runs[0].stopped);
        assert_eq!(runs[0].subtasks[0].state, RemoteSubtaskState::Skipped);
        assert!(runs[0].subtasks[0].depends_on.is_empty());

        let v = serde_json::to_value(RemoteMessage::OrchestratorRuns { runs }).unwrap();
        assert_eq!(v["type"], "orchestrator_runs");
        assert_eq!(v["runs"][0]["subtasks"][0]["state"], "skipped");
    }

    #[test]
    fn orchestrator_record_conversion() {
        use crate::orchestrator_plan::TaskTier;
        let sub = |id: &str, state: SubtaskState, deps: &[&str]| SubtaskRecord {
            id: id.to_string(),
            title: format!("t-{id}"),
            tier: TaskTier::Standard,
            model: "sonnet".to_string(),
            changes_code: false,
            state,
            output_tail: None,
            duration_ms: None,
            start_ms: None,
            depends_on: deps.iter().map(|d| d.to_string()).collect(),
            reason: String::new(),
            provider: None,
            usage: None,
            outcome: None,
            role: None,
            reviews: None,
            review_rounds: 0,
        };
        let mut rec = OrchestratorRunRecord {
            id: "run-9".to_string(),
            task: "Tarefa".to_string(),
            provider: "agy".to_string(),
            started_at: "2026-12-11T10:00:00Z".to_string(),
            finished_at: Some("2026-12-11T10:05:00Z".to_string()),
            summary: Some("ok".to_string()),
            subtasks: vec![
                sub("a", SubtaskState::Done, &[]),
                sub("b", SubtaskState::Done, &["a"]),
            ],
            stopped: false,
            advisor: None,
        };
        let run = RemoteOrchestratorRun::from(&rec);
        assert_eq!(run.status, "ok");
        assert_eq!(run.subtasks[1].tier, "standard");
        assert_eq!(run.subtasks[1].depends_on, vec!["a".to_string()]);
        assert_eq!(run.finished_at.as_deref(), Some("2026-12-11T10:05:00Z"));

        rec.subtasks[1].state = SubtaskState::Failed;
        assert_eq!(RemoteOrchestratorRun::from(&rec).status, "failed");
        rec.stopped = true;
        let run = RemoteOrchestratorRun::from(&rec);
        assert_eq!(run.status, "stopped");
        assert!(run.stopped);

        for (core, wire) in [
            (SubtaskState::Pending, "pending"),
            (SubtaskState::Running, "running"),
            (SubtaskState::Done, "done"),
            (SubtaskState::Failed, "failed"),
            (SubtaskState::Skipped, "skipped"),
            (SubtaskState::Attention, "failed"),
        ] {
            let remote = RemoteSubtaskState::from(core);
            assert_eq!(serde_json::to_value(remote).unwrap(), wire);
        }
    }

    #[test]
    fn status_and_kind_conversions() {
        assert_eq!(
            RemoteSessionKind::from(SessionKind::Shell),
            RemoteSessionKind::Shell
        );
        assert_eq!(
            RemoteSessionKind::from(SessionKind::Agent),
            RemoteSessionKind::Agent
        );
        assert_eq!(
            RemoteAgentStatus::from(AgentStatus::Idle),
            RemoteAgentStatus::Idle
        );
        assert_eq!(
            RemoteAgentStatus::from(AgentStatus::Running),
            RemoteAgentStatus::Running
        );
        assert_eq!(
            RemoteAgentStatus::from(AgentStatus::WaitingInput),
            RemoteAgentStatus::AwaitingInput
        );
        assert_eq!(
            RemoteAgentStatus::from(AgentStatus::Exited),
            RemoteAgentStatus::Done
        );
    }

    #[test]
    fn credit_window_enforces_limit_and_drains_on_ack() {
        let mut win = CreditWindow::new(2);
        assert_eq!(win.available_credits(), 2);
        assert_eq!(win.in_flight(), 0);

        let c1 = win.push_chunk("chunk-1", false).unwrap();
        let c2 = win.push_chunk("chunk-2", false).unwrap();
        assert_eq!(c1.seq, 1);
        assert_eq!(c2.seq, 2);
        assert_eq!(win.in_flight(), 2);
        assert_eq!(win.available_credits(), 0);
        assert!(!win.can_send());

        // Window is full: chunks 3, 4, 5 are queued.
        assert!(win.push_chunk("chunk-3", false).is_none());
        assert!(win.push_chunk("chunk-4", true).is_none());
        assert!(win.push_chunk("chunk-5", false).is_none());
        assert_eq!(win.queued_len(), 3);

        // Ack 1 frees 1 credit -> drains chunk-3 only.
        let drained = win.on_ack(1);
        assert_eq!(
            drained,
            vec![SequencedChunk {
                seq: 3,
                data: "chunk-3".to_string(),
                is_base64: false,
            }]
        );
        assert_eq!(win.in_flight(), 2);
        assert_eq!(win.queued_len(), 2);

        // Duplicate / stale ack must not free extra credits.
        assert!(win.on_ack(1).is_empty());
        assert!(win.on_ack(0).is_empty());
        assert_eq!(win.in_flight(), 2);

        // Cumulative ack 3 frees 2 credits -> drains chunk-4 and chunk-5.
        let drained = win.on_ack(3);
        assert_eq!(drained.len(), 2);
        assert_eq!(drained[0].seq, 4);
        assert!(drained[0].is_base64);
        assert_eq!(drained[1].seq, 5);
        assert_eq!(win.queued_len(), 0);
        assert_eq!(win.in_flight(), 2);

        // Future ack beyond last_sent_seq (5) is clamped to 5.
        assert!(win.on_ack(999).is_empty());
        assert_eq!(win.last_acked_seq(), 5);
        assert_eq!(win.in_flight(), 0);
        assert_eq!(win.available_credits(), 2);
    }

    #[test]
    fn credit_window_zero_blocks_until_resized() {
        let mut win = CreditWindow::new(0);
        assert!(!win.can_send());
        assert!(win.try_take_seq().is_none());
        assert!(win.push_chunk("a", false).is_none());
        assert!(win.push_chunk("b", false).is_none());
        assert_eq!(win.queued_len(), 2);

        let drained = win.set_window(1);
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].seq, 1);
        assert_eq!(drained[0].data, "a");
        assert_eq!(win.queued_len(), 1);
    }

    #[test]
    fn credit_window_bounded_queue_drops_oldest() {
        let mut win = CreditWindow::new(1);
        let (first, dropped) = win.push_chunk_bounded("live", false, 2);
        assert!(first.is_some());
        assert_eq!(dropped, 0);

        assert_eq!(win.push_chunk_bounded("q1", false, 2), (None, 0));
        assert_eq!(win.push_chunk_bounded("q2", false, 2), (None, 0));
        assert_eq!(win.push_chunk_bounded("q3", false, 2), (None, 1));
        assert_eq!(win.queued_len(), 2);

        let drained = win.on_ack(1);
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].data, "q2");
        assert_eq!(drained[0].seq, 2);
    }

    #[test]
    fn remote_files_roundtrip_and_path_traversal_blocked() {
        let req = RemoteMessage::ListDir {
            workspace_id: "ws-1".into(),
            path: "src".into(),
        };
        let json = serde_json::to_string(&req).unwrap();
        assert!(json.contains("\"type\":\"list_dir\""));
        assert_eq!(serde_json::from_str::<RemoteMessage>(&json).unwrap(), req);

        assert!(sanitize_relative_path("../etc/passwd").is_err());
        assert!(sanitize_relative_path("/etc/passwd").is_err());
        assert!(sanitize_relative_path("a/../../b").is_err());
        assert!(sanitize_relative_path("a\0b").is_err());
        assert_eq!(
            sanitize_relative_path("./src/lib.rs").unwrap(),
            "src/lib.rs"
        );
        assert_eq!(sanitize_relative_path("").unwrap(), "");
    }

    #[test]
    fn list_and_read_workspace_files_and_detect_binary() {
        let base = std::env::temp_dir().join(format!("orbit-remote-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("src")).unwrap();
        std::fs::create_dir_all(base.join(".git")).unwrap();
        std::fs::write(base.join("README.md"), "# Orbit\nhello\n").unwrap();
        std::fs::write(base.join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(base.join("img.bin"), [0u8, 1, 2, 3, 0, 255]).unwrap();

        let (rel, entries, truncated) = list_workspace_dir(&base, "").unwrap();
        assert_eq!(rel, "");
        assert!(!truncated);
        // .git must be hidden; folders sorted before files.
        assert!(!entries.iter().any(|e| e.name == ".git"));
        assert!(entries[0].is_dir && entries[0].name == "src");

        let (path, content, size, trunc, bin) = read_workspace_file(&base, "src/main.rs").unwrap();
        assert_eq!(path, "src/main.rs");
        assert_eq!(content, "fn main() {}\n");
        assert_eq!(size, 13);
        assert!(!trunc && !bin);

        let (_, bin_content, _, _, is_bin) = read_workspace_file(&base, "img.bin").unwrap();
        assert!(is_bin);
        assert!(bin_content.is_empty());

        assert!(read_workspace_file(&base, "src").is_err());
        assert!(read_workspace_file(&base, "../outside").is_err());

        #[cfg(unix)]
        {
            let outside = std::env::temp_dir()
                .join(format!("orbit-remote-outside-{}.txt", std::process::id()));
            std::fs::write(&outside, "secret").unwrap();
            let link = base.join("escape.txt");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert!(read_workspace_file(&base, "escape.txt").is_err());
            let _ = std::fs::remove_file(&outside);
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn remote_git_status_diff_stage_commit_log_and_refs() {
        let base = std::env::temp_dir().join(format!("orbit-remote-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        // Non-repo returns is_repo: false cleanly.
        let non_repo = git_workspace_status(&base, "ws-1".into());
        assert!(matches!(
            non_repo,
            RemoteMessage::GitStatusResult { is_repo: false, .. }
        ));

        let run_git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(&base)
                .args(args)
                .output()
                .expect("run git");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run_git(&["init", "-b", "main"]);
        run_git(&["config", "user.name", "Orbit Test"]);
        run_git(&["config", "user.email", "orbit@example.com"]);
        std::fs::write(base.join("README.md"), "# Orbit\n").unwrap();
        run_git(&["add", "README.md"]);
        run_git(&["commit", "-m", "chore: initial commit"]);

        // Modify README + add untracked file.
        std::fs::write(base.join("README.md"), "# Orbit\nv2\n").unwrap();
        std::fs::write(base.join("notes.txt"), "hello\n").unwrap();

        let RemoteMessage::GitStatusResult {
            is_repo,
            root,
            branch,
            unstaged,
            untracked,
            staged,
            ..
        } = git_workspace_status(&base, "ws-1".into())
        else {
            panic!("expected GitStatusResult");
        };
        assert!(is_repo);
        let root = PathBuf::from(root.expect("paths start somewhere"));
        assert_eq!(root.canonicalize().unwrap(), base.canonicalize().unwrap());
        assert_eq!(branch.as_deref(), Some("main"));
        assert_eq!(unstaged.len(), 1);
        assert_eq!(unstaged[0].path, "README.md");
        assert_eq!(untracked.len(), 1);
        assert_eq!(untracked[0].path, "notes.txt");
        assert!(staged.is_empty());

        // Diff unstaged README.
        let RemoteMessage::GitDiffResult {
            additions, lines, ..
        } = git_workspace_diff(&base, "ws-1".into(), "README.md", "unstaged", None, None)
        else {
            panic!("expected GitDiffResult");
        };
        assert_eq!(additions, 1);
        assert!(lines.iter().any(|l| l.kind == "added" && l.text == "v2"));

        // Stage README and commit.
        let stage_msgs = git_workspace_stage(&base, "ws-1".into(), Some("README.md"), true);
        assert!(matches!(
            stage_msgs.last(),
            Some(RemoteMessage::GitStatusResult { staged, .. }) if staged.len() == 1
        ));

        let commit_msgs = git_workspace_commit(&base, "ws-1".into(), "docs: update readme", false);
        assert!(matches!(
            commit_msgs.first(),
            Some(RemoteMessage::GitOpResult { ok: true, .. })
        ));

        // Secret detection blocks commit unless forced.
        std::fs::write(
            base.join("secret.txt"),
            "token = ghp_1234567890abcdefghijklmnopqrstuvwxyz1234\n",
        )
        .unwrap();
        let _ = git_workspace_stage(&base, "ws-1".into(), Some("secret.txt"), true);
        let blocked = git_workspace_commit(&base, "ws-1".into(), "oops", false);
        assert!(matches!(
            blocked.first(),
            Some(RemoteMessage::GitOpResult {
                ok: false,
                secret_warning: true,
                ..
            })
        ));
        let _ = git_workspace_stage(&base, "ws-1".into(), Some("secret.txt"), false);

        // Log + branch graph.
        let RemoteMessage::GitLogResult {
            commits, max_lanes, ..
        } = git_workspace_log(&base, "ws-1".into(), Some(10))
        else {
            panic!("expected GitLogResult");
        };
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].subject, "docs: update readme");
        assert!(max_lanes >= 1);
        assert!(commits[0]
            .refs
            .iter()
            .any(|r| r.name == "main" && r.is_head));

        // Commit files + commit diff.
        let head_oid = commits[0].oid.clone();
        let RemoteMessage::GitCommitFilesResult { files, .. } =
            git_workspace_commit_files(&base, "ws-1".into(), &head_oid)
        else {
            panic!("expected GitCommitFilesResult");
        };
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "README.md");

        let cdiff = git_workspace_diff(
            &base,
            "ws-1".into(),
            "README.md",
            "commit",
            None,
            Some(&head_oid),
        );
        assert!(matches!(
            cdiff,
            RemoteMessage::GitDiffResult { additions: 1, .. }
        ));

        // Refs + branch checkout.
        run_git(&["branch", "feat/demo"]);
        let RemoteMessage::GitRefsResult {
            head_branch,
            locals,
            ..
        } = git_workspace_refs(&base, "ws-1".into())
        else {
            panic!("expected GitRefsResult");
        };
        assert_eq!(head_branch.as_deref(), Some("main"));
        assert!(locals.iter().any(|b| b.name == "feat/demo"));

        let switched = git_workspace_checkout(&base, "ws-1".into(), "feat/demo", false);
        assert!(matches!(
            switched.first(),
            Some(RemoteMessage::GitOpResult { ok: true, .. })
        ));

        // Round-trip serialization of new variants.
        for msg in [
            RemoteMessage::GitStatus {
                workspace_id: "ws-1".into(),
            },
            RemoteMessage::GitSync {
                workspace_id: "ws-1".into(),
                op: "fetch".into(),
            },
            RemoteMessage::GitCheckout {
                workspace_id: "ws-1".into(),
                branch: "main".into(),
                is_remote: false,
            },
        ] {
            let s = serde_json::to_string(&msg).unwrap();
            assert_eq!(serde_json::from_str::<RemoteMessage>(&s).unwrap(), msg);
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn large_files_and_diffs_are_cut_to_fit_one_relay_frame() {
        let json_len = |message: &RemoteMessage| serde_json::to_vec(message).unwrap().len();
        let small = RemoteMessage::Ping { nonce: 1 };
        assert_eq!(fit_remote_message(small.clone()), small);

        // Quotes and line breaks take two bytes inside JSON.
        let file = fit_remote_message(RemoteMessage::FileContent {
            workspace_id: "ws".into(),
            path: "a.json".into(),
            content: "\"é\"\n".repeat(50_000),
            size: 250_000,
            truncated: false,
            binary: false,
        });
        assert!(json_len(&file) <= MAX_REMOTE_MESSAGE_BYTES);
        let RemoteMessage::FileContent {
            content, truncated, ..
        } = file
        else {
            panic!("expected FileContent");
        };
        assert!(truncated && content.len() > 100_000);

        let line = |text: String| RemoteDiffLine {
            kind: "added".into(),
            old_no: None,
            new_no: Some(1),
            text,
        };
        let mut lines = vec![line("x".repeat(1_000_000))];
        lines.extend((0..700).map(|_| line("y".repeat(500))));
        let diff = fit_remote_message(RemoteMessage::GitDiffResult {
            workspace_id: "ws".into(),
            path: "a.min.js".into(),
            side: "unstaged".into(),
            commit_oid: None,
            lines,
            additions: 701,
            deletions: 0,
            truncated: false,
            binary: false,
        });
        assert!(json_len(&diff) <= MAX_REMOTE_MESSAGE_BYTES);
        let RemoteMessage::GitDiffResult {
            lines, truncated, ..
        } = diff
        else {
            panic!("expected GitDiffResult");
        };
        assert!(truncated && lines.len() > 200);

        let huge = RemoteMessage::Input {
            session_id: "s".into(),
            data: "x".repeat(300_000),
        };
        assert!(matches!(
            fit_remote_message(huge),
            RemoteMessage::Error { .. }
        ));
    }

    #[test]
    fn saving_a_note_never_erases_what_the_editor_did_not_see() {
        let vault = std::env::temp_dir().join(format!("orbit-notes-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&vault).unwrap();
        let vaults = NoteScope::all(vec![vault.clone()]);
        let save = |path: &str, content: &str, create: bool| {
            save_vault_note(&vaults, "ws".into(), 0, path, content, create, None)
        };
        let refused = |out: &[RemoteMessage]| matches!(out, [RemoteMessage::Error { .. }]);

        // Creating with a taken name keeps the note that is there.
        std::fs::write(vault.join("Plano.md"), "importante").unwrap();
        assert!(refused(&save("Plano", "novo", true)));
        assert_eq!(
            std::fs::read_to_string(vault.join("Plano.md")).unwrap(),
            "importante"
        );
        assert!(!refused(&save("Plano.md", "editado", false)));
        assert_eq!(
            std::fs::read_to_string(vault.join("Plano.md")).unwrap(),
            "editado"
        );

        // The phone got only the start of these two.
        let long = "linha\n".repeat(60_000);
        std::fs::write(vault.join("Longa.md"), &long).unwrap();
        assert!(refused(&save("Longa.md", "linha\n", false)));
        assert_eq!(
            std::fs::read_to_string(vault.join("Longa.md")).unwrap(),
            long
        );
        std::fs::write(vault.join("Latin.md"), b"caf\xe9").unwrap();
        assert!(refused(&save("Latin.md", "caf\u{fffd}", false)));
        assert_eq!(std::fs::read(vault.join("Latin.md")).unwrap(), b"caf\xe9");

        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn a_note_changed_on_the_computer_is_not_overwritten() {
        let vault = std::env::temp_dir().join(format!("orbit-remote-rev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&vault);
        std::fs::create_dir_all(&vault).unwrap();
        let vaults = NoteScope::all(vec![vault.clone()]);
        let note = vault.join("Plano.md");
        std::fs::write(&note, "um\r\ndois\r\n").unwrap();
        let RemoteMessage::NoteContent {
            revision: Some(seen),
            ..
        } = read_vault_note(&vaults, "ws".into(), 0, "Plano.md")
        else {
            panic!("expected NoteContent");
        };
        let save = |content: &str, seen: &str| {
            save_vault_note(
                &vaults,
                "ws".into(),
                0,
                "Plano.md",
                content,
                false,
                Some(seen),
            )
        };

        // The text field of a browser has no "\r".
        let saved = save("um\ndois\ntrês\n", &seen);
        assert!(matches!(
            saved.first(),
            Some(RemoteMessage::NoteSaved { .. })
        ));
        let text = || std::fs::read_to_string(&note).unwrap();
        assert_eq!(text(), "um\r\ndois\r\ntrês\r\n");

        // The same request again, after a dropped connection, is fine.
        let again = save("um\ndois\ntrês\n", &seen);
        assert!(matches!(
            again.first(),
            Some(RemoteMessage::NoteSaved { .. })
        ));

        std::fs::write(&note, "do computador").unwrap();
        let refused = save("do celular", &seen);
        assert!(matches!(
            refused.as_slice(),
            [RemoteMessage::Error { code, .. }] if code == error_codes::NOTE_CHANGED
        ));
        assert_eq!(text(), "do computador");
        let _ = std::fs::remove_dir_all(&vault);
    }

    #[test]
    fn a_folder_link_limits_the_remote_notes() {
        let base = std::env::temp_dir().join(format!("orbit-scope-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(base.join("Project")).unwrap();
        std::fs::write(base.join("Project/In.md"), "in").unwrap();
        std::fs::write(base.join("Secret.md"), "secret").unwrap();
        let base = dunce::canonicalize(base).unwrap();
        let access = VaultAccess {
            folders: vec![base.join("Project")],
            ..VaultAccess::default()
        };
        let scope = NoteScope::linked(access, std::slice::from_ref(&base));

        let RemoteMessage::NotesList { notes, .. } = list_vault_notes(&scope, "ws".into()) else {
            panic!("expected NotesList");
        };
        assert_eq!(notes.len(), 1);
        for hidden in ["Secret.md", "Project/../Secret.md"] {
            assert!(matches!(
                read_vault_note(&scope, "ws".into(), 0, hidden),
                RemoteMessage::Error { .. }
            ));
        }
        for (path, create) in [("Secret.md", false), ("New", true)] {
            let replies = save_vault_note(&scope, "ws".into(), 0, path, "x", create, None);
            assert!(matches!(replies.first(), Some(RemoteMessage::Error { .. })));
        }
        assert_eq!(
            std::fs::read_to_string(base.join("Secret.md")).unwrap(),
            "secret"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn remote_notes_orchestrator_queue_and_agent_usage() {
        let base = std::env::temp_dir().join(format!("orbit-remote-notes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let vaults = NoteScope::all(vec![base.clone()]);

        // Empty vault lists cleanly.
        let RemoteMessage::NotesList { notes, .. } = list_vault_notes(&vaults, "ws-1".into())
        else {
            panic!("expected NotesList");
        };
        assert!(notes.is_empty());

        // Create and save note.
        let created = save_vault_note(
            &vaults,
            "ws-1".into(),
            0,
            "Arquitetura",
            "# Arquitetura\n\nResumo inicial.\n",
            true,
            None,
        );
        assert!(matches!(
            created.first(),
            Some(RemoteMessage::NoteSaved { path, .. }) if path == "Arquitetura.md"
        ));

        // Read back note.
        let RemoteMessage::NoteContent {
            title,
            content,
            path,
            ..
        } = read_vault_note(&vaults, "ws-1".into(), 0, "Arquitetura.md")
        else {
            panic!("expected NoteContent");
        };
        assert_eq!(path, "Arquitetura.md");
        assert_eq!(title, "Arquitetura");
        assert!(content.contains("Resumo inicial."));

        // Traversal is rejected.
        assert!(matches!(
            read_vault_note(&vaults, "ws-1".into(), 0, "../escape.md"),
            RemoteMessage::Error { .. }
        ));
        let bad_create = save_vault_note(&vaults, "ws-1".into(), 0, "../evil", "x", true, None);
        assert!(matches!(
            bad_create.first(),
            Some(RemoteMessage::Error { .. })
        ));

        // Agent usage snapshot.
        let now = chrono::Utc::now();
        let history = crate::agent_costs::UsageHistory {
            limits: Some(crate::agent_costs::LimitsSnapshot {
                limits: crate::agent_costs::RateLimits {
                    five_hour: Some(crate::agent_costs::LimitWindow {
                        used_percent: 42.4,
                        resets_at: Some(now + chrono::Duration::hours(2)),
                    }),
                    seven_day: Some(crate::agent_costs::LimitWindow {
                        used_percent: 18.0,
                        resets_at: Some(now + chrono::Duration::days(3)),
                    }),
                    spend: None,
                },
                observed_at: now,
            }),
            ..Default::default()
        };
        let RemoteMessage::AgentUsageResult { providers, .. } = agent_usage_message(&history, now)
        else {
            panic!("expected AgentUsageResult");
        };
        assert_eq!(providers.len(), 2);
        assert_eq!(providers[0].id, "claude");
        assert_eq!(providers[0].five_hour_pct, Some(42));
        assert_eq!(providers[0].seven_day_pct, Some(18));

        // Orchestrator queue message roundtrip.
        for msg in [
            RemoteMessage::GetOrchestratorState,
            RemoteMessage::SendOrchestratorTask {
                workspace_id: "ws-1".into(),
                message: "Adicionar testes".into(),
            },
            RemoteMessage::OrchestratorStateUpdate {
                active: true,
                phase: "running".into(),
                task: "Refatorar".into(),
                queued: vec!["Adicionar testes".into()],
            },
            RemoteMessage::GetAgentUsage,
        ] {
            let s = serde_json::to_string(&msg).unwrap();
            assert_eq!(serde_json::from_str::<RemoteMessage>(&s).unwrap(), msg);
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn self_update_messages_round_trip_on_protocol_v2() {
        assert_eq!(PROTOCOL_VERSION, 2);
        let json = |message: &RemoteMessage| serde_json::to_value(message).unwrap();
        assert_eq!(
            json(&RemoteMessage::CheckSelfUpdate),
            serde_json::json!({ "type": "check_self_update" })
        );
        assert_eq!(
            json(&RemoteMessage::StartSelfUpdate {
                interrupt_sessions: true
            }),
            serde_json::json!({ "type": "start_self_update", "interrupt_sessions": true })
        );
        // Work is only interrupted when the client says so, and nothing else in the message counts.
        let start: RemoteMessage = serde_json::from_str(
            r#"{"type":"start_self_update","url":"https://example.com/x","version":"9.9.9"}"#,
        )
        .unwrap();
        assert_eq!(
            start,
            RemoteMessage::StartSelfUpdate {
                interrupt_sessions: false
            }
        );
        use SelfUpdatePhase::*;
        for (phase, wire) in [
            (Idle, serde_json::json!({ "kind": "idle" })),
            (Checking, serde_json::json!({ "kind": "checking" })),
            (Available, serde_json::json!({ "kind": "available" })),
            (
                Downloading { percent: 42 },
                serde_json::json!({ "kind": "downloading", "percent": 42 }),
            ),
            (Verifying, serde_json::json!({ "kind": "verifying" })),
            (Restarting, serde_json::json!({ "kind": "restarting" })),
            (UpToDate, serde_json::json!({ "kind": "up_to_date" })),
            (Blocked, serde_json::json!({ "kind": "blocked" })),
            (
                Unsupported {
                    reason: self_update_reasons::WINGET.into(),
                    command: Some("winget upgrade".into()),
                },
                serde_json::json!({
                    "kind": "unsupported", "reason": "winget", "command": "winget upgrade"
                }),
            ),
            (
                Unsupported {
                    reason: self_update_reasons::CONTAINER.into(),
                    command: None,
                },
                serde_json::json!({ "kind": "unsupported", "reason": "container" }),
            ),
            (
                Failed {
                    code: "offline".into(),
                },
                serde_json::json!({ "kind": "failed", "code": "offline" }),
            ),
        ] {
            let message = RemoteMessage::SelfUpdate {
                status: SelfUpdateStatus {
                    current_version: "0.104.0".into(),
                    target_version: Some("0.105.0".into()),
                    active_agents: 2,
                    active_commands: 1,
                    unsaved_files: 0,
                    phase,
                },
            };
            let value = json(&message);
            assert_eq!(
                value,
                serde_json::json!({
                    "type": "self_update",
                    "status": {
                        "current_version": "0.104.0",
                        "target_version": "0.105.0",
                        "active_agents": 2,
                        "active_commands": 1,
                        "unsaved_files": 0,
                        "phase": wire,
                    }
                })
            );
            assert_eq!(
                serde_json::from_value::<RemoteMessage>(value).unwrap(),
                message
            );
        }
    }

    #[test]
    fn a_self_update_phase_from_a_newer_host_is_unknown() {
        let message: RemoteMessage = serde_json::from_str(
            r#"{"type":"self_update","status":{"current_version":"9.0.0","phase":{"kind":"warming_up","detail":1}}}"#,
        )
        .unwrap();
        let RemoteMessage::SelfUpdate { status } = message else {
            panic!("expected a self update");
        };
        assert_eq!(status.phase, SelfUpdatePhase::Unknown);
        assert_eq!((status.target_version, status.unsaved_files), (None, 0));
    }
}

#[cfg(test)]
mod commit_oid_tests {
    use super::*;

    #[test]
    fn a_phone_commit_returns_its_oid_only_when_it_succeeds() {
        let root = std::env::temp_dir().join(format!("orbit-phone-oid-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let status = crate::git::git_command(&root).args(args).status();
            assert!(status.unwrap().success(), "git {args:?}");
        };
        git(&["init", "-q"]);
        git(&["config", "user.name", "Test"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "commit.gpgsign", "false"]);
        std::fs::write(root.join("a.txt"), "a\n").unwrap();
        git(&["add", "a.txt"]);
        let (_, commit) = git_workspace_commit_with_oid(&root, "ws".into(), "add a", false);
        let (at, oid) = commit.expect("commit");
        assert_eq!(at.canonicalize().unwrap(), root.canonicalize().unwrap());
        assert!(!oid.is_empty());
        // Nothing staged: the commit fails and reports no oid.
        let (_, none) = git_workspace_commit_with_oid(&root, "ws".into(), "again", false);
        assert!(none.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod activity_tests {
    use super::*;
    use crate::activity_metrics::{SourceEntry, WriteMode};

    #[test]
    fn the_activity_reply_fits_the_limit_and_refuses_unknown_projects() {
        let today = chrono::NaiveDate::from_ymd_opt(2028, 2, 29).expect("date");
        let mut store = ActivityStore::new();
        for n in 0..30 {
            let key = ProjectKey(format!("{n:016x}"));
            store.name_project(&key, &format!("{n:02}{}", "p".repeat(60)), None);
        }
        for back in 0..371u64 {
            let day = today - chrono::Days::new(back);
            let stats = crate::activity_metrics::DayStats {
                commits: 99_999,
                added: 999_999,
                tokens: 9_999_999,
                ..Default::default()
            };
            store
                .frozen
                .entry(day)
                .or_default()
                .insert(ProjectKey(format!("{:016x}", 0)), stats);
        }
        let entry = SourceEntry::new(today, ProjectKey(format!("{:016x}", 0)));
        store.record("x", entry, WriteMode::Add, today);
        let reply = activity_metrics_message(&store, None, "tokens", 30, today);
        let json = serde_json::to_string(&reply).expect("json");
        assert!(json.len() <= 12 * 1024, "{} bytes", json.len());
        assert!(matches!(
            activity_metrics_message(&store, Some("nope".into()), "", 14, today),
            RemoteMessage::Error { .. }
        ));
    }
}
