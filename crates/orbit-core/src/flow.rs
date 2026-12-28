//! One view of everything that is going on: who needs the person, the Orchestrator runs, the open
//! agents and the queue.
//!
//! Pure core: hosts project their own state into a [`FlowView`] and send it to the devices that
//! asked for it ([`crate::remote::RemoteMessage::FlowState`]). Every type is `Eq`, so a host only
//! has to compare two views to know whether something changed. For the same reason nothing here
//! holds a value that moves by itself, such as the time elapsed so far: clients work it out from
//! the timestamps.
//!
//! Costs are integers in micro-dollars (1 USD = 1,000,000), and zero when they are not known.

use std::cmp::Reverse;
use std::collections::HashSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};

use crate::agent_costs::CacheState;
use crate::agent_hooks::AskKind;
use crate::agent_usage::{ContextUse, SessionUsage};
use crate::context_guard::ContextHealth;
use crate::orchestrator_history::{OrchestratorRunRecord, RunOutcome, SubtaskRecord};
use crate::orchestrator_outcome::Verdict;
use crate::orchestrator_run::SubtaskState;
use crate::remote::{
    json_len, truncate_json_text, RemoteAgentStatus, RemoteAsk, RemoteQueueTask,
    MAX_REMOTE_MESSAGE_BYTES,
};
use crate::secrets::mask_secrets;

/// Largest serialized [`crate::remote::RemoteMessage::FlowState`].
pub const MAX_FLOW_STATE_BYTES: usize = 180 * 1024;
const _: () = assert!(MAX_FLOW_STATE_BYTES <= MAX_REMOTE_MESSAGE_BYTES);

/// Runs kept in a view: the current one and the most recent of the history.
pub const MAX_FLOW_RUNS: usize = 20;

/// Longest task, title or detail taken from the host, in bytes of JSON.
const MAX_TEXT: usize = 2 * 1024;

/// Steps of [`FlowView::fit_bytes`]: longest text, in bytes of JSON, and nodes kept in each run.
const TEXT_STEPS: [usize; 4] = [1024, 512, 256, 96];
const NODE_STEPS: [usize; 3] = [32, 8, 0];

/// Converts dollars to micro-dollars. Negative amounts and NaN become zero; amounts that do not
/// fit saturate.
pub fn usd_to_micros(usd: f64) -> u64 {
    // A float cast already saturates and turns NaN into zero.
    (usd * 1_000_000.0).round() as u64
}

/// Unix milliseconds; zero before 1970.
fn unix_ms(at: DateTime<Utc>) -> u64 {
    u64::try_from(at.timestamp_millis()).unwrap_or(0)
}

fn rfc3339_ms(text: &str) -> Option<u64> {
    let at = DateTime::parse_from_rfc3339(text).ok()?;
    Some(unix_ms(at.with_timezone(&Utc)))
}

fn bounded(text: &str) -> String {
    let mut text = text.trim().to_string();
    truncate_json_text(&mut text, MAX_TEXT);
    text
}

/// What the person has to do about a [`FlowAttentionItem`], most urgent first.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum FlowAttentionKind {
    /// Allow or deny a tool. `id` answers it with
    /// [`crate::remote::RemoteMessage::ApprovalDecision`].
    Approval,
    /// Answer a question of the agent, also by `id`.
    Question,
    /// Approve the plan of an agent, also by `id`.
    Plan,
    /// The plan of an Orchestrator run waits for a review on the host.
    RunPlan,
    /// A step of the current run cannot go on without a person.
    BlockedNode,
    /// An agent waits for an answer in its own terminal.
    WaitingAgent,
    /// Sent by a newer host.
    #[default]
    #[serde(other)]
    Unknown,
}

/// Something that waits for the person.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FlowAttentionItem {
    /// Stable while the item is open.
    pub id: String,
    pub kind: FlowAttentionKind,
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    /// Unix milliseconds, when the host knows it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<u64>,
}

