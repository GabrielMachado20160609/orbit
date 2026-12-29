//! Orchestrator view state and graph canvas.
//!
//! The run itself (planning, processes, worktrees, history) lives in
//! `orbit_host::flow_runner`, which has no user interface. [`OrchestratorState`] wraps it with
//! what only the window needs: the draft, the message queue, the selection and the zoom.

use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use iced::widget::canvas::{self, Frame, Geometry, LineDash, Path as CanvasPath, Stroke};
use iced::widget::text_editor;
use iced::{
    alignment, mouse, Color, Font, Pixels, Point, Rectangle, Renderer, Size, Theme, Vector,
};
use orbit_core::flow::FlowRunSummary;
use orbit_core::orchestrator_advisor::{advisor_graph, AdvisorPoint};
use orbit_core::orchestrator_history::{history_dir, OrchestratorRunRecord};
use orbit_core::remote::{flow_errors, FlowControlAction};
use orbit_core::{
    format_duration, AgentKind, OrchestratorProvider, PlanSubtask, SubtaskRun, SubtaskState,
    TaskTier,
};
pub use orbit_host::flow_runner::{
    advisor_call_index, advisor_node_id, FlowRunner, Phase, RunnerConfig, FAKE_PLAN_ENV,
};

use crate::i18n::{from_english, tr};
use crate::theme::ThemeTokens;

/// Active tab of the Flow right-side inspector.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FlowInspectorTab {
    #[default]
    Economy,
    Step,
}

/// Provider choice shown in the MANUAL pick lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderPick {
    pub kind: AgentKind,
}

impl std::fmt::Display for ProviderPick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.kind.display_name())
    }
}

/// How much of the previous summary goes in as context for a queued message.
const FOLLOWUP_CONTEXT_CHARS: usize = 4000;

/// Project a run works on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunTarget {
    pub cwd: PathBuf,
    pub workspace_name: String,
    pub vaults: orbit_core::VaultScope,
    /// Variables of the project environment profile.
    pub session_env: Vec<(String, String)>,
}

/// Queued message with the project its sender was on: it may run much later, with another
/// project on screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedTask {
    pub text: String,
    pub target: RunTarget,
}

/// Next queued message, ready to become a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Followup {
    pub task: String,
    /// Planner text: the request, with the previous run as context when it is the same project.
    pub planner_task: String,
    pub target: RunTarget,
}

/// All orchestrator state owned by the app.
pub struct OrchestratorState {
    runner: FlowRunner,
    pub task_input: String,
    /// Messages sent while the orchestrator was busy; they run in order when it finishes.
    pub queued: Vec<QueuedTask>,
    pub selected: Option<String>,
    pub inspector_tab: FlowInspectorTab,
    /// On a narrow window the inspector replaces the cockpit while this is set.
    pub details_open: bool,
    pub summary_content: text_editor::Content,
    /// Summary currently in `summary_content`.
    shown_summary: Option<String>,
    /// Zoom/pan of the graph (in memory only).
    pub graph_view: GraphView,
}

impl Default for OrchestratorState {
    fn default() -> Self {
        // Unit tests never touch the user's real history.
        Self::with_history(if cfg!(test) {
            std::env::temp_dir().join(format!("orbit-orch-hist-{}", std::process::id()))
        } else {
            history_dir()
        })
    }
}

/// Reads go straight to the runner. What changes the run and also the view has its own method
/// below.
impl Deref for OrchestratorState {
    type Target = FlowRunner;

    fn deref(&self) -> &FlowRunner {
        &self.runner
    }
}

impl DerefMut for OrchestratorState {
    fn deref_mut(&mut self) -> &mut FlowRunner {
        &mut self.runner
    }
}

impl OrchestratorState {
    fn with_history(dir: PathBuf) -> Self {
        // Registered here so that every state, including the ones tests build, translates the
        // runner messages the same way regardless of which one was created first.
        orbit_host::flow_text::set_localizer(crate::i18n::from_english);
        Self {
            runner: FlowRunner::new(dir),
            task_input: String::new(),
            queued: Vec::new(),
            selected: None,
            inspector_tab: FlowInspectorTab::Economy,
            details_open: false,
            summary_content: text_editor::Content::new(),
            shown_summary: None,
            graph_view: GraphView::FIT,
        }
    }

    /// Change the run, then bring the selection and the summary text up to date.
    fn update<T>(&mut self, change: impl FnOnce(&mut FlowRunner) -> T) -> T {
        let had_plan = self.runner.plan.is_some();
        let out = change(&mut self.runner);
        match &self.runner.plan {
            None => self.selected = None,
            Some(plan) if !had_plan => {
                self.selected = plan.subtasks.first().map(|t| t.id.clone());
            }
            Some(_) => {}
        }
        if self.shown_summary != self.runner.summary {
            self.shown_summary = self.runner.summary.clone();
            let text = self.shown_summary.as_deref().unwrap_or("");
            self.summary_content = text_editor::Content::with_text(text);
        }
        out
    }

    /// Back to the planning state ("New").
    pub fn reset(&mut self) {
        if self.is_active() {
            return;
        }
        self.update(FlowRunner::reset);
        self.graph_view = GraphView::FIT;
        self.task_input.clear();
        self.queued.clear();
    }

    /// Open a stored run read-only.
    pub fn open_record(&mut self, rec: &OrchestratorRunRecord, now: Instant) {
        if self.is_active() || rec.subtasks.is_empty() {
            return;
        }
        self.update(|r| r.open_record(rec, now));
        self.selected = rec.subtasks.first().map(|s| s.id.clone());
        self.task_input = rec.task.clone();
        self.graph_view = GraphView::FIT;
    }

    /// Start planning + execution for `task` in the background.
    pub fn start(&mut self, cfg: RunnerConfig, task: String, providers: Vec<OrchestratorProvider>) {
        self.update(|r| r.start(cfg, task, providers));
    }

    /// Like `start`, with a longer text for the planner than the one shown.
    pub fn start_with_context(
        &mut self,
        cfg: RunnerConfig,
        task: String,
        planner_task: String,
        providers: Vec<OrchestratorProvider>,
    ) {
        self.update(|r| r.start_with_context(cfg, task, planner_task, providers));
    }

    /// Leave the review step and dispatch the plan.
    pub fn confirm_run(&mut self) {
        self.update(FlowRunner::confirm_run);
    }

    /// Run the current plan again from scratch.
    pub fn rerun(&mut self) {
        self.update(FlowRunner::rerun);
    }

    /// Run one finished subtask again.
    pub fn rerun_node(&mut self, id: &str) {
        self.update(|r| r.rerun_node(id));
    }

    /// Stop one running subtask.
    pub fn stop_node(&mut self, id: &str) {
        self.update(|r| r.stop_node(id));
    }

    /// Abort the run. A plan still in review is dropped and its task goes back to the input.
    pub fn stop(&mut self) {
        if !self.is_active() {
            return;
        }
        if self.phase == Phase::Review {
            self.task_input = self.task.clone();
        } else {
            self.queued.clear();
        }
        self.update(FlowRunner::stop);
    }

    /// The run `run_id`: the live one, or a stored one.
    pub fn run_record(&self, run_id: &str) -> Option<OrchestratorRunRecord> {
        let live = self.is_live_run(run_id).then(|| self.to_record()).flatten();
        live.or_else(|| self.history.iter().find(|r| r.id == run_id).cloned())
    }

    fn is_live_run(&self, run_id: &str) -> bool {
        self.viewing.is_none() && self.phase != Phase::Idle && self.run_id() == run_id
    }

    /// What a paired device may do with the live run. A run that skips permissions only moves
    /// forward from this computer.
    pub fn remote_control(
        &mut self,
        run_id: &str,
        action: FlowControlAction,
        node_id: Option<&str>,
    ) -> Result<(), &'static str> {
        if !self.is_live_run(run_id) {
            return Err(flow_errors::RUN_NOT_FOUND);
        }
        let skips = self.cfg.as_ref().is_some_and(|cfg| cfg.skip_permissions);
        match action {
            FlowControlAction::Stop => {
                if !self.is_active() {
                    return Err(flow_errors::NOT_RUNNING);
                }
                // Discarding a plan puts its task in the input; keep what is being typed.
                let draft = std::mem::take(&mut self.task_input);
                self.stop();
                if !draft.is_empty() {
                    self.task_input = draft;
                }
            }
            _ if skips => return Err(flow_errors::SKIPS_PERMISSIONS),
            FlowControlAction::ApprovePlan => {
                if self.phase != Phase::Review {
                    return Err(flow_errors::NOT_AWAITING_APPROVAL);
                }
                self.confirm_run();
            }
            FlowControlAction::Rerun => {
                let id = node_id
                    .filter(|id| {
                        let plan = self.plan.as_ref();
                        plan.is_some_and(|p| p.subtasks.iter().any(|t| t.id == *id))
                    })
                    .ok_or(flow_errors::NODE_NOT_FOUND)?;
                if !self.can_rerun_node(id) {
                    return Err(flow_errors::CANNOT_RERUN);
                }
                self.rerun_node(id);
            }
            FlowControlAction::Unknown => return Err(flow_errors::UNKNOWN_ACTION),
        }
        Ok(())
    }

    /// Apply what the workers reported. Called on every tick while a run is active.
    pub fn poll(&mut self, now: Instant) {
        self.update(|r| r.poll(now));
    }

    #[cfg(test)]
    fn load_history(&mut self) {
        let runs = orbit_core::orchestrator_history::load_runs_in(&self.history_dir);
        self.merge_history(runs);
    }

    /// Keep a message sent while the orchestrator is busy.
    pub fn enqueue(&mut self, message: &str, target: RunTarget) {
        let text = message.trim().to_string();
        if !text.is_empty() {
            self.queued.push(QueuedTask { text, target });
        }
    }

    /// Take the next queued message once the run finished well.
    pub fn take_next_followup(&mut self) -> Option<Followup> {
        if self.phase != Phase::Finished || self.queued.is_empty() || self.viewing.is_some() {
            return None;
        }
        let QueuedTask { text: next, target } = self.queued.remove(0);
        if self.cfg.as_ref().is_some_and(|cfg| cfg.cwd != target.cwd) {
            // Another project: what the previous run did has nothing to do with this request.
            return Some(Followup {
                task: next.clone(),
                planner_task: next,
                target,
            });
        }
        let summary = self.summary.as_deref().unwrap_or("").trim();
        let summary: String = summary.chars().take(FOLLOWUP_CONTEXT_CHARS).collect();
        let planner_task = format!(
            "Context: previous user request:\n{}\n\nResult of the previous run:\n{summary}\n\n\
             New user request (continue from what has already been done):\n{next}",
            self.task
        );
        Some(Followup {
            task: next,
            planner_task,
            target,
        })
    }

    pub fn selected_run(&self) -> Option<&SubtaskRun> {
        let id = self.selected.as_ref()?;
        self.runs.iter().find(|r| &r.id == id)
    }

    pub fn selected_subtask(&self) -> Option<&PlanSubtask> {
        let id = self.selected.as_ref()?;
        self.plan.as_ref()?.subtasks.iter().find(|t| &t.id == id)
    }

    /// Summary of the run on screen: the live one, or the stored record of a past run that is
    /// open read-only ([`FlowRunner::flow_summary`] leaves that case out).
    pub fn displayed_summary(&self) -> Option<FlowRunSummary> {
        match &self.viewing {
            Some(id) => self.history.iter().find(|r| &r.id == id).map(Into::into),
            None => self.flow_summary(),
        }
    }

    /// Resolves the provider [`AgentKind`] for a subtask, from either the live config or the
    /// summary of a viewed past run.
    pub fn subtask_agent_kind(&self, id: &str, tier: TaskTier) -> AgentKind {
        if let Some(cfg) = &self.cfg {
            return cfg.resolve_model(id, tier).0;
        }
        if let Some(summary) = self.displayed_summary() {
            if let Some(kind) = summary
                .nodes
                .iter()
                .find(|n| n.id == id)
                .and_then(|n| n.provider.as_deref())
                .and_then(AgentKind::from_id)
            {
                return kind;
            }
            if let Some(kind) = AgentKind::from_id(&summary.provider) {
                return kind;
            }
        }
        AgentKind::Claude
    }
}

