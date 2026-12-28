//! Pure core of the orchestrator's AUTO execution engine.
//!
//! Nothing here spawns processes: it tracks per-subtask state, decides which
//! subtasks are ready to run (respecting dependencies and the parallelism
//! cap), propagates skips from failed dependencies, plans git worktrees and
//! consolidates the final Markdown summary. The app owns the processes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::orchestrator_outcome::NodeOutcome;
use crate::orchestrator_plan::{Plan, PlanSubtask, TaskTier};

/// Hard cap on concurrently running subtasks.
pub const MAX_PARALLEL_SUBTASKS: usize = 3;

/// Lines kept in [`SubtaskRun::output_tail`].
pub const OUTPUT_TAIL_LINES: usize = 200;

/// Execution state of one subtask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SubtaskState {
    Pending,
    Running,
    Done,
    Failed,
    Skipped,
    /// Cannot go on without a person, e.g. a merge conflict between dependencies.
    Attention,
}

impl SubtaskState {
    pub const ALL: &'static [SubtaskState] = &[
        SubtaskState::Pending,
        SubtaskState::Running,
        SubtaskState::Done,
        SubtaskState::Failed,
        SubtaskState::Skipped,
        SubtaskState::Attention,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
            Self::Attention => "attention",
        }
    }

    pub fn to_id(self) -> String {
        self.id().to_string()
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|s| s.id() == id.trim().to_ascii_lowercase())
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Pending => "Pendente",
            Self::Running => "Em execucao",
            Self::Done => "Concluida",
            Self::Failed => "Falhou",
            Self::Skipped => "Ignorada",
            Self::Attention => "Needs attention",
        }
    }

    /// Done, Failed, Skipped and Attention never change by themselves within a run.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Done | Self::Failed | Self::Skipped | Self::Attention
        )
    }
}

/// Live record of one subtask's execution.
#[derive(Debug, Clone, PartialEq)]
pub struct SubtaskRun {
    pub id: String,
    pub title: String,
    pub tier: TaskTier,
    pub state: SubtaskState,
    pub exit_code: Option<i32>,
    pub output_tail: String,
    pub started_at: Option<Instant>,
    pub duration: Option<Duration>,
    /// What the node hands over to its dependents, once it finished.
    pub outcome: Option<NodeOutcome>,
}

impl SubtaskRun {
    pub fn from_subtask(t: &PlanSubtask) -> Self {
        Self {
            id: t.id.clone(),
            title: if t.title.trim().is_empty() {
                t.id.clone()
            } else {
                t.title.clone()
            },
            tier: t.tier,
            state: SubtaskState::Pending,
            exit_code: None,
            output_tail: String::new(),
            started_at: None,
            duration: None,
            outcome: None,
        }
    }

    pub fn start(&mut self, now: Instant) {
        self.state = SubtaskState::Running;
        self.started_at = Some(now);
        self.duration = None;
        self.exit_code = None;
        self.outcome = None;
    }

    /// Record the process exit: code 0 means Done, anything else Failed.
    pub fn finish(&mut self, exit_code: Option<i32>, now: Instant) {
        self.exit_code = exit_code;
        self.state = if exit_code == Some(0) {
            SubtaskState::Done
        } else {
            SubtaskState::Failed
        };
        self.duration = self.started_at.map(|s| now.saturating_duration_since(s));
    }

    /// Stop at a point only a person can solve.
    pub fn needs_attention(&mut self, now: Instant) {
        self.finish(None, now);
        self.state = SubtaskState::Attention;
    }

    /// Elapsed time: final duration, or live time while running.
    pub fn elapsed(&self, now: Instant) -> Option<Duration> {
        self.duration.or_else(|| {
            (self.state == SubtaskState::Running)
                .then_some(self.started_at)
                .flatten()
                .map(|s| now.saturating_duration_since(s))
        })
    }

    /// Append one output line, keeping only the last `max_lines` lines.
    pub fn push_output(&mut self, line: &str, max_lines: usize) {
        if !self.output_tail.is_empty() {
            self.output_tail.push('\n');
        }
        self.output_tail
            .push_str(line.trim_end_matches(['\r', '\n']));
        let count = self.output_tail.lines().count();
        if count > max_lines {
            let skip = count - max_lines;
            self.output_tail = self
                .output_tail
                .lines()
                .skip(skip)
                .collect::<Vec<_>>()
                .join("\n");
        }
    }
}