impl FlowAttentionItem {
    /// A request of an agent, with the fields of
    /// [`crate::remote::RemoteMessage::ApprovalRequest`].
    pub fn from_ask(id: &str, session_id: &str, summary: &str, ask: Option<&RemoteAsk>) -> Self {
        let kind = match ask.map(|a| a.kind) {
            Some(AskKind::Question) => FlowAttentionKind::Question,
            Some(AskKind::Plan) => FlowAttentionKind::Plan,
            Some(AskKind::Tool) | None => FlowAttentionKind::Approval,
        };
        let (title, detail) = match ask {
            Some(ask) => (bounded(&ask.tab), bounded(&ask.subject)),
            None => (bounded(summary), String::new()),
        };
        Self {
            id: id.to_string(),
            kind,
            title,
            detail,
            session_id: Some(session_id.to_string()),
            ..Self::default()
        }
    }

    /// The agent, if it stopped to wait for an answer. One that finished is only free.
    fn from_agent(agent: &FlowAgentSummary) -> Option<Self> {
        let waits = match agent.status {
            RemoteAgentStatus::AwaitingApproval => true,
            RemoteAgentStatus::AwaitingInput => !agent.finished,
            _ => false,
        };
        waits.then(|| Self {
            id: format!("agent:{}", agent.session_id),
            kind: FlowAttentionKind::WaitingAgent,
            title: agent.title.clone(),
            session_id: Some(agent.session_id.clone()),
            ..Self::default()
        })
    }

    fn from_run(run: &FlowRunSummary) -> Vec<Self> {
        if run.status == FlowRunStatus::Review {
            return vec![Self {
                id: format!("run:{}", run.id),
                kind: FlowAttentionKind::RunPlan,
                title: run.task.clone(),
                run_id: Some(run.id.clone()),
                ..Self::default()
            }];
        }
        let blocked = |n: &&FlowNodeSummary| {
            n.state == FlowNodeState::Attention || n.verdict == Some(Verdict::Blocked)
        };
        run.nodes
            .iter()
            .filter(blocked)
            .map(|node| Self {
                id: format!("node:{}:{}", run.id, node.id),
                kind: FlowAttentionKind::BlockedNode,
                title: node.title.clone(),
                detail: node.summary.clone(),
                run_id: Some(run.id.clone()),
                node_id: Some(node.id.clone()),
                ..Self::default()
            })
            .collect()
    }
}

/// Where an Orchestrator run is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowRunStatus {
    Planning,
    /// The plan waits for the person.
    Review,
    Running,
    Completed,
    Failed,
    Stopped,
    /// Sent by a newer host.
    #[default]
    #[serde(other)]
    Unknown,
}

impl FlowRunStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Planning | Self::Review | Self::Running)
    }
}

impl From<RunOutcome> for FlowRunStatus {
    fn from(outcome: RunOutcome) -> Self {
        match outcome {
            RunOutcome::Ok => Self::Completed,
            RunOutcome::Failed => Self::Failed,
            RunOutcome::Stopped => Self::Stopped,
        }
    }
}

/// State of one step of a run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowNodeState {
    Pending,
    Running,
    Done,
    Failed,
    Skipped,
    /// Cannot go on without a person.
    Attention,
    /// Sent by a newer host.
    #[default]
    #[serde(other)]
    Unknown,
}

impl From<SubtaskState> for FlowNodeState {
    fn from(state: SubtaskState) -> Self {
        match state {
            SubtaskState::Pending => Self::Pending,
            SubtaskState::Running => Self::Running,
            SubtaskState::Done => Self::Done,
            SubtaskState::Failed => Self::Failed,
            SubtaskState::Skipped => Self::Skipped,
            SubtaskState::Attention => Self::Attention,
        }
    }
}

/// An unknown verdict reads as none, so that it does not discard the whole message.
fn lenient_verdict<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Verdict>, D::Error> {
    let id = Option::<String>::deserialize(from)?;
    Ok(id.as_deref().and_then(Verdict::from_id))
}