pub fn state_color(state: SubtaskState, t: &ThemeTokens) -> Color {
    match state {
        SubtaskState::Pending => t.fg4,
        SubtaskState::Running => t.accent,
        SubtaskState::Done => t.success,
        SubtaskState::Failed => t.danger,
        SubtaskState::Skipped => t.text_muted,
        SubtaskState::Attention => t.warning,
    }
}

/// Format micro-dollars (1 USD = 1,000,000) as a compact USD label (`$0.28`).
pub fn format_cost_micros(micros: u64) -> String {
    let usd = micros as f64 / 1_000_000.0;
    if usd < 0.01 && micros > 0 {
        "<$0.01".to_string()
    } else {
        format!("${usd:.2}")
    }
}

/// One node as drawn on the Flow graph canvas.
pub struct GraphNode {
    pub id: String,
    pub title: String,
    /// Provider brand shown in the 28x28 rounded badge.
    pub kind: AgentKind,
    /// Secondary line below the title (`Provider · model`).
    pub subtitle: String,
    /// Worktree, diff, or read-only context line.
    pub worktree: String,
    /// Tier bars shown on the bottom-left (`None` for advisor nodes).
    pub tier: Option<TaskTier>,
    /// Right-aligned footer metric (cost when known, otherwise duration or status).
    pub footer_right: String,
    /// Formatted duration shown in the timeline lanes.
    pub duration: Option<String>,
    pub state: SubtaskState,
    /// Advisor call (ADVISOR mode), drawn with an accent outline.
    pub advisor: bool,
}

/// Zoom/pan of the graph canvas. `scale == 1.0` with a zero offset is the
/// automatic framing ("fit"): `screen = offset + scale * world`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GraphView {
    pub scale: f32,
    pub offset: Vector,
}

pub const ZOOM_MIN: f32 = 0.5;
pub const ZOOM_MAX: f32 = 2.0;

impl GraphView {
    pub const FIT: GraphView = GraphView {
        scale: 1.0,
        offset: Vector { x: 0.0, y: 0.0 },
    };

    pub fn to_world(self, p: Point) -> Point {
        Point::new(
            (p.x - self.offset.x) / self.scale,
            (p.y - self.offset.y) / self.scale,
        )
    }

    #[cfg(test)]
    pub fn to_screen(self, p: Point) -> Point {
        Point::new(
            p.x * self.scale + self.offset.x,
            p.y * self.scale + self.offset.y,
        )
    }

    /// Zoom by `factor` keeping the world point under `cursor` fixed.
    pub fn zoom_at(self, cursor: Point, factor: f32) -> Self {
        let scale = (self.scale * factor).clamp(ZOOM_MIN, ZOOM_MAX);
        let k = scale / self.scale;
        Self {
            scale,
            offset: Vector::new(
                cursor.x - (cursor.x - self.offset.x) * k,
                cursor.y - (cursor.y - self.offset.y) * k,
            ),
        }
    }

    pub fn panned(self, by: Vector) -> Self {
        Self {
            offset: self.offset + by,
            ..self
        }
    }

    pub fn is_fit(self) -> bool {
        self == Self::FIT
    }
}

impl Default for GraphView {
    fn default() -> Self {
        Self::FIT
    }
}

/// One waterfall bar: node index and the [start, end] span from run start.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WfBar {
    pub node: usize,
    pub start: Duration,
    pub end: Duration,
}

/// Fixed vertical step between waterfall rows.
pub const WF_ROW: f32 = 16.0;
/// Largest visible waterfall area; taller content scrolls.
pub const WF_VISIBLE_H: f32 = 100.0;
const WF_LABEL_W: f32 = 140.0;
const WF_PAD: f32 = 16.0;
const WF_TOP: f32 = 4.0;
const WF_BAR_H: f32 = 6.0;

/// Horizontal geometry `(x, width)` of a bar inside `[x0, x0 + width]` for a
/// run lasting `total`. A zero total yields a minimal bar at the origin.
pub fn waterfall_span(
    start: Duration,
    end: Duration,
    total: Duration,
    x0: f32,
    width: f32,
) -> (f32, f32) {
    let t = total.as_secs_f32();
    if t <= 0.0 {
        return (x0, 2.0_f32.min(width));
    }
    let a = (start.as_secs_f32() / t).clamp(0.0, 1.0);
    let b = (end.as_secs_f32() / t).clamp(a, 1.0);
    (x0 + a * width, ((b - a) * width).max(2.0).min(width))
}

/// Total scrollable content height for `n` waterfall rows.
pub fn waterfall_content_height(n: usize) -> f32 {
    n as f32 * WF_ROW + WF_TOP
}

/// Height of the waterfall viewport: no empty space up to six rows, then it
/// stops growing and the content scrolls.
pub fn waterfall_visible_height(n: usize) -> f32 {
    waterfall_content_height(n).min(WF_VISIBLE_H)
}

/// Row under `y` (relative to the top of the scrolled content), if any.
pub fn waterfall_row_at(y: f32, n: usize) -> Option<usize> {
    let rel = y - WF_TOP;
    if rel < 0.0 {
        return None;
    }
    let row = (rel / WF_ROW) as usize;
    (row < n).then_some(row)
}

/// Short model label: drops the effort suffix and a trailing date stamp.
pub fn short_model(label: &str) -> String {
    let base = label.split(" (").next().unwrap_or(label).trim();
    let base = match base.rsplit_once('-') {
        Some((head, tail)) if tail.len() == 8 && tail.chars().all(|c| c.is_ascii_digit()) => head,
        _ => base,
    };
    truncate_chars(base, 22)
}

/// Graph canvas: dot grid, Bézier edges and 196x60 nodes; click selects,
/// wheel zooms, dragging the background pans; a waterfall sits at the base.
pub struct GraphCanvas<Message> {
    pub nodes: Vec<GraphNode>,
    pub levels: Vec<usize>,
    /// (from, to) node indices: `from` is the dependency.
    pub edges: Vec<(usize, usize)>,
    pub selected: Option<usize>,
    pub tokens: ThemeTokens,
    pub ui_font: Font,
    pub mono_font: Font,
    pub dash_offset: usize,
    pub view: GraphView,
    pub bars: Vec<WfBar>,
    pub total: Duration,
    pub on_select: fn(String) -> Message,
    pub on_view: fn(GraphView) -> Message,
}

pub const NODE_W: f32 = 224.0;
pub const NODE_H: f32 = 104.0;
const COL_GAP: f32 = 40.0;
const ROW_GAP: f32 = 20.0;
const FIT_BTN: Size = Size {
    width: 84.0,
    height: 22.0,
};