/// Fresh runs (all Pending) for every subtask of the plan, in plan order.
pub fn initial_runs(plan: &Plan) -> Vec<SubtaskRun> {
    plan.subtasks.iter().map(SubtaskRun::from_subtask).collect()
}

fn state_map(runs: &[SubtaskRun]) -> HashMap<&str, SubtaskState> {
    runs.iter().map(|r| (r.id.as_str(), r.state)).collect()
}

/// Pending subtasks whose dependencies are all Done, in plan order.
///
/// The batch is capped so that, together with subtasks already Running, no
/// more than `max_parallel` (and never more than [`MAX_PARALLEL_SUBTASKS`])
/// run at once.
pub fn ready_batch(plan: &Plan, runs: &[SubtaskRun], max_parallel: usize) -> Vec<String> {
    ready_batch_where(plan, runs, max_parallel, |_| true)
}

/// [`ready_batch`] restricted to the subtasks `allowed` accepts.
pub(crate) fn ready_batch_where(
    plan: &Plan,
    runs: &[SubtaskRun],
    max_parallel: usize,
    allowed: impl Fn(&PlanSubtask) -> bool,
) -> Vec<String> {
    let states = state_map(runs);
    let running = runs
        .iter()
        .filter(|r| r.state == SubtaskState::Running)
        .count();
    let cap = max_parallel
        .min(MAX_PARALLEL_SUBTASKS)
        .saturating_sub(running);
    plan.subtasks
        .iter()
        .filter(|t| states.get(t.id.as_str()) == Some(&SubtaskState::Pending))
        .filter(|t| {
            t.depends_on
                .iter()
                .all(|d| states.get(d.as_str()) == Some(&SubtaskState::Done))
        })
        .filter(|t| allowed(t))
        .take(cap)
        .map(|t| t.id.clone())
        .collect()
}

/// Mark as Skipped every Pending subtask with a Failed/Skipped/Attention dependency,
/// transitively. Returns the ids that changed, in the order they were marked.
pub fn mark_skips(plan: &Plan, runs: &mut [SubtaskRun]) -> Vec<String> {
    let mut changed = Vec::new();
    loop {
        let states: HashMap<String, SubtaskState> =
            runs.iter().map(|r| (r.id.clone(), r.state)).collect();
        let doomed: Vec<String> = plan
            .subtasks
            .iter()
            .filter(|t| states.get(&t.id) == Some(&SubtaskState::Pending))
            .filter(|t| {
                t.depends_on.iter().any(|d| {
                    matches!(
                        states.get(d),
                        Some(
                            SubtaskState::Failed | SubtaskState::Skipped | SubtaskState::Attention
                        )
                    )
                })
            })
            .map(|t| t.id.clone())
            .collect();
        if doomed.is_empty() {
            return changed;
        }
        for r in runs.iter_mut().filter(|r| doomed.contains(&r.id)) {
            r.state = SubtaskState::Skipped;
        }
        changed.extend(doomed);
    }
}

/// Whether `id` can run again on its own: it must be in a terminal state and
/// every dependency must be Done. That covers a subtask that finished and one
/// left Skipped when the run was stopped; one Skipped because a dependency
/// failed waits for that dependency to be rerun.
pub fn can_rerun(plan: &Plan, runs: &[SubtaskRun], id: &str) -> bool {
    let states = state_map(runs);
    let Some(t) = plan.subtasks.iter().find(|t| t.id == id) else {
        return false;
    };
    states.get(id).is_some_and(|s| s.is_terminal())
        && t.depends_on
            .iter()
            .all(|d| states.get(d.as_str()) == Some(&SubtaskState::Done))
}

/// Put `id` back to Pending for a new attempt, together with every subtask
/// that was Skipped only because of it (transitively), so the run continues
/// from there. Dependents that already finished keep their result. Returns
/// the ids reset, `id` first; empty when [`can_rerun`] is false.
pub fn reset_for_rerun(plan: &Plan, runs: &mut [SubtaskRun], id: &str) -> Vec<String> {
    if !can_rerun(plan, runs, id) {
        return Vec::new();
    }
    let mut reset = vec![id.to_string()];
    loop {
        let more: Vec<String> = plan
            .subtasks
            .iter()
            .filter(|t| !reset.contains(&t.id))
            .filter(|t| {
                runs.iter()
                    .any(|r| r.id == t.id && r.state == SubtaskState::Skipped)
            })
            .filter(|t| t.depends_on.iter().any(|d| reset.contains(d)))
            .map(|t| t.id.clone())
            .collect();
        if more.is_empty() {
            break;
        }
        reset.extend(more);
    }
    for t in plan.subtasks.iter().filter(|t| reset.contains(&t.id)) {
        if let Some(r) = runs.iter_mut().find(|r| r.id == t.id) {
            *r = SubtaskRun::from_subtask(t);
        }
    }
    reset
}