/// One step of a run, with what its [`crate::NodeOutcome`] says.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FlowNodeSummary {
    pub id: String,
    pub title: String,
    pub state: FlowNodeState,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    /// Provider id, when it is not the one of the run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub model: String,
    pub changes_code: bool,
    /// Only once the step finished.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// What the step reported, with secrets masked.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(
        deserialize_with = "lenient_verdict",
        skip_serializing_if = "Option::is_none"
    )]
    pub verdict: Option<Verdict>,
    pub files_changed: u32,
    pub additions: u32,
    pub deletions: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tests_passed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub cost_micros: u64,
}

impl From<&SubtaskRecord> for FlowNodeSummary {
    fn from(record: &SubtaskRecord) -> Self {
        let outcome = record.outcome.clone().unwrap_or_default();
        let sum = |count: fn(&crate::FileStat) -> u32| {
            let files = outcome.files.iter();
            files.fold(0u32, |total, file| total.saturating_add(count(file)))
        };
        Self {
            id: record.id.clone(),
            title: bounded(&record.title),
            state: record.state.into(),
            depends_on: record.depends_on.clone(),
            provider: record.provider.clone(),
            model: record.model.clone(),
            changes_code: record.changes_code,
            duration_ms: record.duration_ms,
            files_changed: u32::try_from(outcome.files.len()).unwrap_or(u32::MAX),
            additions: sum(|f| f.additions),
            deletions: sum(|f| f.deletions),
            summary: bounded(&outcome.summary),
            verdict: outcome.verdict,
            tests_passed: outcome.tests.map(|t| t.passed),
            commit: outcome.commit,
            cost_micros: record
                .usage
                .and_then(|u| u.cost_usd)
                .map_or(0, usd_to_micros),
        }
    }
}

/// One Orchestrator run, current or past.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FlowRunSummary {
    pub id: String,
    pub task: String,
    /// Provider id.
    pub provider: String,
    pub status: FlowRunStatus,
    /// Why the run did not start, with secrets masked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Unix milliseconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at_ms: Option<u64>,
    pub nodes_done: u32,
    /// May be more than `nodes`, which is cut when the view is too large.
    pub nodes_total: u32,
    pub cost_micros: u64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<FlowNodeSummary>,
}

impl FlowRunSummary {
    /// A run that has no plan yet, or that failed before it had one.
    pub fn without_plan(id: &str, task: &str, provider: &str, started_at: &str) -> Self {
        Self {
            id: id.to_string(),
            task: bounded(task),
            provider: provider.to_string(),
            status: FlowRunStatus::Planning,
            started_at_ms: rfc3339_ms(started_at),
            ..Self::default()
        }
    }

    /// The same run at `status`. An active run has not finished, whatever its record says.
    pub fn at(mut self, status: FlowRunStatus) -> Self {
        self.status = status;
        if status.is_active() {
            self.finished_at_ms = None;
        }
        self
    }

    pub fn failed(self, error: &str) -> Self {
        Self {
            error: Some(bounded(&mask_secrets(error).0)),
            ..self.at(FlowRunStatus::Failed)
        }
    }
}

impl From<&OrchestratorRunRecord> for FlowRunSummary {
    fn from(record: &OrchestratorRunRecord) -> Self {
        let nodes: Vec<FlowNodeSummary> = record.subtasks.iter().map(Into::into).collect();
        // The planner and the advisor have no node, but their totals are in the run.
        let cost_micros = match &record.advisor {
            Some(advisor) => [advisor.executor_usage, advisor.advisor_usage]
                .iter()
                .filter_map(|usage| usage.cost_usd)
                .fold(0u64, |sum, usd| sum.saturating_add(usd_to_micros(usd))),
            None => nodes
                .iter()
                .fold(0u64, |sum, node| sum.saturating_add(node.cost_micros)),
        };
        let (done, total) = record.progress();
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        Self {
            id: record.id.clone(),
            task: bounded(&record.task),
            provider: record.provider.clone(),
            status: record.outcome().into(),
            error: None,
            started_at_ms: rfc3339_ms(&record.started_at),
            finished_at_ms: record.finished_at.as_deref().and_then(rfc3339_ms),
            nodes_done: count(done),
            nodes_total: count(total),
            cost_micros,
            nodes,
        }
    }
}