impl<Message> GraphCanvas<Message> {
    pub fn from_state(
        st: &OrchestratorState,
        tokens: ThemeTokens,
        ui_font: Font,
        mono_font: Font,
        now: Instant,
        on_select: fn(String) -> Message,
        on_view: fn(GraphView) -> Message,
    ) -> Option<Self> {
        let plan = st.plan.as_ref()?;
        let summary = st.displayed_summary();
        let node_summaries: HashMap<&str, &orbit_core::flow::FlowNodeSummary> = summary
            .as_ref()
            .map(|s| s.nodes.iter().map(|n| (n.id.as_str(), n)).collect())
            .unwrap_or_default();
        let index: HashMap<&str, usize> = plan
            .subtasks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id.as_str(), i))
            .collect();
        let nodes = plan
            .subtasks
            .iter()
            .map(|t| {
                let run = st.runs.iter().find(|r| r.id == t.id);
                let state = run.map_or(SubtaskState::Pending, |r| r.state);
                let kind = st.subtask_agent_kind(&t.id, t.tier);
                let model = short_model(&st.model_label(&t.id, t.tier));
                let provider_short = short_provider_name(kind);
                let subtitle = if model.is_empty() {
                    provider_short.to_string()
                } else {
                    format!("{provider_short} · {model}")
                };
                let flow_node = node_summaries.get(t.id.as_str()).copied();
                let worktree = node_worktree_label(t.changes_code, flow_node);
                let duration = run.and_then(|r| r.elapsed(now)).map(format_duration);
                let cost_micros = flow_node.map_or(0, |n| n.cost_micros);
                let footer_right = if cost_micros > 0 {
                    format_cost_micros(cost_micros)
                } else if let Some(d) = &duration {
                    d.clone()
                } else if state == SubtaskState::Pending {
                    from_english("queued").to_string()
                } else {
                    String::new()
                };
                GraphNode {
                    id: t.id.clone(),
                    title: run.map_or_else(|| t.title.clone(), |r| r.title.clone()),
                    kind,
                    subtitle,
                    worktree,
                    tier: Some(t.tier),
                    footer_right,
                    duration,
                    state,
                    advisor: false,
                }
            })
            .chain(st.advisor_calls.iter().enumerate().map(|(i, c)| {
                let id = advisor_node_id(i);
                let duration = c.elapsed(now).map(format_duration);
                let cost = st
                    .usage_of(&id)
                    .cost_usd
                    .map(orbit_core::flow::usd_to_micros)
                    .unwrap_or(0);
                let footer_right = if cost > 0 {
                    format_cost_micros(cost)
                } else {
                    duration.clone().unwrap_or_default()
                };
                GraphNode {
                    id,
                    title: crate::i18n::from_english("Advisor").to_string(),
                    kind: c.kind,
                    subtitle: format!("{} · {}", tr(c.point.short_name()), short_model(&c.model)),
                    worktree: from_english("advisor · read-only").to_string(),
                    tier: Some(TaskTier::Heavy),
                    footer_right,
                    duration,
                    state: c.state,
                    advisor: true,
                }
            }))
            .collect();
        let calls: Vec<(AdvisorPoint, Option<String>)> = st
            .advisor_calls
            .iter()
            .map(|c| (c.point, c.subtask.clone()))
            .collect();
        let advisor = advisor_graph(plan, &calls);
        let edges: Vec<(usize, usize)> = plan
            .subtasks
            .iter()
            .enumerate()
            .flat_map(|(i, t)| {
                t.depends_on
                    .iter()
                    .filter_map(|d| index.get(d.as_str()).map(|&j| (j, i)))
                    .collect::<Vec<_>>()
            })
            .chain(advisor.edges)
            .collect();
        let selected = st.selected.as_ref().and_then(|id| {
            index
                .get(id.as_str())
                .copied()
                .or_else(|| advisor_call_index(id).map(|c| plan.subtasks.len() + c))
        });
        let dash_offset = (now_millis() / 80) % 8;
        let mut bars = Vec::new();
        if let Some(base) = st.started_at {
            for (i, t) in plan.subtasks.iter().enumerate() {
                let Some(run) = st.runs.iter().find(|r| r.id == t.id) else {
                    continue;
                };
                let (Some(s), Some(d)) = (run.started_at, run.elapsed(now)) else {
                    continue;
                };
                let start = s.saturating_duration_since(base);
                bars.push(WfBar {
                    node: i,
                    start,
                    end: start + d,
                });
            }
            for (k, c) in st.advisor_calls.iter().enumerate() {
                let Some(d) = c.elapsed(now) else {
                    continue;
                };
                let start = c.started_at.saturating_duration_since(base);
                let bar = WfBar {
                    node: plan.subtasks.len() + k,
                    start,
                    end: start + d,
                };
                // The plan review comes before every subtask.
                if c.point == AdvisorPoint::Plan {
                    bars.insert(0, bar);
                } else {
                    bars.push(bar);
                }
            }
        }
        let total = bars.iter().map(|b| b.end).max().unwrap_or_default();
        Some(Self {
            nodes,
            levels: advisor.levels,
            edges,
            selected,
            tokens,
            ui_font,
            mono_font,
            dash_offset,
            view: st.graph_view,
            bars,
            total,
            on_select,
            on_view,
        })
    }

    /// Area occupied by the graph (the whole canvas).
    fn graph_size(&self, bounds: Size) -> Size {
        Size::new(bounds.width.max(1.0), bounds.height.max(1.0))
    }

    /// Detach the waterfall data into its own scrollable widget.
    pub fn waterfall(&self) -> Option<WaterfallCanvas<Message>> {
        if self.bars.is_empty() {
            return None;
        }
        Some(WaterfallCanvas {
            rows: self
                .bars
                .iter()
                .map(|b| {
                    let n = &self.nodes[b.node];
                    WfRow {
                        id: n.id.clone(),
                        title: n.title.clone(),
                        state: n.state,
                        selected: self.selected == Some(b.node),
                        start: b.start,
                        end: b.end,
                        duration_label: n.duration.clone().unwrap_or_default(),
                    }
                })
                .collect(),
            total: self.total,
            tokens: self.tokens,
            mono_font: self.mono_font,
            on_select: self.on_select,
        })
    }

    fn fit_button(&self, bounds: Size) -> Rectangle {
        let g = self.graph_size(bounds);
        Rectangle::new(
            Point::new(
                g.width - FIT_BTN.width - 8.0,
                g.height - FIT_BTN.height - 8.0,
            ),
            FIT_BTN,
        )
    }

    /// Node rectangles laid out in dependency columns, centered in `size`.
    pub fn layout(&self, size: Size) -> Vec<Rectangle> {
        let cols = self.levels.iter().copied().max().map_or(0, |m| m + 1);
        let mut per_col: Vec<Vec<usize>> = vec![Vec::new(); cols];
        for (i, &l) in self.levels.iter().enumerate() {
            per_col[l].push(i);
        }
        let total_w = cols as f32 * NODE_W + cols.saturating_sub(1) as f32 * COL_GAP;
        let x0 = ((size.width - total_w) / 2.0).max(24.0);
        let mut rects = vec![Rectangle::default(); self.levels.len()];
        for (c, items) in per_col.iter().enumerate() {
            let col_h =
                items.len() as f32 * NODE_H + items.len().saturating_sub(1) as f32 * ROW_GAP;
            let y0 = ((size.height - col_h) / 2.0).max(24.0);
            for (r, &i) in items.iter().enumerate() {
                rects[i] = Rectangle {
                    x: x0 + c as f32 * (NODE_W + COL_GAP),
                    y: y0 + r as f32 * (NODE_H + ROW_GAP),
                    width: NODE_W,
                    height: NODE_H,
                };
            }
        }
        rects
    }

    /// Automatic framing: shrink (never enlarge) around the area center so the
    /// whole graph fits, expressed as a view.
    fn base_view(&self, size: Size) -> GraphView {
        let rects = self.layout(size);
        if rects.is_empty() {
            return GraphView::FIT;
        }
        let (mut min_x, mut min_y) = (f32::MAX, f32::MAX);
        let (mut max_x, mut max_y) = (f32::MIN, f32::MIN);
        for r in &rects {
            min_x = min_x.min(r.x);
            min_y = min_y.min(r.y);
            max_x = max_x.max(r.x + r.width);
            max_y = max_y.max(r.y + r.height);
        }
        let (cw, ch) = ((max_x - min_x).max(1.0), (max_y - min_y).max(1.0));
        let scale = ((size.width - 48.0) / cw)
            .min((size.height - 48.0) / ch)
            .clamp(0.3, 1.0);
        if scale >= 1.0 {
            return GraphView::FIT;
        }
        // Map the content center to the area center.
        let (cx, cy) = ((min_x + max_x) / 2.0, (min_y + max_y) / 2.0);
        GraphView {
            scale,
            offset: Vector::new(
                size.width / 2.0 - scale * cx,
                size.height / 2.0 - scale * cy,
            ),
        }
    }

    /// Base framing composed with the user's zoom/pan.
    fn effective_view(&self, size: Size) -> GraphView {
        let b = self.base_view(size);
        GraphView {
            scale: self.view.scale * b.scale,
            offset: self.view.offset + b.offset * self.view.scale,
        }
    }

    /// Node under the screen point `p` (relative to the canvas), honoring zoom/pan.
    fn hit_at(&self, bounds: Size, p: Point) -> Option<usize> {
        let g = self.graph_size(bounds);
        if p.y >= g.height {
            return None;
        }
        let w = self.effective_view(g).to_world(p);
        self.layout(g).iter().position(|r| r.contains(w))
    }
}

fn now_millis() -> usize {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as usize)
        .unwrap_or(0)
}

fn fade(c: Color, a: f32) -> Color {
    Color { a: c.a * a, ..c }
}

pub fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Interaction state kept by the canvas widget between events.
#[derive(Default)]
pub struct GraphInteraction {
    /// Drag in progress: cursor start and the view at that moment.
    drag: Option<(Point, GraphView)>,
    last_click: Option<Instant>,
}

impl<Message> canvas::Program<Message> for GraphCanvas<Message> {
    type State = GraphInteraction;