/// True when every subtask is in a terminal state.
pub fn is_finished(runs: &[SubtaskRun]) -> bool {
    runs.iter().all(|r| r.state.is_terminal())
}

/// Overall result of a plan run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanStatus {
    Running,
    Done,
    DoneWithFailures,
    Failed,
}

impl PlanStatus {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Running => "In progress",
            Self::Done => "Done",
            Self::DoneWithFailures => "Done with failures",
            Self::Failed => "Failed",
        }
    }
}

/// Running until finished; then Done (all Done), Failed (none Done) or
/// DoneWithFailures (mixed).
pub fn overall_status(runs: &[SubtaskRun]) -> PlanStatus {
    if !is_finished(runs) {
        return PlanStatus::Running;
    }
    let done = runs
        .iter()
        .filter(|r| r.state == SubtaskState::Done)
        .count();
    if done == runs.len() {
        PlanStatus::Done
    } else if done == 0 {
        PlanStatus::Failed
    } else {
        PlanStatus::DoneWithFailures
    }
}

/// Where (and whether) to isolate a subtask in a git worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreePlan {
    pub use_worktree: bool,
    pub branch: String,
    pub path: PathBuf,
}

fn sanitize_ref_part(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "x".to_string()
    } else {
        out
    }
}

/// Worktree only when the subtask changes code and we are in a git repo.
/// Branch `orbit/<run_id>/<subtask_id>`, path
/// `<parent-of-repo>/.orbit-worktrees/<run_id>/<subtask_id>`.
pub fn worktree_plan(
    run_id: &str,
    subtask_id: &str,
    changes_code: bool,
    repo_root: &Path,
    in_git_repo: bool,
) -> WorktreePlan {
    let run = sanitize_ref_part(run_id);
    let sub = sanitize_ref_part(subtask_id);
    let parent = repo_root.parent().unwrap_or(repo_root);
    WorktreePlan {
        use_worktree: changes_code && in_git_repo,
        branch: format!("orbit/{run}/{sub}"),
        path: parent.join(".orbit-worktrees").join(&run).join(&sub),
    }
}

/// Compact duration: `18 s`, `1:52`, `1:02:03`.
pub fn format_duration(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{}:{:02}", s / 60, s % 60)
    } else {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    }
}

/// Last `max_lines` non-empty lines of `text`, with a marker when truncated.
pub fn tail_lines(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.len() <= max_lines {
        return lines.join("\n");
    }
    let hidden = lines.len() - max_lines;
    format!(
        "... ({hidden} lines omitted)\n{}",
        lines[lines.len() - max_lines..].join("\n")
    )
}

/// State name for the summary. [`SubtaskState::display_name`] returns the Portuguese
/// keys that the desktop translates, so it cannot be written out as is.
fn english_state_name(state: SubtaskState) -> &'static str {
    match state {
        SubtaskState::Pending => "Pending",
        SubtaskState::Running => "Running",
        SubtaskState::Done => "Done",
        SubtaskState::Failed => "Failed",
        SubtaskState::Skipped => "Skipped",
        SubtaskState::Attention => "Needs attention",
    }
}

/// Markdown (English) summary of a finished (or stopped) run.
pub fn consolidate_results(task: &str, runs: &[SubtaskRun], max_tail_lines: usize) -> String {
    let status = overall_status(runs);
    let done = runs
        .iter()
        .filter(|r| r.state == SubtaskState::Done)
        .count();
    let mut md = format!(
        "# {}\n\n**Status:** {} ({} of {} subtasks done)\n\n",
        task.trim(),
        status.display_name(),
        done,
        runs.len()
    );
    md.push_str("| Subtask | State | Exit | Duration |\n|---|---|---|---|\n");
    for r in runs {
        let exit = r.exit_code.map_or("-".to_string(), |c| c.to_string());
        let dur = r.duration.map_or("-".to_string(), format_duration);
        md.push_str(&format!(
            "| {} | {} | {} | {} |\n",
            r.title.replace('|', "/"),
            english_state_name(r.state),
            exit,
            dur
        ));
    }
    for r in runs {
        let tail = tail_lines(&r.output_tail, max_tail_lines);
        if tail.is_empty() {
            continue;
        }
        let label = if matches!(r.state, SubtaskState::Failed | SubtaskState::Attention) {
            "last lines"
        } else {
            "output"
        };
        md.push_str(&format!(
            "\n## {} ({})\n\n```\n{}\n```\n",
            r.title, label, tail
        ));
    }
    md
}