/// How full the context is, when it is worth a warning. See [`ContextHealth`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextAlertLevel {
    /// A good moment to compact or continue in a clean session.
    Advisory,
    /// Close to the limit.
    Critical,
    /// Sent by a newer host.
    #[default]
    #[serde(other)]
    Unknown,
}

impl ContextAlertLevel {
    /// `None` while the context is healthy.
    pub fn of(health: ContextHealth) -> Option<Self> {
        match health {
            ContextHealth::Healthy => None,
            ContextHealth::Advisory => Some(Self::Advisory),
            ContextHealth::Critical => Some(Self::Critical),
        }
    }
}

/// Context, prompt cache and cost of an agent session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionMetrics {
    pub session_id: String,
    pub workspace_id: String,
    /// Agent id, such as `"claude"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_kind: Option<String>,
    /// From 0 to 100; `None` before the first response.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_percent: Option<u8>,
    /// Tokens in the context as of the latest response.
    pub context_tokens: u64,
    /// Size of the context window; zero when it is not known.
    pub context_limit: u64,
    /// Lifetime of the prompt cache. `None` when the agent does not report one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_ttl_secs: Option<u32>,
    pub cache_warm: bool,
    /// Unix milliseconds. In the past once the cache is cold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_expires_at_ms: Option<u64>,
    /// Tokens in the cache as of the latest response.
    pub cached_tokens: u64,
    /// Tokens the whole session wrote to the 5-minute cache.
    pub cache_creation_5m_tokens: u64,
    /// Tokens the whole session wrote to the 1-hour cache.
    pub cache_creation_1h_tokens: u64,
    pub cost_micros: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_alert: Option<ContextAlertLevel>,
}

impl SessionMetrics {
    pub fn new(session_id: &str, workspace_id: &str, agent_kind: Option<&str>) -> Self {
        Self {
            session_id: session_id.to_string(),
            workspace_id: workspace_id.to_string(),
            agent_kind: agent_kind.map(str::to_string),
            ..Self::default()
        }
    }

    /// Fills in what the logs of the agent say. `warn_percent` is the early level of
    /// [`ContextHealth::of`].
    pub fn with_usage(
        mut self,
        usage: &SessionUsage,
        warn_percent: u64,
        now: DateTime<Utc>,
    ) -> Self {
        self.cache_creation_5m_tokens = usage.totals.cache_creation_5m();
        self.cache_creation_1h_tokens = usage.totals.cache_creation_1h;
        if let Some(context) = usage.context() {
            self = self.with_context(context, warn_percent);
        }
        if let Some(cache) = &usage.cache {
            self = self.with_cache(cache, now);
        }
        self
    }

    fn with_context(self, context: ContextUse, warn_percent: u64) -> Self {
        Self {
            context_percent: u8::try_from(context.percent()).ok(),
            context_tokens: context.used,
            context_limit: context.window,
            context_alert: ContextAlertLevel::of(ContextHealth::of(context, warn_percent)),
            ..self
        }
    }

    fn with_cache(self, cache: &CacheState, now: DateTime<Utc>) -> Self {
        let ttl_ms = cache.ttl_secs.saturating_mul(1000);
        Self {
            cache_ttl_secs: Some(u32::try_from(cache.ttl_secs).unwrap_or(u32::MAX)),
            cache_warm: cache.is_warm(now),
            cache_expires_at_ms: Some(unix_ms(cache.last_activity).saturating_add(ttl_ms)),
            cached_tokens: cache.cached_tokens,
            ..self
        }
    }