    fn update(
        &self,
        state: &mut GraphInteraction,
        event: canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> (canvas::event::Status, Option<Message>) {
        use canvas::event::Status::{Captured, Ignored};
        let size = bounds.size();
        let g = self.graph_size(size);
        let canvas::Event::Mouse(ev) = event else {
            return (Ignored, None);
        };
        match ev {
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                let Some(p) = cursor.position_in(bounds) else {
                    return (Ignored, None);
                };
                if !self.view.is_fit() && self.fit_button(size).contains(p) {
                    state.drag = None;
                    return (Captured, Some((self.on_view)(GraphView::FIT)));
                }
                if let Some(i) = self.hit_at(size, p) {
                    return (Captured, Some((self.on_select)(self.nodes[i].id.clone())));
                }
                // Background: double click re-fits, otherwise start panning.
                let now = Instant::now();
                let double = state
                    .last_click
                    .is_some_and(|t| now.duration_since(t) < Duration::from_millis(350));
                if double {
                    state.last_click = None;
                    state.drag = None;
                    return (Captured, Some((self.on_view)(GraphView::FIT)));
                }
                state.last_click = Some(now);
                state.drag = Some((p, self.view));
                (Captured, None)
            }
            mouse::Event::CursorMoved { .. } => {
                let Some((start, view0)) = state.drag else {
                    return (Ignored, None);
                };
                let Some(pos) = cursor.position() else {
                    return (Ignored, None);
                };
                let p = Point::new(pos.x - bounds.x, pos.y - bounds.y);
                let delta = Vector::new(p.x - start.x, p.y - start.y);
                (Captured, Some((self.on_view)(view0.panned(delta))))
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) => {
                if state.drag.take().is_some() {
                    (Captured, None)
                } else {
                    (Ignored, None)
                }
            }
            mouse::Event::WheelScrolled { delta } => {
                let Some(p) = cursor.position_in(bounds) else {
                    return (Ignored, None);
                };
                if p.y >= g.height {
                    return (Ignored, None);
                }
                let y = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => y,
                    mouse::ScrollDelta::Pixels { y, .. } => y / 40.0,
                };
                if y == 0.0 {
                    return (Ignored, None);
                }
                let view = self.view.zoom_at(p, 1.12_f32.powf(y));
                (Captured, Some((self.on_view)(view)))
            }
            _ => (Ignored, None),
        }
    }

    fn mouse_interaction(
        &self,
        state: &GraphInteraction,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.drag.is_some() {
            return mouse::Interaction::Grabbing;
        }
        let Some(p) = cursor.position_in(bounds) else {
            return mouse::Interaction::default();
        };
        if self.fit_button(bounds.size()).contains(p) || self.hit_at(bounds.size(), p).is_some() {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        _state: &GraphInteraction,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let t = self.tokens;
        let g = self.graph_size(bounds.size());
        let mut frame = Frame::new(renderer, bounds.size());

        // Dot grid every 24px (screen space, fixed).
        let mut y = 12.0;
        while y < g.height {
            let mut x = 12.0;
            while x < g.width {
                frame.fill_rectangle(Point::new(x, y), Size::new(1.2, 1.2), t.line2);
                x += 24.0;
            }
            y += 24.0;
        }

        let rects = self.layout(g);
        let view = self.effective_view(g);
        frame.with_clip(Rectangle::new(Point::ORIGIN, g), |frame| {
            frame.translate(view.offset);
            frame.scale(view.scale);
            self.draw_graph(frame, &rects);
        });

        // "Centralizar": discreet text button in the bottom-right corner.
        let btn = self.fit_button(bounds.size());
        if !self.view.is_fit() {
            frame.fill_text(canvas::Text {
                content: tr("Centralizar").to_string(),
                position: Point::new(btn.x + btn.width - 8.0, btn.y + btn.height / 2.0),
                color: t.text_muted,
                size: Pixels(11.5),
                font: self.ui_font,
                horizontal_alignment: alignment::Horizontal::Right,
                vertical_alignment: alignment::Vertical::Center,
                ..canvas::Text::default()
            });
        }

        vec![frame.into_geometry()]
    }
}

impl<Message> GraphCanvas<Message> {
    fn draw_graph(&self, frame: &mut Frame, rects: &[Rectangle]) {
        let t = self.tokens;
        // Edges: Bézier from the right center of the dependency to the left center of the
        // dependent. Active edges (into running or attention nodes) are dashed accent; done edges
        // are muted `fg4`.
        for &(from, to) in &self.edges {
            let (a, b) = (rects[from], rects[to]);
            let p0 = Point::new(a.x + a.width, a.y + a.height / 2.0);
            let p1 = Point::new(b.x, b.y + b.height / 2.0);
            let dx = ((p1.x - p0.x) / 2.0).max(20.0);
            let path = CanvasPath::new(|p| {
                p.move_to(p0);
                p.bezier_curve_to(Point::new(p0.x + dx, p0.y), Point::new(p1.x - dx, p1.y), p1);
            });
            let to_state = self.nodes[to].state;
            let active = matches!(to_state, SubtaskState::Running | SubtaskState::Attention);
            let color = if active {
                t.accent
            } else if to_state == SubtaskState::Done {
                t.fg4
            } else {
                t.line2
            };
            let mut stroke = Stroke::default().with_width(1.5).with_color(color);
            if active {
                stroke.line_dash = LineDash {
                    segments: &[5.0, 6.0],
                    offset: self.dash_offset,
                };
            }
            frame.stroke(&path, stroke);
        }

        for (i, (node, r)) in self.nodes.iter().zip(rects).enumerate() {
            let pending = node.state == SubtaskState::Pending;
            let alpha = if pending { 0.68 } else { 1.0 };
            let selected = self.selected == Some(i);

            // Soft outer halo on selected or running nodes (matching the Flow v2 prototype).
            if node.state == SubtaskState::Running {
                let glow = CanvasPath::rounded_rectangle(
                    Point::new(r.x - 2.0, r.y - 2.0),
                    Size::new(r.width + 4.0, r.height + 4.0),
                    14.0.into(),
                );
                frame.stroke(
                    &glow,
                    Stroke::default()
                        .with_width(3.0)
                        .with_color(fade(t.accent, 0.14)),
                );
            }
            if selected {
                let halo = CanvasPath::rounded_rectangle(
                    Point::new(r.x - 2.0, r.y - 2.0),
                    Size::new(r.width + 4.0, r.height + 4.0),
                    14.0.into(),
                );
                frame.stroke(
                    &halo,
                    Stroke::default().with_width(3.0).with_color(t.accent_tint),
                );
            }

            let shape = CanvasPath::rounded_rectangle(r.position(), r.size(), 12.0.into());
            frame.fill(&shape, t.raised);
            let (ring, width) = if selected {
                (t.accent, 1.5)
            } else if node.state == SubtaskState::Attention {
                (t.warning, 1.25)
            } else if node.advisor {
                (fade(t.accent, 0.35 * alpha), 1.0)
            } else {
                (t.line2, 1.0)
            };
            let mut border_stroke = Stroke::default().with_width(width).with_color(ring);
            if pending && !selected {
                border_stroke.line_dash = LineDash {
                    segments: &[4.0, 4.0],
                    offset: 0,
                };
            }
            frame.stroke(&shape, border_stroke);

            // Row 1: 28x28 rounded brand badge + title + subtitle + status dot.
            let badge_pos = Point::new(r.x + 12.0, r.y + 11.0);
            let badge = CanvasPath::rounded_rectangle(badge_pos, Size::new(28.0, 28.0), 8.0.into());
            frame.fill(&badge, fade(t.sel, alpha));
            crate::icons::draw_agent_brand(
                frame,
                node.kind,
                Rectangle::new(
                    Point::new(badge_pos.x + 5.5, badge_pos.y + 5.5),
                    Size::new(17.0, 17.0),
                ),
                t.is_light,
            );

            frame.fill_text(canvas::Text {
                content: truncate_chars(&node.title, 20),
                position: Point::new(r.x + 49.0, r.y + 18.0),
                color: fade(t.text_primary, alpha),
                size: Pixels(13.0),
                font: self.ui_font,
                vertical_alignment: alignment::Vertical::Center,
                ..canvas::Text::default()
            });
            frame.fill_text(canvas::Text {
                content: truncate_chars(&node.subtitle, 24),
                position: Point::new(r.x + 49.0, r.y + 33.5),
                color: fade(t.text_muted, alpha),
                size: Pixels(11.0),
                font: self.ui_font,
                vertical_alignment: alignment::Vertical::Center,
                ..canvas::Text::default()
            });

            // Status dot on the top-right, with soft ring for active/attention states.
            let dot_center = Point::new(r.x + r.width - 15.5, r.y + 25.0);
            let dot_color = state_color(node.state, &t);
            if matches!(node.state, SubtaskState::Running | SubtaskState::Attention) {
                frame.fill(&CanvasPath::circle(dot_center, 6.5), fade(dot_color, 0.18));
            }
            frame.fill(&CanvasPath::circle(dot_center, 3.5), fade(dot_color, alpha));

            // Row 2: worktree / diff summary in mono.
            frame.fill_text(canvas::Text {
                content: truncate_chars(&node.worktree, 30),
                position: Point::new(r.x + 12.0, r.y + 59.0),
                color: fade(t.text_muted, alpha),
                size: Pixels(11.0),
                font: self.mono_font,
                vertical_alignment: alignment::Vertical::Center,
                ..canvas::Text::default()
            });

            // Row 3: 3-bar tier signal indicator + tier label on left; cost/duration on right.
            let footer_y = r.y + r.height - 17.0;
            if let Some(tier) = node.tier {
                let lit = match tier {
                    TaskTier::Light => 1,
                    TaskTier::Standard => 2,
                    TaskTier::Heavy => 3,
                };
                let bar_heights = [4.0_f32, 6.5, 9.0];
                let base_y = footer_y + 4.5;
                for (idx, h) in bar_heights.iter().enumerate() {
                    let bar_color = if idx < lit { t.text_secondary } else { t.fg4 };
                    frame.fill_rectangle(
                        Point::new(r.x + 12.0 + idx as f32 * 5.0, base_y - *h),
                        Size::new(3.0, *h),
                        fade(bar_color, alpha),
                    );
                }
                frame.fill_text(canvas::Text {
                    content: tr(tier.display_name()).to_string(),
                    position: Point::new(r.x + 31.0, footer_y),
                    color: fade(t.text_secondary, alpha),
                    size: Pixels(11.5),
                    font: self.ui_font,
                    vertical_alignment: alignment::Vertical::Center,
                    ..canvas::Text::default()
                });
            }
            if !node.footer_right.is_empty() {
                frame.fill_text(canvas::Text {
                    content: node.footer_right.clone(),
                    position: Point::new(r.x + r.width - 12.0, footer_y),
                    color: fade(t.text_secondary, alpha),
                    size: Pixels(11.5),
                    font: self.mono_font,
                    horizontal_alignment: alignment::Horizontal::Right,
                    vertical_alignment: alignment::Vertical::Center,
                    ..canvas::Text::default()
                });
            }
        }
    }
}