/// Human-readable text of one headless output line.
///
/// Claude's `stream-json` lines are reduced to their text (assistant text,
/// final result, tool names); bookkeeping events are dropped (`None`). Any
/// non-JSON line is returned as is.
pub fn display_output_line(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !trimmed.starts_with('{') {
        return Some(line.trim_end().to_string());
    }
    let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        return Some(line.trim_end().to_string());
    };
    match v.get("type").and_then(|t| t.as_str()) {
        Some("assistant") => {
            let parts: Vec<String> = v
                .pointer("/message/content")
                .and_then(|c| c.as_array())
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|it| match it.get("type").and_then(|t| t.as_str()) {
                            Some("text") => it
                                .get("text")
                                .and_then(|t| t.as_str())
                                .map(|t| t.trim().to_string()),
                            Some("tool_use") => it
                                .get("name")
                                .and_then(|n| n.as_str())
                                .map(|n| format!("> tool: {n}")),
                            _ => None,
                        })
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            (!parts.is_empty()).then(|| parts.join("\n"))
        }
        Some("result") => v
            .get("result")
            .and_then(|r| r.as_str())
            .map(|r| r.trim().to_string())
            .filter(|r| !r.is_empty()),
        Some(_) => None,
        None => Some(line.trim_end().to_string()),
    }
}

/// Final answer text of a headless run: the `result` field of a Claude
/// `stream-json` result event when present, otherwise the raw output.
pub fn headless_result_text(raw: &str) -> String {
    structured_result_text(raw).unwrap_or_else(|| raw.to_string())
}

/// The `result` field of a Claude `stream-json` result event, when there is one.
pub fn structured_result_text(raw: &str) -> Option<String> {
    for line in raw.lines().rev() {
        let t = line.trim();
        if !t.starts_with('{') {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(t) {
            if v.get("type").and_then(|x| x.as_str()) == Some("result") {
                if let Some(r) = v.get("result").and_then(|r| r.as_str()) {
                    return Some(r.to_string());
                }
            }
        }
    }
    None
}

/// Commits a node must start from: the commit of each dependency, in plan order. A dependency
/// without one (a review, or a node that changed nothing) stands for what it was based on, so
/// "code -> review -> fix" gives the fix the reviewed code. No duplicates.
pub fn dependency_commits(plan: &Plan, runs: &[SubtaskRun], id: &str) -> Vec<String> {
    fn collect<'a>(
        plan: &'a Plan,
        runs: &[SubtaskRun],
        id: &str,
        seen: &mut Vec<&'a str>,
        out: &mut Vec<String>,
    ) {
        let Some(t) = plan.subtasks.iter().find(|t| t.id == id) else {
            return;
        };
        for dep in &t.depends_on {
            if seen.contains(&dep.as_str()) {
                continue;
            }
            seen.push(dep);
            let commit = runs
                .iter()
                .find(|r| &r.id == dep)
                .and_then(|r| r.outcome.as_ref()?.commit.clone());
            match commit {
                Some(c) if out.contains(&c) => {}
                Some(c) => out.push(c),
                None => collect(plan, runs, dep, seen, out),
            }
        }
    }
    let mut out = Vec::new();
    collect(plan, runs, id, &mut Vec::new(), &mut out);
    out
}

/// Outcomes of the direct dependencies of `id`, in plan order.
pub fn dependency_outcomes(
    plan: &Plan,
    runs: &[SubtaskRun],
    id: &str,
) -> Vec<(String, NodeOutcome)> {
    let Some(t) = plan.subtasks.iter().find(|t| t.id == id) else {
        return Vec::new();
    };
    t.depends_on
        .iter()
        .filter_map(|dep| {
            let run = runs.iter().find(|r| &r.id == dep)?;
            Some((dep.clone(), run.outcome.clone()?))
        })
        .collect()
}