    pub fn with_cost_usd(self, usd: Option<f64>) -> Self {
        Self {
            cost_micros: usd.map_or(0, usd_to_micros),
            ..self
        }
    }
}

/// An open agent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FlowAgentSummary {
    pub session_id: String,
    pub workspace_id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_kind: Option<String>,
    pub status: RemoteAgentStatus,
    /// It finished and is free, unlike one that waits for an answer.
    pub finished: bool,
    /// `None` when the host does not read the logs of this agent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metrics: Option<SessionMetrics>,
}

/// State of a [`FlowQueueItem`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowQueueState {
    Waiting,
    Running,
    /// The agent stopped halfway; it does not go out again.
    Stopped,
    /// Sent by a newer host.
    #[default]
    #[serde(other)]
    Unknown,
}

/// A prompt in the agents' queue that is not finished yet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FlowQueueItem {
    pub id: u64,
    pub workspace_id: String,
    pub text: String,
    /// `text` was cut.
    pub truncated: bool,
    pub state: FlowQueueState,
    /// Tab that has the prompt, or the one it waits for. `None` is the first free agent of the
    /// project.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

impl FlowQueueItem {
    /// `None` for a request that is already done.
    pub fn from_task(task: &RemoteQueueTask) -> Option<Self> {
        let state = match task.state.as_str() {
            "waiting" => FlowQueueState::Waiting,
            "running" => FlowQueueState::Running,
            "stopped" => FlowQueueState::Stopped,
            _ => return None,
        };
        let mut text = task.text.clone();
        let cut = truncate_json_text(&mut text, MAX_TEXT);
        Some(Self {
            id: task.id,
            workspace_id: task.workspace_id.clone(),
            text,
            truncated: task.truncated || cut,
            state,
            session_id: task.session_id.clone().or_else(|| task.target.clone()),
        })
    }
}

/// Everything that is going on in a host.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FlowView {
    /// Most urgent first.
    pub attention: Vec<FlowAttentionItem>,
    /// Active first, then newest first.
    pub runs: Vec<FlowRunSummary>,
    /// In the order of the tabs.
    pub agents: Vec<FlowAgentSummary>,
    /// In the order the prompts go out.
    pub queue: Vec<FlowQueueItem>,
}

impl FlowView {
    /// Puts together what the host knows. `asks` are the open requests of the agents and
    /// `current` is the run on screen, the only one whose blocked steps still need the person.
    /// The order of `asks` and `history` does not matter.
    pub fn build(
        asks: Vec<FlowAttentionItem>,
        current: Option<FlowRunSummary>,
        history: &[OrchestratorRunRecord],
        agents: Vec<FlowAgentSummary>,
        queue: Vec<FlowQueueItem>,
    ) -> Self {
        let asking: HashSet<&str> = asks
            .iter()
            .filter_map(|item| item.session_id.as_deref())
            .collect();
        // An agent with an open request is waiting too: once is enough.
        let mut attention: Vec<FlowAttentionItem> = agents
            .iter()
            .filter(|agent| !asking.contains(agent.session_id.as_str()))
            .filter_map(FlowAttentionItem::from_agent)
            .collect();
        attention.extend(current.iter().flat_map(FlowAttentionItem::from_run));
        attention.extend(asks);
        attention.sort_by(|a, b| {
            let key =
                |item: &FlowAttentionItem| (item.kind, item.since_ms.is_none(), item.since_ms);
            key(a).cmp(&key(b)).then_with(|| a.id.cmp(&b.id))
        });

        let mut past: Vec<(Option<u64>, &OrchestratorRunRecord)> = history
            .iter()
            .filter(|record| current.as_ref().is_none_or(|run| run.id != record.id))
            .map(|record| (rfc3339_ms(&record.started_at), record))
            .collect();
        past.sort_by(|(a_at, a), (b_at, b)| b_at.cmp(a_at).then_with(|| b.id.cmp(&a.id)));
        let mut runs: Vec<FlowRunSummary> = past
            .into_iter()
            .take(MAX_FLOW_RUNS)
            .map(|(_, record)| record.into())
            .chain(current)
            .collect();
        runs.sort_by(|a, b| {
            let key = |run: &FlowRunSummary| (!run.status.is_active(), Reverse(run.started_at_ms));
            key(a).cmp(&key(b)).then_with(|| b.id.cmp(&a.id))
        });
        runs.truncate(MAX_FLOW_RUNS);

        Self {
            attention,
            runs,
            agents,
            queue,
        }
    }