/// Short display name for a provider inside compact Flow node cards.
pub fn short_provider_name(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Claude => "Claude",
        AgentKind::Codex => "Codex",
        AgentKind::Agy => "Antigravity",
        AgentKind::Copilot => "Copilot",
        AgentKind::OpenCode => "OpenCode",
        AgentKind::Qwen => "Qwen",
    }
}

/// Compact worktree / diff / commit line shown in the middle of a Flow node card.
fn node_worktree_label(
    changes_code: bool,
    flow_node: Option<&orbit_core::flow::FlowNodeSummary>,
) -> String {
    if let Some(node) = flow_node {
        if node.files_changed > 0 || node.additions > 0 || node.deletions > 0 {
            let mut line = format!(
                "{} {} · +{} -{}",
                node.files_changed,
                if node.files_changed == 1 {
                    from_english("file")
                } else {
                    from_english("files")
                },
                node.additions,
                node.deletions
            );
            if let Some(commit) = &node.commit {
                let short: String = commit.chars().take(7).collect();
                if !short.is_empty() {
                    line.push_str(&format!(" · {short}"));
                }
            }
            return line;
        }
        if let Some(commit) = &node.commit {
            let short: String = commit.chars().take(7).collect();
            if !short.is_empty() {
                return format!("worktree · {short}");
            }
        }
    }
    if changes_code {
        from_english("git worktree (isolated)").to_string()
    } else {
        from_english("main (read-only)").to_string()
    }
}

/// Subtle 24px dot-grid background shared by the empty/overview Flow canvas.
pub struct DotGridCanvas {
    pub dot_color: Color,
}

impl<Message> canvas::Program<Message> for DotGridCanvas {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let mut y = 12.0;
        while y < bounds.height {
            let mut x = 12.0;
            while x < bounds.width {
                frame.fill_rectangle(Point::new(x, y), Size::new(1.2, 1.2), self.dot_color);
                x += 24.0;
            }
            y += 24.0;
        }
        vec![frame.into_geometry()]
    }
}

/// One waterfall row.
#[derive(Debug, Clone)]
pub struct WfRow {
    pub id: String,
    pub title: String,
    pub state: SubtaskState,
    pub selected: bool,
    pub start: Duration,
    pub end: Duration,
    pub duration_label: String,
}

/// Waterfall timeline drawn inside a vertical `Scrollable`; the canvas is as
/// tall as its content so the cursor position is already scroll-relative.
pub struct WaterfallCanvas<Message> {
    pub rows: Vec<WfRow>,
    pub total: Duration,
    pub tokens: ThemeTokens,
    pub mono_font: Font,
    pub on_select: fn(String) -> Message,
}

impl<Message> WaterfallCanvas<Message> {
    pub fn content_height(&self) -> f32 {
        waterfall_content_height(self.rows.len())
    }

    pub fn visible_height(&self) -> f32 {
        waterfall_visible_height(self.rows.len())
    }
}

impl<Message> canvas::Program<Message> for WaterfallCanvas<Message> {
    type State = ();

    fn update(
        &self,
        _state: &mut (),
        event: canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> (canvas::event::Status, Option<Message>) {
        if let canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) = event {
            if let Some(p) = cursor.position_in(bounds) {
                if let Some(r) = waterfall_row_at(p.y, self.rows.len()) {
                    return (
                        canvas::event::Status::Captured,
                        Some((self.on_select)(self.rows[r].id.clone())),
                    );
                }
            }
        }
        (canvas::event::Status::Ignored, None)
    }

    fn mouse_interaction(
        &self,
        _state: &(),
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        match cursor.position_in(bounds) {
            Some(p) if waterfall_row_at(p.y, self.rows.len()).is_some() => {
                mouse::Interaction::Pointer
            }
            _ => mouse::Interaction::default(),
        }
    }

    fn draw(
        &self,
        _state: &(),
        renderer: &iced::Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let t = self.tokens;
        let mut frame = Frame::new(renderer, bounds.size());
        let x0 = WF_PAD + WF_LABEL_W;
        let time_col_w = 64.0;
        let track_w = (bounds.width - x0 - time_col_w - WF_PAD).max(1.0);
        for (row, bar) in self.rows.iter().enumerate() {
            let cy = WF_TOP + row as f32 * WF_ROW + WF_ROW / 2.0;
            frame.fill_text(canvas::Text {
                content: truncate_chars(&bar.title, 19),
                position: Point::new(WF_PAD, cy),
                color: if bar.selected {
                    t.text_primary
                } else {
                    t.text_secondary
                },
                size: Pixels(11.5),
                font: self.mono_font,
                vertical_alignment: alignment::Vertical::Center,
                ..canvas::Text::default()
            });
            // Full-width subtle pill track matching the Flow v2 lanes.
            let track = CanvasPath::rounded_rectangle(
                Point::new(x0, cy - WF_BAR_H / 2.0),
                Size::new(track_w, WF_BAR_H),
                3.0.into(),
            );
            frame.fill(&track, t.sel);

            let (x, w) = waterfall_span(bar.start, bar.end, self.total, x0, track_w);
            let bar_color = if bar.state == SubtaskState::Done {
                fade(state_color(bar.state, &t), 0.7)
            } else {
                state_color(bar.state, &t)
            };
            let shape = CanvasPath::rounded_rectangle(
                Point::new(x, cy - WF_BAR_H / 2.0),
                Size::new(w, WF_BAR_H),
                3.0.into(),
            );
            frame.fill(&shape, bar_color);

            if !bar.duration_label.is_empty() {
                frame.fill_text(canvas::Text {
                    content: bar.duration_label.clone(),
                    position: Point::new(bounds.width - WF_PAD, cy),
                    color: t.text_muted,
                    size: Pixels(11.0),
                    font: self.mono_font,
                    horizontal_alignment: alignment::Horizontal::Right,
                    vertical_alignment: alignment::Vertical::Center,
                    ..canvas::Text::default()
                });
            }
        }
        vec![frame.into_geometry()]
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use orbit_core::orchestrator_advisor::{AdvisorSettings, Role};
    use orbit_core::worktree_setup::WorktreeSetup;
    use orbit_core::{model_for, ManualEntry, ManualProfile, TaskTier, MAX_PARALLEL_SUBTASKS};
    use std::path::Path;

    fn fake_cfg(cmd: &str, plan: &Path) -> RunnerConfig {
        RunnerConfig {
            kind: AgentKind::Claude,
            provider_name: "Claude Code".into(),
            program: PathBuf::from("claude-unused"),
            cwd: std::env::temp_dir(),
            fake_plan: Some(plan.to_path_buf()),
            fake_cmd: Some(cmd.to_string()),
            manual: None,
            advisor: None,
            squad: None,
            vault_context: None,
            vaults: Default::default(),
            session_env: Vec::new(),
            worktree_setup: WorktreeSetup::default(),
            skip_permissions: false,
            limits: Default::default(),
        }
    }

    fn advisor_cfg(cmd: &str, plan: &Path, max_calls: u32) -> RunnerConfig {
        let settings = AdvisorSettings {
            max_calls,
            ..AdvisorSettings::default_for(AgentKind::Claude)
        };
        fake_cfg(cmd, plan).with_advisor(settings, &[])
    }

    fn wait_until(st: &mut OrchestratorState, done: impl Fn(&OrchestratorState) -> bool) {
        let t0 = Instant::now();
        while !done(st) {
            assert!(
                t0.elapsed() < Duration::from_secs(20),
                "timeout: {:?}",
                st.phase
            );
            std::thread::sleep(Duration::from_millis(20));
            st.poll(Instant::now());
        }
    }

    fn state_in(history_dir: PathBuf) -> OrchestratorState {
        // Registered here too, so that no test depends on another one having run first.
        orbit_host::flow_text::set_localizer(crate::i18n::from_english);
        OrchestratorState::with_history(history_dir)
    }

    fn write_plan(name: &str, json: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("orbit-orch-{name}-{}.json", std::process::id()));
        std::fs::write(&p, json).unwrap();
        p
    }

    fn manual_profile() -> ManualProfile {
        let mut p = ManualProfile::default_for(AgentKind::Claude);
        p.set(
            TaskTier::Heavy,
            ManualEntry {
                provider: "codex".into(),
                model: "gpt-5".into(),
                effort: Some("high".into()),
            },
        );
        p
    }