/// Dependency depth of each subtask (0 = no deps), in plan order; used to
/// lay the graph out in columns. Assumes a validated (acyclic) plan.
pub fn dependency_levels(plan: &Plan) -> Vec<usize> {
    let index: HashMap<&str, usize> = plan
        .subtasks
        .iter()
        .enumerate()
        .map(|(i, t)| (t.id.as_str(), i))
        .collect();
    let mut levels: Vec<Option<usize>> = vec![None; plan.subtasks.len()];
    fn level(
        i: usize,
        plan: &Plan,
        index: &HashMap<&str, usize>,
        levels: &mut Vec<Option<usize>>,
        depth: usize,
    ) -> usize {
        if let Some(l) = levels[i] {
            return l;
        }
        // Guard against malformed input: never recurse deeper than the plan.
        if depth > plan.subtasks.len() {
            return 0;
        }
        let l = plan.subtasks[i]
            .depends_on
            .iter()
            .filter_map(|d| index.get(d.as_str()).copied())
            .map(|j| level(j, plan, index, levels, depth + 1) + 1)
            .max()
            .unwrap_or(0);
        levels[i] = Some(l);
        l
    }
    (0..plan.subtasks.len())
        .map(|i| level(i, plan, &index, &mut levels, 0))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestrator_plan::parse_plan;

    fn plan(items: &[(&str, &[&str])]) -> Plan {
        let subs: Vec<String> = items
            .iter()
            .map(|(id, deps)| {
                let deps: Vec<String> = deps.iter().map(|d| format!("\"{d}\"")).collect();
                format!(
                    r#"{{"id":"{id}","title":"T{id}","prompt":"p","tier":"light","depends_on":[{}]}}"#,
                    deps.join(",")
                )
            })
            .collect();
        parse_plan(&format!(r#"{{"subtasks":[{}]}}"#, subs.join(","))).unwrap()
    }

    fn set(runs: &mut [SubtaskRun], id: &str, s: SubtaskState) {
        runs.iter_mut().find(|r| r.id == id).unwrap().state = s;
    }

    #[test]
    fn state_ids_names_and_terminal() {
        for &s in SubtaskState::ALL {
            assert_eq!(SubtaskState::from_id(&s.to_id()), Some(s));
        }
        assert_eq!(SubtaskState::from_id("bogus"), None);
        assert_eq!(SubtaskState::Running.display_name(), "Em execucao");
        assert_eq!(SubtaskState::Skipped.display_name(), "Ignorada");
        assert!(!SubtaskState::Pending.is_terminal());
        assert!(!SubtaskState::Running.is_terminal());
        assert!(SubtaskState::Done.is_terminal());
        assert!(SubtaskState::Failed.is_terminal());
        assert!(SubtaskState::Skipped.is_terminal());
    }

    #[test]
    fn run_from_subtask_and_finish() {
        let p = plan(&[("1", &[])]);
        let mut r = SubtaskRun::from_subtask(&p.subtasks[0]);
        assert_eq!(r.state, SubtaskState::Pending);
        assert_eq!(r.title, "T1");
        let t0 = Instant::now();
        r.start(t0);
        assert_eq!(r.state, SubtaskState::Running);
        r.finish(Some(0), t0 + Duration::from_secs(5));
        assert_eq!(r.state, SubtaskState::Done);
        assert_eq!(r.duration, Some(Duration::from_secs(5)));
        r.start(t0);
        r.finish(Some(2), t0);
        assert_eq!(r.state, SubtaskState::Failed);
        r.start(t0);
        r.finish(None, t0);
        assert_eq!(r.state, SubtaskState::Failed);
    }

    #[test]
    fn output_tail_keeps_last_lines() {
        let p = plan(&[("1", &[])]);
        let mut r = SubtaskRun::from_subtask(&p.subtasks[0]);
        for i in 0..10 {
            r.push_output(&format!("l{i}\n"), 3);
        }
        assert_eq!(r.output_tail, "l7\nl8\nl9");
    }

    #[test]
    fn ready_batch_order_and_parallel_limit() {
        let p = plan(&[
            ("a", &[]),
            ("b", &[]),
            ("c", &[]),
            ("d", &[]),
            ("e", &["a"]),
        ]);
        let mut runs = initial_runs(&p);
        assert_eq!(ready_batch(&p, &runs, 3), ["a", "b", "c"]);
        assert_eq!(ready_batch(&p, &runs, 10), ["a", "b", "c"], "hard cap 3");
        assert_eq!(ready_batch(&p, &runs, 1), ["a"]);
        set(&mut runs, "a", SubtaskState::Running);
        set(&mut runs, "b", SubtaskState::Running);
        assert_eq!(ready_batch(&p, &runs, 3), ["c"], "running counts");
        set(&mut runs, "a", SubtaskState::Done);
        assert_eq!(ready_batch(&p, &runs, 3), ["c", "d"]);
        set(&mut runs, "c", SubtaskState::Done);
        set(&mut runs, "d", SubtaskState::Done);
        assert_eq!(ready_batch(&p, &runs, 3), ["e"]);
    }

    #[test]
    fn attention_blocks_dependents_and_can_be_rerun() {
        let p = plan(&[("1", &[]), ("2", &["1"])]);
        let mut runs = initial_runs(&p);
        let t0 = Instant::now();
        runs[0].start(t0);
        runs[0].needs_attention(t0 + Duration::from_secs(2));
        assert!(runs[0].state.is_terminal());
        assert_eq!(runs[0].duration, Some(Duration::from_secs(2)));
        assert_eq!(mark_skips(&p, &mut runs), ["2"]);
        assert_eq!(overall_status(&runs), PlanStatus::Failed);
        assert_eq!(reset_for_rerun(&p, &mut runs, "1"), ["1", "2"]);
    }

    #[test]
    fn commits_come_from_the_nearest_code_dependency() {
        // code 1 -> review 2 -> fix 3; docs 4 depends on both 3 and 1.
        let p = plan(&[
            ("1", &[]),
            ("2", &["1"]),
            ("3", &["2"]),
            ("4", &["3", "1", "2"]),
        ]);
        let mut runs = initial_runs(&p);
        let outcome = |summary: &str, commit: Option<&str>| {
            Some(NodeOutcome {
                summary: summary.into(),
                commit: commit.map(str::to_string),
                ..NodeOutcome::default()
            })
        };
        runs[0].outcome = outcome("code", Some("c1"));
        runs[1].outcome = outcome("review", None);
        assert_eq!(dependency_commits(&p, &runs, "2"), ["c1"]);
        assert_eq!(dependency_commits(&p, &runs, "3"), ["c1"]);
        assert_eq!(dependency_outcomes(&p, &runs, "3")[0].1.summary, "review");
        runs[2].outcome = outcome("fix", Some("c3"));
        assert_eq!(dependency_commits(&p, &runs, "4"), ["c3", "c1"]);
        assert!(dependency_commits(&p, &runs, "1").is_empty());
        assert_eq!(dependency_outcomes(&p, &runs, "4").len(), 3);
    }

    #[test]
    fn deps_must_all_be_done() {
        let p = plan(&[("1", &[]), ("2", &[]), ("3", &["1", "2"])]);
        let mut runs = initial_runs(&p);
        set(&mut runs, "1", SubtaskState::Done);
        set(&mut runs, "2", SubtaskState::Running);
        assert!(ready_batch(&p, &runs, 3).is_empty());
        set(&mut runs, "2", SubtaskState::Done);
        assert_eq!(ready_batch(&p, &runs, 3), ["3"]);
    }

    #[test]
    fn skip_propagates_transitively() {
        let p = plan(&[("1", &[]), ("2", &["1"]), ("3", &["2"]), ("4", &[])]);
        let mut runs = initial_runs(&p);
        set(&mut runs, "1", SubtaskState::Failed);
        let changed = mark_skips(&p, &mut runs);
        assert_eq!(changed, ["2", "3"]);
        assert_eq!(runs[1].state, SubtaskState::Skipped);
        assert_eq!(runs[2].state, SubtaskState::Skipped);
        assert_eq!(runs[3].state, SubtaskState::Pending);
        assert!(mark_skips(&p, &mut runs).is_empty());
        assert_eq!(ready_batch(&p, &runs, 3), ["4"]);
    }

    /// Drive a plan to completion with a fake executor; must never stall.
    fn simulate(p: &Plan, fail: &[&str]) -> Vec<SubtaskRun> {
        let mut runs = initial_runs(p);
        let t0 = Instant::now();
        for _ in 0..(p.subtasks.len() * 4 + 4) {
            mark_skips(p, &mut runs);
            if is_finished(&runs) {
                return runs;
            }
            let batch = ready_batch(p, &runs, MAX_PARALLEL_SUBTASKS);
            let running = runs
                .iter()
                .filter(|r| r.state == SubtaskState::Running)
                .count();
            assert!(running + batch.len() <= MAX_PARALLEL_SUBTASKS);
            assert!(
                !batch.is_empty() || running > 0,
                "deadlock: nothing ready and nothing running"
            );
            for id in &batch {
                runs.iter_mut().find(|r| &r.id == id).unwrap().start(t0);
            }
            // Finish everything that is running.
            for r in runs.iter_mut().filter(|r| r.state == SubtaskState::Running) {
                let code = if fail.contains(&r.id.as_str()) { 1 } else { 0 };
                r.finish(Some(code), t0);
            }
        }
        panic!("plan did not finish");
    }

    #[test]
    fn valid_plans_never_deadlock() {
        let diamond = plan(&[("1", &[]), ("2", &["1"]), ("3", &["1"]), ("4", &["2", "3"])]);
        let runs = simulate(&diamond, &[]);
        assert_eq!(overall_status(&runs), PlanStatus::Done);
        let runs = simulate(&diamond, &["2"]);
        assert_eq!(runs[3].state, SubtaskState::Skipped);
        assert_eq!(overall_status(&runs), PlanStatus::DoneWithFailures);
        let wide = plan(&[
            ("a", &[]),
            ("b", &[]),
            ("c", &[]),
            ("d", &[]),
            ("e", &[]),
            ("f", &["a", "b", "c", "d", "e"]),
        ]);
        assert_eq!(overall_status(&simulate(&wide, &[])), PlanStatus::Done);
        let runs = simulate(&plan(&[("1", &[]), ("2", &["1"])]), &["1"]);
        assert_eq!(overall_status(&runs), PlanStatus::Failed);
    }

    #[test]
    fn finished_and_overall_status() {
        let p = plan(&[("1", &[]), ("2", &[])]);
        let mut runs = initial_runs(&p);
        assert!(!is_finished(&runs));
        assert_eq!(overall_status(&runs), PlanStatus::Running);
        set(&mut runs, "1", SubtaskState::Done);
        set(&mut runs, "2", SubtaskState::Running);
        assert_eq!(overall_status(&runs), PlanStatus::Running);
        set(&mut runs, "2", SubtaskState::Done);
        assert!(is_finished(&runs));
        assert_eq!(overall_status(&runs), PlanStatus::Done);
        set(&mut runs, "2", SubtaskState::Skipped);
        assert_eq!(overall_status(&runs), PlanStatus::DoneWithFailures);
        set(&mut runs, "1", SubtaskState::Failed);
        assert_eq!(overall_status(&runs), PlanStatus::Failed);
    }

    #[test]
    fn worktree_plan_rules() {
        let root = Path::new("/home/u/proj");
        let w = worktree_plan("r1", "2", true, root, true);
        assert!(w.use_worktree);
        assert_eq!(w.branch, "orbit/r1/2");
        assert_eq!(w.path, PathBuf::from("/home/u/.orbit-worktrees/r1/2"));
        assert!(!worktree_plan("r1", "2", true, root, false).use_worktree);
        assert!(!worktree_plan("r1", "2", false, root, true).use_worktree);
        let w = worktree_plan("r 1", "a/b", true, root, true);
        assert_eq!(w.branch, "orbit/r-1/a-b");
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration(Duration::from_secs(6)), "6 s");
        assert_eq!(format_duration(Duration::from_secs(112)), "1:52");
        assert_eq!(format_duration(Duration::from_secs(3723)), "1:02:03");
    }

    #[test]
    fn consolidation_formats_and_truncates() {
        let p = plan(&[("1", &[]), ("2", &[]), ("3", &["2"])]);
        let mut runs = initial_runs(&p);
        let t0 = Instant::now();
        runs[0].start(t0);
        runs[0].push_output("all good", 50);
        runs[0].finish(Some(0), t0 + Duration::from_secs(18));
        runs[1].start(t0);
        for i in 0..10 {
            runs[1].push_output(&format!("error {i}"), 50);
        }
        runs[1].finish(Some(2), t0 + Duration::from_secs(112));
        mark_skips(&p, &mut runs);
        let md = consolidate_results("Fix test", &runs, 3);
        assert!(md.starts_with("# Fix test\n"));
        assert!(md.contains("Done with failures (1 of 3"));
        assert!(md.contains("| T1 | Done | 0 | 18 s |"));
        assert!(md.contains("| T2 | Failed | 2 | 1:52 |"));
        assert!(md.contains("| T3 | Skipped | - | - |"));
        assert!(md.contains("## T2 (last lines)"));
        assert!(md.contains("(7 lines omitted)"));
        assert!(md.contains("error 9"));
        assert!(!md.contains("error 6"));
        assert!(md.contains("## T1 (output)"));
        assert!(!md.contains("## T3"));
    }

    #[test]
    fn stream_json_lines_are_reduced() {
        let a = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hello"},{"type":"tool_use","name":"Bash"}]}}"#;
        assert_eq!(
            display_output_line(a).as_deref(),
            Some("Hello\n> tool: Bash")
        );
        assert_eq!(
            display_output_line(r#"{"type":"system","subtype":"init"}"#),
            None
        );
        assert_eq!(
            display_output_line(r#"{"type":"result","result":"end"}"#).as_deref(),
            Some("end")
        );
        assert_eq!(
            display_output_line("plain text").as_deref(),
            Some("plain text")
        );
        assert_eq!(display_output_line("   "), None);
        let raw =
            "{\"type\":\"system\"}\n{\"type\":\"result\",\"result\":\"{\\\"subtasks\\\":[]}\"}\n";
        assert_eq!(headless_result_text(raw), "{\"subtasks\":[]}");
        assert_eq!(headless_result_text("plain {x}"), "plain {x}");
    }

    #[test]
    fn levels_follow_dependencies() {
        let p = plan(&[("1", &[]), ("2", &["1"]), ("3", &["1"]), ("4", &["2", "3"])]);
        assert_eq!(dependency_levels(&p), [0, 1, 1, 2]);
    }
    #[test]
    fn rerun_resets_node_and_skipped_dependents_only() {
        // 1 -> 2 -> 3 and 1 -> 4; 5 is independent and keeps its result.
        let p = plan(&[
            ("1", &[]),
            ("2", &["1"]),
            ("3", &["2"]),
            ("4", &["1"]),
            ("5", &[]),
        ]);
        let mut runs = initial_runs(&p);
        set(&mut runs, "1", SubtaskState::Failed);
        set(&mut runs, "5", SubtaskState::Done);
        mark_skips(&p, &mut runs);
        assert!(can_rerun(&p, &runs, "1"));
        assert!(!can_rerun(&p, &runs, "2"), "skipped: rerun the failure");
        assert!(!can_rerun(&p, &runs, "nope"));
        let reset = reset_for_rerun(&p, &mut runs, "1");
        assert_eq!(reset[0], "1");
        let mut sorted = reset.clone();
        sorted.sort();
        assert_eq!(sorted, vec!["1", "2", "3", "4"]);
        assert!(runs[..4].iter().all(|r| r.state == SubtaskState::Pending));
        assert_eq!(runs[4].state, SubtaskState::Done);
        assert_eq!(ready_batch(&p, &runs, 3), vec!["1"]);
    }

    #[test]
    fn subtask_skipped_by_a_stop_can_be_resumed() {
        let p = plan(&[("1", &[]), ("2", &["1"])]);
        let mut runs = initial_runs(&p);
        set(&mut runs, "1", SubtaskState::Done);
        set(&mut runs, "2", SubtaskState::Skipped);
        assert!(can_rerun(&p, &runs, "2"));
        assert_eq!(reset_for_rerun(&p, &mut runs, "2"), vec!["2"]);
        assert_eq!(runs[0].state, SubtaskState::Done);
    }

    #[test]
    fn rerun_of_done_node_keeps_finished_dependents() {
        let p = plan(&[("1", &[]), ("2", &["1"])]);
        let mut runs = initial_runs(&p);
        set(&mut runs, "1", SubtaskState::Done);
        set(&mut runs, "2", SubtaskState::Done);
        assert_eq!(reset_for_rerun(&p, &mut runs, "1"), vec!["1"]);
        assert_eq!(runs[1].state, SubtaskState::Done);
        // A running or pending node cannot be rerun.
        set(&mut runs, "1", SubtaskState::Running);
        assert!(reset_for_rerun(&p, &mut runs, "1").is_empty());
    }
}