    /// Metrics of every agent that has them.
    pub fn session_metrics(&self) -> Vec<SessionMetrics> {
        let metrics = self.agents.iter().filter_map(|a| a.metrics.clone());
        metrics.collect()
    }

    /// Whether `other` is the same view with other metrics.
    pub fn differs_only_in_metrics(&self, other: &Self) -> bool {
        let same_agent = |a: &FlowAgentSummary, b: &FlowAgentSummary| {
            let mut a = a.clone();
            a.metrics.clone_from(&b.metrics);
            a == *b
        };
        self != other
            && self.attention == other.attention
            && self.runs == other.runs
            && self.queue == other.queue
            && self.agents.len() == other.agents.len()
            && self
                .agents
                .iter()
                .zip(&other.agents)
                .all(|(a, b)| same_agent(a, b))
    }

    /// The view within `max_bytes` of JSON, and whether something was left out. Texts get shorter
    /// first, then the runs lose steps, and only then whole items go, from the end of each list.
    /// The same view always gives the same result. An empty view, which takes less than 64
    /// bytes, is the least it returns.
    pub fn fit_bytes(&self, max_bytes: usize) -> (Self, bool) {
        let fits = |view: &Self| json_len(view) <= max_bytes;
        if fits(self) {
            return (self.clone(), false);
        }
        let mut view = self.clone();
        for max in TEXT_STEPS {
            view.clip_texts(max);
            if fits(&view) {
                return (view, true);
            }
        }
        for max in NODE_STEPS {
            for run in &mut view.runs {
                run.nodes.truncate(max);
            }
            if fits(&view) {
                return (view, true);
            }
        }
        // Each list takes at most half of what the ones before it left; the last takes the rest.
        let mut left = max_bytes.saturating_sub(json_len(&Self::default()));
        left -= keep_within(&mut view.attention, left / 2);
        left -= keep_within(&mut view.agents, left / 2);
        left -= keep_within(&mut view.runs, left / 2);
        keep_within(&mut view.queue, left);
        (view, true)
    }

    /// Cuts every text written by a person or an agent. Ids stay whole: a cut one is useless.
    fn clip_texts(&mut self, max: usize) {
        for item in &mut self.attention {
            truncate_json_text(&mut item.title, max);
            truncate_json_text(&mut item.detail, max);
        }
        for run in &mut self.runs {
            truncate_json_text(&mut run.task, max);
            if let Some(error) = &mut run.error {
                truncate_json_text(error, max);
            }
            for node in &mut run.nodes {
                truncate_json_text(&mut node.title, max);
                truncate_json_text(&mut node.summary, max);
            }
        }
        for agent in &mut self.agents {
            truncate_json_text(&mut agent.title, max);
        }
        for item in &mut self.queue {
            item.truncated |= truncate_json_text(&mut item.text, max);
        }
    }
}

/// Keeps the first items that fit in `max` bytes of JSON, and returns the bytes they take.
pub(crate) fn keep_within<T: Serialize>(items: &mut Vec<T>, max: usize) -> usize {
    let mut used = 0;
    let mut keep = 0;
    for item in items.iter() {
        // One more for the comma.
        let size = json_len(item) + 1;
        if used + size > max {
            break;
        }
        used += size;
        keep += 1;
    }
    items.truncate(keep);
    used
}

#[cfg(test)]
mod tests;