    #[test]
    fn manual_mode_reviews_plan_then_runs_with_override() {
        let plan = write_plan(
            "manual",
            r#"{"subtasks":[
                {"id":"1","title":"One","prompt":"p1","tier":"light"},
                {"id":"2","title":"Two","prompt":"p2","tier":"heavy","depends_on":["1"]}
            ]}"#,
        );
        let dir = std::env::temp_dir().join(format!("orbit-orch-manual-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut st = state_in(dir.clone());
        let cfg =
            fake_cfg(r#"echo "done $ORBIT_SUBTASK_ID""#, &plan).with_manual(manual_profile(), &[]);
        st.start(cfg, "task".into(), Vec::new());
        wait_until(&mut st, |s| s.phase == Phase::Review);
        // Nothing is dispatched before the user confirms.
        assert!(st.is_active());
        assert_eq!(st.progress(), (0, 2));
        assert!(st.runs.iter().all(|r| r.state == SubtaskState::Pending));
        assert_eq!(st.model_label("1", TaskTier::Light), "haiku");
        assert_eq!(st.model_label("2", TaskTier::Heavy), "gpt-5 (high)");
        assert_eq!(st.subtask_provider_name("2", TaskTier::Heavy), "Codex CLI");

        // Override on one subtask only; the profile stays untouched.
        st.set_override(
            "1",
            ManualEntry {
                provider: "agy".into(),
                model: "gemini-omni-1.2-flash".into(),
                effort: Some("low".into()),
            },
        );
        assert_eq!(
            st.model_label("1", TaskTier::Light),
            "gemini-omni-1.2-flash (low)"
        );
        assert_eq!(st.model_label("2", TaskTier::Heavy), "gpt-5 (high)");
        let first = st.cfg.as_ref().unwrap().override_for("1").unwrap().clone();
        st.set_override("2", first);
        st.clear_override("2");
        assert!(st.cfg.as_ref().unwrap().override_for("2").is_none());

        st.confirm_run();
        wait_until(&mut st, |s| !s.is_active());
        assert_eq!(st.progress(), (2, 2));
        let rec = st.to_record().unwrap();
        assert_eq!(rec.subtasks[0].provider.as_deref(), Some("agy"));
        assert_eq!(rec.subtasks[1].provider.as_deref(), Some("codex"));
        assert_eq!(rec.subtasks[1].model, "gpt-5 (high)");

        // Reopened from history, per-subtask providers are shown.
        let mut fresh = state_in(dir.clone());
        fresh.open_record(&rec, Instant::now());
        assert_eq!(
            fresh.subtask_provider_name("1", TaskTier::Light),
            "Antigravity (agy)"
        );
        // Overrides cannot change once the run left Review.
        st.set_override(
            "1",
            ManualEntry::new(
                AgentKind::Claude,
                &model_for(AgentKind::Claude, TaskTier::Light),
            ),
        );
        assert_eq!(
            st.model_label("1", TaskTier::Light),
            "gemini-omni-1.2-flash (low)"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn discarding_a_reviewed_plan_returns_to_idle_keeping_the_task() {
        let plan = write_plan(
            "discard",
            r#"{"subtasks":[{"id":"1","title":"One","prompt":"p","tier":"light"}]}"#,
        );
        let dir = std::env::temp_dir().join(format!("orbit-orch-disc-{}", std::process::id()));
        let mut st = state_in(dir.clone());
        st.start(
            fake_cfg("true", &plan).with_manual(manual_profile(), &[]),
            "my task".into(),
            Vec::new(),
        );
        wait_until(&mut st, |s| s.phase == Phase::Review);
        st.stop();
        assert_eq!(st.phase, Phase::Idle);
        assert!(st.plan.is_none() && st.runs.is_empty());
        assert_eq!(st.task_input, "my task");
        assert!(st.history.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finished_run_is_persisted_and_reopens_read_only() {
        let plan = write_plan(
            "hist",
            r#"{"subtasks":[
                {"id":"1","title":"One","prompt":"p1","tier":"light"},
                {"id":"2","title":"Two","prompt":"p2","tier":"heavy","depends_on":["1"],"reason":"because"}
            ]}"#,
        );
        let dir = std::env::temp_dir().join(format!("orbit-orch-hist-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut st = state_in(dir.clone());
        assert!(st.history.is_empty());
        st.start(
            fake_cfg(r#"echo "done $ORBIT_SUBTASK_ID""#, &plan),
            "my task".into(),
            Vec::new(),
        );
        wait_until(&mut st, |s| !s.is_active());
        assert_eq!(st.history.len(), 1);
        // Saved on a background thread.
        let t0 = Instant::now();
        while orbit_core::orchestrator_history::load_runs_in(&dir).is_empty() {
            assert!(t0.elapsed() < Duration::from_secs(5), "file not written");
            std::thread::sleep(Duration::from_millis(20));
        }

        // "Reload": fresh state reads the file and rebuilds graph + inspector.
        let mut fresh = state_in(dir.clone());
        fresh.load_history();
        assert_eq!(fresh.history.len(), 1);
        let rec = fresh.history[0].clone();
        // A run of this session wins over the copy read from disk; the others are added.
        let mut stale = rec.clone();
        stale.summary = Some("stale".into());
        let mut older = rec.clone();
        older.id = "other".into();
        fresh.merge_history(vec![stale, older]);
        assert_eq!(fresh.history.len(), 2);
        assert_eq!(fresh.history[0].summary, rec.summary);
        assert_eq!(fresh.history[1].id, "other");
        assert_eq!(rec.task, "my task");
        assert_eq!(rec.subtasks[1].depends_on, ["1"]);
        fresh.open_record(&rec, Instant::now());
        assert!(fresh.is_viewing());
        assert_eq!(fresh.phase, Phase::Finished);
        assert!(!fresh.is_active());
        assert_eq!(fresh.runs.len(), 2);
        assert_eq!(fresh.runs[0].state, SubtaskState::Done);
        assert!(fresh.runs[0].output_tail.contains("done 1"));
        assert_eq!(fresh.selected_subtask().unwrap().id, "1");
        assert_eq!(fresh.progress(), (2, 2));
        assert!(fresh.summary.is_some());
        assert_eq!(
            fresh.model_label("2", TaskTier::Heavy),
            rec.subtasks[1].model
        );
        assert!(GraphCanvas::<()>::from_state(
            &fresh,
            crate::theme::tokens_from_theme(&Theme::Dark),
            Font::DEFAULT,
            Font::DEFAULT,
            Instant::now(),
            |_| (),
            |_| ()
        )
        .is_some());

        fresh.reset();
        assert_eq!(fresh.phase, Phase::Idle);
        assert!(!fresh.is_viewing() && fresh.plan.is_none() && fresh.task_input.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_file(plan);
    }

    #[test]
    fn empty_history_loads_empty() {
        let mut st = state_in(std::env::temp_dir().join("orbit-orch-missing-xyz"));
        st.load_history();
        assert!(st.history.is_empty());
        assert!(st.current_run_id().is_none());
    }

    #[test]
    fn fake_plan_runs_end_to_end_with_skip() {
        let plan = write_plan(
            "e2e",
            r#"{"subtasks":[
                {"id":"1","title":"One","prompt":"p1","tier":"light"},
                {"id":"2","title":"Two","prompt":"p2","tier":"heavy","depends_on":["1"]},
                {"id":"3","title":"Three","prompt":"p3","tier":"standard","depends_on":["2"]},
                {"id":"4","title":"Four","prompt":"p4","tier":"light"}
            ]}"#,
        );
        let cmd =
            r#"echo "running $ORBIT_SUBTASK_ID"; [ "$ORBIT_SUBTASK_ID" = 2 ] && exit 5; exit 0"#;
        let mut st = OrchestratorState::default();
        st.start(fake_cfg(cmd, &plan), "task".into(), Vec::new());
        assert_eq!(st.phase, Phase::Planning);
        wait_until(&mut st, |s| !s.is_active());
        assert_eq!(st.phase, Phase::Finished);
        let states: Vec<_> = st.runs.iter().map(|r| r.state).collect();
        assert_eq!(
            states,
            [
                SubtaskState::Done,
                SubtaskState::Failed,
                SubtaskState::Skipped,
                SubtaskState::Done
            ]
        );
        assert_eq!(st.runs[1].exit_code, Some(5));
        assert!(st.runs[0].output_tail.contains("running 1"));
        let md = st.summary.clone().unwrap();
        assert!(md.contains("Done with failures"));
        assert_eq!(st.summary_content.text().trim_end(), md.trim_end());

        // Rerun the same plan.
        st.rerun();
        assert_eq!(st.phase, Phase::Running);
        wait_until(&mut st, |s| !s.is_active());
        assert_eq!(st.runs[3].state, SubtaskState::Done);
        let _ = std::fs::remove_file(plan);
    }

    #[test]
    fn past_run_opened_read_only_keeps_its_summary_and_provider() {
        let plan = write_plan(
            "viewing",
            r#"{"subtasks":[{"id":"a","prompt":"p","tier":"light"}]}"#,
        );
        let dir = std::env::temp_dir().join(format!("orbit-orch-viewing-{}", std::process::id()));
        let mut st = state_in(dir.clone());
        let mut cfg = fake_cfg("exit 0", &plan);
        cfg.kind = AgentKind::Codex;
        st.start(cfg, "t".into(), Vec::new());
        wait_until(&mut st, |s| !s.is_active());
        let record = st.history.first().cloned().expect("stored run");

        st.open_record(&record, Instant::now());

        assert!(st.flow_summary().is_none());
        let summary = st.displayed_summary().expect("viewed run");
        assert_eq!(summary.id, record.id);
        assert_eq!(
            st.subtask_agent_kind("a", TaskTier::Light),
            AgentKind::Codex
        );
        let _ = std::fs::remove_file(plan);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_device_approves_stops_and_reruns_only_the_live_run() {
        use FlowControlAction::{ApprovePlan, Rerun, Stop};
        let dir = std::env::temp_dir().join(format!("orbit-remote-ctl-{}", std::process::id()));
        let plan = write_plan(
            "remote-ctl",
            r#"{"subtasks":[{"id":"a","title":"A","prompt":"p","tier":"light"}]}"#,
        );
        let mut st = state_in(dir.clone());
        let mut cfg = fake_cfg("true", &plan);
        cfg.limits.require_approval = true;
        st.start(cfg, "task".into(), Vec::new());
        let run = st.run_id().to_string();
        assert_eq!(
            st.remote_control(&run, ApprovePlan, None),
            Err(flow_errors::NOT_AWAITING_APPROVAL)
        );
        wait_until(&mut st, |st| st.phase == Phase::Review);
        // Nothing ran before the approval.
        assert!(st.runs.iter().all(|r| r.state == SubtaskState::Pending));
        for action in [ApprovePlan, Stop] {
            assert_eq!(
                st.remote_control("other", action, None),
                Err(flow_errors::RUN_NOT_FOUND)
            );
        }
        st.task_input = "draft".into();
        assert_eq!(st.remote_control(&run, ApprovePlan, None), Ok(()));
        wait_until(&mut st, |st| st.phase == Phase::Finished);
        assert_eq!(
            st.remote_control(&run, Stop, None),
            Err(flow_errors::NOT_RUNNING)
        );
        assert_eq!(
            st.remote_control(&run, Rerun, Some("zz")),
            Err(flow_errors::NODE_NOT_FOUND)
        );
        assert_eq!(st.run_record(&run).map(|r| r.id), Some(run.clone()));
        assert!(st.run_record("other").is_none());

        st.cfg.as_mut().expect("cfg").skip_permissions = true;
        assert_eq!(
            st.remote_control(&run, Rerun, Some("a")),
            Err(flow_errors::SKIPS_PERMISSIONS)
        );
        st.cfg.as_mut().expect("cfg").skip_permissions = false;
        assert_eq!(st.remote_control(&run, Rerun, Some("a")), Ok(()));
        assert_eq!(st.phase, Phase::Running);
        assert_eq!(st.remote_control(&run, Stop, None), Ok(()));
        assert_eq!(st.phase, Phase::Stopped);
        assert_eq!(st.task_input, "draft");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stop_kills_running_and_skips_pending() {
        let plan = write_plan(
            "stop",
            r#"{"subtasks":[
                {"id":"a","prompt":"p","tier":"light"},
                {"id":"b","prompt":"p","tier":"light","depends_on":["a"]}
            ]}"#,
        );
        let mut st = OrchestratorState::default();
        st.start(fake_cfg("sleep 30", &plan), "t".into(), Vec::new());
        wait_until(&mut st, |s| {
            s.runs
                .first()
                .is_some_and(|r| r.state == SubtaskState::Running)
        });
        st.stop();
        assert_eq!(st.phase, Phase::Stopped);
        assert_eq!(st.runs[0].state, SubtaskState::Failed);
        assert_eq!(st.runs[1].state, SubtaskState::Skipped);
        // Late events from the killed process must not resurrect anything.
        std::thread::sleep(Duration::from_millis(300));
        st.poll(Instant::now());
        assert_eq!(st.runs[0].state, SubtaskState::Failed);
        let _ = std::fs::remove_file(plan);
    }

    #[test]
    fn invalid_plan_reports_error() {
        let plan = write_plan("bad", "not json");
        let mut st = OrchestratorState::default();
        st.start(fake_cfg("true", &plan), "t".into(), Vec::new());
        wait_until(&mut st, |s| !s.is_active());
        assert!(matches!(st.phase, Phase::Error(_)));
        let _ = std::fs::remove_file(plan);
    }

    #[test]
    fn never_more_than_three_in_parallel() {
        let plan = write_plan(
            "par",
            r#"{"subtasks":[
                {"id":"1","prompt":"p","tier":"light"},{"id":"2","prompt":"p","tier":"light"},
                {"id":"3","prompt":"p","tier":"light"},{"id":"4","prompt":"p","tier":"light"},
                {"id":"5","prompt":"p","tier":"light"}
            ]}"#,
        );
        let mut st = OrchestratorState::default();
        st.start(fake_cfg("sleep 0.3", &plan), "t".into(), Vec::new());
        let t0 = Instant::now();
        while st.is_active() {
            assert!(t0.elapsed() < Duration::from_secs(20));
            let running = st
                .runs
                .iter()
                .filter(|r| r.state == SubtaskState::Running)
                .count();
            assert!(running <= MAX_PARALLEL_SUBTASKS);
            std::thread::sleep(Duration::from_millis(20));
            st.poll(Instant::now());
        }
        assert!(st.runs.iter().all(|r| r.state == SubtaskState::Done));
        let _ = std::fs::remove_file(plan);
    }

    #[test]
    fn zoom_keeps_point_under_cursor_fixed() {
        let v = GraphView {
            scale: 1.0,
            offset: Vector::new(30.0, -12.0),
        };
        let cursor = Point::new(400.0, 250.0);
        let world = v.to_world(cursor);
        for f in [1.12, 0.8, 1.5] {
            let z = v.zoom_at(cursor, f);
            let back = z.to_screen(world);
            assert!((back.x - cursor.x).abs() < 1e-3 && (back.y - cursor.y).abs() < 1e-3);
        }
        // Clamped at both ends.
        assert_eq!(v.zoom_at(cursor, 100.0).scale, ZOOM_MAX);
        assert_eq!(v.zoom_at(cursor, 0.001).scale, ZOOM_MIN);
    }

    #[test]
    fn fit_restores_scale_one_and_zero_offset() {
        let v = GraphView::FIT
            .zoom_at(Point::new(100.0, 80.0), 1.7)
            .panned(Vector::new(40.0, 9.0));
        assert!(!v.is_fit());
        assert_eq!(GraphView::default(), GraphView::FIT);
        assert_eq!(GraphView::FIT.scale, 1.0);
        assert_eq!(GraphView::FIT.offset, Vector::new(0.0, 0.0));
    }

    #[test]
    fn waterfall_maps_span_to_total_interval() {
        let ms = Duration::from_millis;
        let (x, w) = waterfall_span(ms(0), ms(1000), ms(1000), 100.0, 400.0);
        assert_eq!((x, w), (100.0, 400.0));
        let (x, w) = waterfall_span(ms(250), ms(750), ms(1000), 100.0, 400.0);
        assert!((x - 200.0).abs() < 1e-3 && (w - 200.0).abs() < 1e-3);
        // Zero total: minimal bar at the origin.
        let (x, w) = waterfall_span(ms(0), ms(0), ms(0), 100.0, 400.0);
        assert_eq!((x, w), (100.0, 2.0));
        // Instant subtask still gets a visible bar.
        let (_, w) = waterfall_span(ms(500), ms(500), ms(1000), 0.0, 400.0);
        assert_eq!(w, 2.0);
    }

    #[test]
    fn waterfall_fixed_pitch_and_scrolled_hit_test() {
        for n in [1usize, 4, 6, 12, 40] {
            assert_eq!(waterfall_content_height(n), n as f32 * 16.0 + WF_TOP);
        }
        assert_eq!(waterfall_row_at(WF_TOP + 1.0, 12), Some(0));
        assert_eq!(waterfall_row_at(WF_TOP + 16.0 + 1.0, 12), Some(1));
        // y is content-relative: a 100 px scroll lands on later rows.
        assert_eq!(waterfall_row_at(100.0 + WF_TOP + 1.0, 12), Some(6));
        assert_eq!(waterfall_row_at(WF_TOP + 11.0 * 16.0 + 15.0, 12), Some(11));
        assert_eq!(waterfall_row_at(WF_TOP + 12.0 * 16.0, 12), None);
        assert_eq!(waterfall_row_at(2.0, 3), None);
    }

    #[test]
    fn waterfall_visible_height_scrolls_after_six_rows() {
        for n in 1..=6 {
            assert_eq!(waterfall_visible_height(n), waterfall_content_height(n));
        }
        assert_eq!(waterfall_visible_height(7), WF_VISIBLE_H);
        assert!(waterfall_content_height(12) > waterfall_visible_height(12));
    }

    #[test]
    fn short_model_drops_effort_and_date() {
        assert_eq!(
            short_model("gemini-omni-1.2-flash (medium)"),
            "gemini-omni-1.2-flash"
        );
        assert_eq!(
            short_model("claude-sonnet-4-5-20250929"),
            "claude-sonnet-4-5"
        );
        assert!(!short_model("model-with-an-extremely-long-name (high)").contains('('));
    }
    #[test]
    fn rerun_node_retries_failure_and_resumes_skipped_dependents() {
        let plan = write_plan(
            "rerun-node",
            r#"{"subtasks":[
                {"id":"1","title":"One","prompt":"p1","tier":"light"},
                {"id":"2","title":"Two","prompt":"p2","tier":"light","depends_on":["1"]}
            ]}"#,
        );
        let marker = std::env::temp_dir().join(format!("orbit-orch-marker-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let script = format!(
            r#"if [ "$ORBIT_SUBTASK_ID" = 1 ] && [ ! -f '{}' ]; then echo failed; exit 1; fi; echo ok"#,
            marker.display()
        );
        let dir = std::env::temp_dir().join(format!("orbit-orch-rerun-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut st = state_in(dir);
        st.start(fake_cfg(&script, &plan), "task".into(), Vec::new());
        wait_until(&mut st, |s| s.phase == Phase::Finished);
        assert_eq!(st.runs[0].state, SubtaskState::Failed);
        assert_eq!(st.runs[1].state, SubtaskState::Skipped);
        assert!(st.can_rerun_node("1"));
        assert!(!st.can_rerun_node("2"));
        assert!(st.skipped_hint("2").unwrap().contains("One"));
        let run_id = st.run_id().to_string();

        std::fs::write(&marker, "").unwrap();
        st.rerun_node("1");
        assert_eq!(st.phase, Phase::Running);
        assert!(st.is_live_record(&run_id));
        assert!(st.summary.is_none());
        wait_until(&mut st, |s| s.phase == Phase::Finished);
        assert!(st.runs.iter().all(|r| r.state == SubtaskState::Done));
        assert_eq!(st.attempt_count("1"), 2);
        assert_eq!(st.attempt_count("2"), 1);
        // The same history entry is updated, not a new one.
        assert!(!st.is_live_record(&run_id));
        assert_eq!(st.history.iter().filter(|r| r.id == run_id).count(), 1);
        assert_eq!(st.history[0].id, run_id);
        assert_eq!(st.progress(), (2, 2));
        let _ = std::fs::remove_file(&marker);
    }

    #[test]
    fn advisor_mode_reviews_plan_advises_repeated_failure_and_consolidates() {
        let plan = write_plan(
            "advisor",
            r#"{"subtasks":[
                {"id":"1","title":"One","prompt":"p1","tier":"light"},
                {"id":"2","title":"Two","prompt":"p2","tier":"light","depends_on":["1"]}
            ]}"#,
        );
        // Subtask 1 only succeeds once the advisor's guidance is in its prompt.
        let script = r#"case "$ORBIT_SUBTASK_PROMPT" in *"Advisor guidance"*) echo ok;; *) if [ "$ORBIT_SUBTASK_ID" = 1 ]; then echo error; exit 1; fi; echo '{"type":"result","usage":{"input_tokens":100,"output_tokens":20},"total_cost_usd":0.01}';; esac"#;
        let dir = std::env::temp_dir().join(format!("orbit-orch-adv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut st = state_in(dir);
        st.start(advisor_cfg(script, &plan, 4), "task".into(), Vec::new());
        assert!(st.is_advisor());
        wait_until(&mut st, |s| s.phase == Phase::Finished);
        assert!(st.runs.iter().all(|r| r.state == SubtaskState::Done));
        assert_eq!(st.attempt_count("1"), 3);
        assert_eq!(st.attempt_count("2"), 1);
        let points: Vec<_> = st.advisor_calls.iter().map(|c| c.point).collect();
        assert_eq!(
            points,
            [
                AdvisorPoint::Plan,
                AdvisorPoint::Failure,
                AdvisorPoint::Consolidate
            ]
        );
        assert!(st
            .advisor_calls
            .iter()
            .all(|c| c.state == SubtaskState::Done));
        assert_eq!(st.advisor_calls[1].subtask.as_deref(), Some("1"));
        assert_eq!(st.advisor_budget(), (3, 4));
        let summary = st.summary.clone().unwrap_or_default();
        assert!(summary.starts_with("advice: consolidate"), "{summary}");
        assert!(summary.contains("Usage by role"));
        assert!(summary.contains("3 of 4"));
        assert!(st.runs[0].output_tail.contains(crate::i18n::from_english(
            "retrying with the advisor guidance"
        )));
        assert_eq!(st.usage_of("2").output_tokens, 20);
        assert_eq!(st.usage_for(Role::Executor).input_tokens, 100);

        // Graph: plan review and the failure node before the subtasks,
        // consolidation after them.
        let graph = GraphCanvas::<()>::from_state(
            &st,
            crate::theme::tokens_from_theme(&Theme::Dark),
            Font::DEFAULT,
            Font::DEFAULT,
            Instant::now(),
            |_| (),
            |_| (),
        )
        .unwrap();
        assert_eq!(graph.nodes.len(), 5);
        assert_eq!(graph.levels, [1, 2, 0, 0, 3]);
        assert!(graph.nodes[2..].iter().all(|n| n.advisor));
        assert_eq!(
            graph.nodes[3].subtitle,
            format!("{} · opus", tr(AdvisorPoint::Failure.short_name()))
        );
        assert!(graph.edges.contains(&(1, 4)) && graph.edges.contains(&(3, 0)));
        let wf = graph.waterfall().unwrap();
        assert_eq!(wf.rows[0].id, advisor_node_id(0));

        // History keeps the advisor nodes and the consumption.
        let rec = st.to_record().unwrap();
        let mut fresh = state_in(std::env::temp_dir().join("orbit-orch-adv-view"));
        fresh.open_record(&rec, Instant::now());
        assert!(fresh.is_advisor());
        assert_eq!(fresh.advisor_calls.len(), 3);
        assert_eq!(fresh.advisor_budget(), (3, 4));
        assert_eq!(fresh.usage_of("2").output_tokens, 20);
        assert_eq!(
            fresh
                .advisor_call(&advisor_node_id(1))
                .unwrap()
                .subtask
                .as_deref(),
            Some("1")
        );
        fresh.reset();
        assert!(!fresh.is_advisor());
    }

    #[test]
    fn advisor_mode_without_calls_left_gives_up_after_two_failures() {
        let plan = write_plan(
            "advisor-budget",
            r#"{"subtasks":[{"id":"1","title":"One","prompt":"p1","tier":"light"}]}"#,
        );
        let dir = std::env::temp_dir().join(format!("orbit-orch-advb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut st = state_in(dir);
        // One call: it goes to the plan review, none is left for the failure
        // or the consolidation.
        st.start(
            advisor_cfg("echo error; exit 1", &plan, 1),
            "task".into(),
            Vec::new(),
        );
        wait_until(&mut st, |s| s.phase == Phase::Finished);
        assert_eq!(st.runs[0].state, SubtaskState::Failed);
        assert_eq!(st.attempt_count("1"), 2);
        assert_eq!(st.advisor_calls.len(), 1);
        assert_eq!(st.advisor_budget(), (1, 1));
        let summary = st.summary.clone().unwrap_or_default();
        assert!(!summary.starts_with("advice"));
        assert!(summary.contains("1 of 1"));
    }

    #[test]
    fn stop_node_fails_only_that_branch_and_ignores_its_late_exit() {
        let plan = write_plan(
            "stop-node",
            r#"{"subtasks":[
                {"id":"1","title":"Slow","prompt":"p1","tier":"light"},
                {"id":"2","title":"Fast","prompt":"p2","tier":"light"},
                {"id":"3","title":"After","prompt":"p3","tier":"light","depends_on":["1"]}
            ]}"#,
        );
        let script = r#"if [ "$ORBIT_SUBTASK_ID" = 1 ]; then sleep 30; fi; echo ok"#;
        let dir = std::env::temp_dir().join(format!("orbit-orch-stopn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut st = state_in(dir);
        st.start(fake_cfg(script, &plan), "task".into(), Vec::new());
        wait_until(&mut st, |s| {
            s.runs.len() == 3
                && s.runs[0].state == SubtaskState::Running
                && s.runs[1].state == SubtaskState::Done
        });
        assert!(st.can_stop_node("1"));
        assert!(!st.can_stop_node("2"));
        let t0 = Instant::now();
        st.stop_node("1");
        assert_eq!(st.runs[0].state, SubtaskState::Failed);
        assert_eq!(st.runs[2].state, SubtaskState::Skipped);
        assert_eq!(st.phase, Phase::Finished);
        assert!(st.runs[0]
            .output_tail
            .contains(crate::i18n::from_english("step interrupted by the user")));
        // The killed process reports back; that old attempt must not change anything.
        std::thread::sleep(Duration::from_millis(400));
        st.poll(Instant::now());
        assert_eq!(st.runs[0].state, SubtaskState::Failed);
        assert!(!st.runs[0]
            .output_tail
            .ends_with(crate::i18n::from_english("interrupted")));
        assert!(t0.elapsed() < Duration::from_secs(10));
        // A stopped node can be run again; stopping is not an extra attempt.
        assert!(st.can_rerun_node("1"));
        assert_eq!(st.attempt_count("1"), 1);
    }

    #[test]
    fn orchestrator_labels_have_english() {
        use orbit_core::orchestrator_advisor::{AdvisorPoint, Role};
        use orbit_core::{SubtaskState, TaskTier as Tier};
        let mut labels = Vec::new();
        for s in SubtaskState::ALL {
            labels.push(s.display_name());
        }
        for t in [Tier::Light, Tier::Standard, Tier::Heavy] {
            labels.push(t.display_name());
        }
        for p in [
            AdvisorPoint::Plan,
            AdvisorPoint::Failure,
            AdvisorPoint::Consolidate,
        ] {
            labels.push(p.display_name());
            labels.push(p.short_name());
        }
        for r in [Role::Executor, Role::Advisor] {
            labels.push(r.display_name());
        }
        for e in orbit_core::agent_options::EFFORT_LEVELS {
            labels.push(orbit_core::agent_options::effort_label(e));
        }
        for label in labels {
            // These are already in English.
            if !["Executor", "Needs attention"].contains(&label) {
                assert!(crate::i18n::has_english(label), "{label:?}");
            }
        }
    }

    fn target(cwd: &str) -> RunTarget {
        RunTarget {
            cwd: PathBuf::from(cwd),
            workspace_name: "project".into(),
            vaults: Default::default(),
            session_env: Vec::new(),
        }
    }

    #[test]
    fn a_queued_message_runs_in_the_project_it_was_sent_from() {
        let mut st = state_in(std::env::temp_dir());
        st.task = "first request".into();
        st.phase = Phase::Finished;
        st.cfg = Some(RunnerConfig {
            cwd: PathBuf::from("/api"),
            ..fake_cfg("true", Path::new("plan.json"))
        });
        st.enqueue("in the same project", target("/api"));
        st.enqueue("in another project", target("/site"));
        let same = st.take_next_followup().expect("follow-up");
        assert_eq!(same.target.cwd, PathBuf::from("/api"));
        assert!(same.planner_task.contains("first request"));
        // The context of the previous project does not come along.
        let other = st.take_next_followup().expect("follow-up");
        assert_eq!(other.target.cwd, PathBuf::from("/site"));
        assert_eq!(other.planner_task, "in another project");
    }

    #[test]
    fn queued_messages_wait_for_a_finished_run_and_carry_its_context() {
        let mut st = state_in(std::env::temp_dir());
        st.task = "first request".into();
        st.enqueue("  second  ", target("/project"));
        st.enqueue("   ", target("/project"));
        assert_eq!(st.queued.len(), 1);
        assert_eq!(st.queued[0].text, "second");

        st.phase = Phase::Running;
        assert!(st.take_next_followup().is_none());

        st.phase = Phase::Finished;
        st.summary = Some("first summary".into());
        let next = st.take_next_followup().expect("follow-up");
        let planner = next.planner_task;
        assert_eq!(next.task, "second");
        assert_eq!(next.target, target("/project"));
        assert!(planner.contains("first request") && planner.contains("first summary"));
        assert!(planner.ends_with("second"));
        assert!(st.queued.is_empty());
        assert!(st.take_next_followup().is_none());
    }

    #[test]
    fn stopping_or_resetting_drops_the_queue() {
        let mut st = state_in(std::env::temp_dir());
        st.phase = Phase::Running;
        st.enqueue("another", target("/project"));
        st.stop();
        assert!(st.queued.is_empty());
        st.enqueue("one more", target("/project"));
        st.reset();
        assert!(st.queued.is_empty());
    }
}
