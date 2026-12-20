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

use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::orchestrator_history::{OrchestratorRunRecord, RunOutcome, SubtaskRecord};
use crate::orchestrator_run::SubtaskState;
use crate::{AgentStatus, SessionKind};

/// Current Orbit Remote application protocol version.
pub const PROTOCOL_VERSION: u32 = 1;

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
    pub const INTERNAL_ERROR: &str = "internal_error";
    /// O aparelho entrou por um link de compartilhamento: só lê uma aba.
    pub const READ_ONLY: &str = "read_only";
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemoteAgentStatus {
    Idle,
    Running,
    AwaitingInput,
    AwaitingApproval,
    Done,
    Error,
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

/// Summary of a single session belonging to a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSessionSummary {
    pub id: String,
    pub title: String,
    pub kind: RemoteSessionKind,
    pub status: RemoteAgentStatus,
}

/// Summary of a desktop workspace and its sessions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteWorkspaceSummary {
    pub id: String,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub sessions: Vec<RemoteSessionSummary>,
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
            SubtaskState::Failed => Self::Failed,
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

fn is_false(value: &bool) -> bool {
    !*value
}

/// Application-layer messages exchanged end-to-end encrypted between the
/// Orbit desktop app and paired mobile devices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RemoteMessage {
    /// Initial handshake greeting identifying protocol version and peer name.
    Hello { version: u32, device_name: String },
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
        summary: String,
    },
    /// Mobile user's decision for a pending [`RemoteMessage::ApprovalRequest`].
    ApprovalDecision {
        id: String,
        approve: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Request the desktop to launch a new agent session in a workspace.
    /// An empty `prompt` opens the agent without typing anything into it.
    StartAgent {
        workspace_id: String,
        #[serde(default)]
        prompt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
    },
    /// Request the desktop to open a new shell tab in a workspace's folder.
    StartTerminal { workspace_id: String },
    /// Reply to [`RemoteMessage::StartAgent`] or [`RemoteMessage::StartTerminal`]:
    /// the new tab's session id, sent after an updated [`RemoteMessage::Workspaces`].
    SessionStarted { session_id: String },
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

/// Maximum number of entries returned in a single [`RemoteMessage::DirListing`].
pub const MAX_REMOTE_DIR_ENTRIES: usize = 300;
/// Maximum number of bytes read for a single [`RemoteMessage::FileContent`].
pub const MAX_REMOTE_FILE_BYTES: usize = 256 * 1024;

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
    Ok((clean, canon_target))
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
    fn serde_round_trip_all_remote_messages() {
        let samples = vec![
            RemoteMessage::Hello {
                version: PROTOCOL_VERSION,
                device_name: "iPhone do Caio".to_string(),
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
                        },
                        RemoteSessionSummary {
                            id: "sess-2".to_string(),
                            title: "claude".to_string(),
                            kind: RemoteSessionKind::Agent,
                            status: RemoteAgentStatus::AwaitingApproval,
                        },
                    ],
                }],
            },
            RemoteMessage::AgentStatus {
                session_id: "sess-2".to_string(),
                status: RemoteAgentStatus::AwaitingInput,
                detail: Some("Confirm git push?".to_string()),
            },
            RemoteMessage::AgentStatus {
                session_id: "sess-2".to_string(),
                status: RemoteAgentStatus::Done,
                detail: None,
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
            },
            RemoteMessage::ApprovalDecision {
                id: "apr-1".to_string(),
                approve: true,
                reason: None,
            },
            RemoteMessage::ApprovalDecision {
                id: "apr-2".to_string(),
                approve: false,
                reason: Some("Too risky".to_string()),
            },
            RemoteMessage::StartAgent {
                workspace_id: "ws-1".to_string(),
                prompt: "Fix failing clippy lint".to_string(),
                provider: Some("claude".to_string()),
            },
            RemoteMessage::StartAgent {
                workspace_id: "ws-1".to_string(),
                prompt: "Run tests".to_string(),
                provider: None,
            },
            RemoteMessage::StartAgent {
                workspace_id: "ws-1".to_string(),
                prompt: String::new(),
                provider: None,
            },
            RemoteMessage::StartTerminal {
                workspace_id: "ws-1".to_string(),
            },
            RemoteMessage::SessionStarted {
                session_id: "sess-9".to_string(),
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
            }
        );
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
        };
        let mut rec = OrchestratorRunRecord {
            id: "run-9".to_string(),
            task: "Tarefa".to_string(),
            provider: "gemini".to_string(),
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
}
