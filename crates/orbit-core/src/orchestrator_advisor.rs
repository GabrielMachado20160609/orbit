//! ADVISOR mode of the orchestrator: every step runs on a cheap model (the
//! executor) and a strong model (the advisor) is called only at three points:
//! before the plan is chosen, when the same subtask fails twice, and before
//! the result is consolidated. Calls are capped per run. Pure logic: prompts,
//! settings, the call budget and token/cost accounting; no processes.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::agent::AgentKind;
use crate::orchestrator_manual::ManualEntry;
use crate::orchestrator_plan::{model_for, parse_plan, Plan, PlanSubtask, TaskTier};
use crate::orchestrator_run::dependency_levels;

/// Advisor calls allowed per run when the user has not chosen a limit.
pub const DEFAULT_ADVISOR_CALLS: u32 = 4;
/// Upper bound accepted for the limit.
pub const MAX_ADVISOR_CALLS: u32 = 20;
/// Failures of the same subtask that make the executor ask the advisor.
pub const FAILURES_BEFORE_ADVICE: u32 = 2;
/// Executor attempts per subtask: first run, retry, and one more run with the
/// advisor's guidance.
pub const MAX_EXECUTOR_ATTEMPTS: u32 = 3;

fn default_calls() -> u32 {
    DEFAULT_ADVISOR_CALLS
}

/// Models used by ADVISOR mode (Settings > Orchestrator).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdvisorSettings {
    /// Cheap model that plans and runs every subtask.
    pub executor: ManualEntry,
    /// Strong model called only at the three advisor points.
    pub advisor: ManualEntry,
    /// Most advisor calls in one run.
    #[serde(default = "default_calls")]
    pub max_calls: u32,
}

impl AdvisorSettings {
    /// Light tier as executor and heavy tier as advisor of one provider.
    pub fn default_for(kind: AgentKind) -> Self {
        Self {
            executor: ManualEntry::new(kind, &model_for(kind, TaskTier::Light)),
            advisor: ManualEntry::new(kind, &model_for(kind, TaskTier::Heavy)),
            max_calls: DEFAULT_ADVISOR_CALLS,
        }
    }

    /// The limit kept between 1 and [`MAX_ADVISOR_CALLS`].
    pub fn call_limit(&self) -> u32 {
        self.max_calls.clamp(1, MAX_ADVISOR_CALLS)
    }
}

/// Where in a run the advisor is called.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AdvisorPoint {
    Plan,
    Failure,
    Consolidate,
}

impl AdvisorPoint {
    pub fn id(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Failure => "failure",
            Self::Consolidate => "consolidate",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Plan => "Revisão do plano",
            Self::Failure => "Falha repetida",
            Self::Consolidate => "Consolidação",
        }
    }

    /// One word for the graph node ("plano", "falha", "resultado").
    pub fn short_name(self) -> &'static str {
        match self {
            Self::Plan => "plano",
            Self::Failure => "falha",
            Self::Consolidate => "resultado",
        }
    }
}

/// Who spent the tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Executor,
    Advisor,
}

impl Role {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Executor => "Executor",
            Self::Advisor => "Conselheiro",
        }
    }
}

/// Tokens and cost reported by a CLI run. Cost is known only when the CLI
/// reports it (Claude Code does in its final `result` event).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
}

impl Usage {
    pub fn add(&mut self, other: Usage) {
        self.input_tokens += other.input_tokens;
        self.output_tokens += other.output_tokens;
        self.cost_usd = match (self.cost_usd, other.cost_usd) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0.0) + b.unwrap_or(0.0)),
        };
    }

    pub fn total_tokens(&self) -> u64 {
        self.input_tokens + self.output_tokens
    }

    pub fn is_empty(&self) -> bool {
        self.total_tokens() == 0 && self.cost_usd.is_none()
    }
}

impl fmt::Display for Usage {
    /// "12,3 mil tokens · US$ 0,04" (cost only when known).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&format_tokens(self.total_tokens()))?;
        if let Some(c) = self.cost_usd {
            write!(f, " · {}", format_cost(c))?;
        }
        Ok(())
    }
}

/// Token count in Portuguese: "850 tokens", "12,3 mil tokens", "1,2 mi tokens".
pub fn format_tokens(n: u64) -> String {
    let (value, unit) = if n >= 1_000_000 {
        (n as f64 / 1_000_000.0, " mi")
    } else if n >= 1_000 {
        (n as f64 / 1_000.0, " mil")
    } else {
        return format!("{n} tokens");
    };
    format!("{value:.1}{unit} tokens").replace('.', ",")
}

/// Cost in dollars with a decimal comma: "US$ 0,0412".
pub fn format_cost(usd: f64) -> String {
    let digits = if usd >= 1.0 { 2 } else { 4 };
    format!("US$ {usd:.digits$}").replace('.', ",")
}

/// Usage from one line of `--output-format stream-json`: the final `result`
/// event carries `usage` and `total_cost_usd`. Cache reads count as input.
pub fn parse_usage_line(line: &str) -> Option<Usage> {
    let t = line.trim();
    if !t.starts_with('{') || !t.contains("\"result\"") {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(t).ok()?;
    if v.get("type").and_then(|x| x.as_str()) != Some("result") {
        return None;
    }
    let usage = v.get("usage");
    let num = |key: &str| {
        usage
            .and_then(|u| u.get(key))
            .and_then(|x| x.as_u64())
            .unwrap_or(0)
    };
    let out = Usage {
        input_tokens: num("input_tokens")
            + num("cache_read_input_tokens")
            + num("cache_creation_input_tokens"),
        output_tokens: num("output_tokens"),
        cost_usd: v.get("total_cost_usd").and_then(|x| x.as_f64()),
    };
    (!out.is_empty()).then_some(out)
}

/// Advisor calls left in a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdvisorBudget {
    pub limit: u32,
    pub used: u32,
}

impl AdvisorBudget {
    pub fn new(limit: u32) -> Self {
        Self { limit, used: 0 }
    }

    pub fn remaining(&self) -> u32 {
        self.limit.saturating_sub(self.used)
    }

    /// Reserve one call; false when the limit was reached.
    pub fn take(&mut self) -> bool {
        if self.remaining() == 0 {
            return false;
        }
        self.used += 1;
        true
    }
}

/// What to do after a subtask failed `failures` times in ADVISOR mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureStep {
    /// Run it again on the executor as is.
    Retry,
    /// Ask the advisor, then run it once more with the guidance.
    AskAdvisor,
    /// Give up: the subtask stays Failed.
    GiveUp,
}

/// Retry once, ask the advisor on the second failure (when a call is left),
/// give up after that.
pub fn after_failure(failures: u32, calls_left: u32) -> FailureStep {
    if failures < FAILURES_BEFORE_ADVICE {
        FailureStep::Retry
    } else if failures == FAILURES_BEFORE_ADVICE && calls_left > 0 {
        FailureStep::AskAdvisor
    } else {
        FailureStep::GiveUp
    }
}

/// Plan as compact JSON for the advisor prompt.
pub fn plan_json(plan: &Plan) -> String {
    serde_json::to_string(plan).unwrap_or_default()
}

/// Ask the advisor to review the executor's plan and answer with the plan to
/// run (the same JSON format the planner uses).
pub fn plan_review_prompt(task: &str, plan: &Plan) -> String {
    format!(
        "You are the advisor of a coding agent orchestrator. A cheaper model (the executor) \
planned the task below and will run each subtask. Review the plan: fix dependencies, merge or \
split subtasks when that avoids rework, make every prompt self-contained and set changes_code \
correctly. Keep the plan lean and write its text in the same language as the task.\n\n\
Task:\n{task}\n\n\
Executor's plan:\n{}\n\n\
Reply ONLY with the JSON of the final plan, with no text before or after it and no code fences, \
in the same format: {{\"subtasks\":[{{\"id\":\"1\",\"title\":\"...\",\"prompt\":\"...\",\
\"tier\":\"light|standard|heavy\",\"reason\":\"...\",\"depends_on\":[],\"changes_code\":false}}]}}",
        plan_json(plan)
    )
}

/// The plan the advisor answered with, or the executor's plan when the answer
/// is not a valid plan. The flag says whether the advisor's plan was used.
pub fn reviewed_plan(original: Plan, advisor_text: &str) -> (Plan, bool) {
    match parse_plan(advisor_text) {
        Ok(p) => (p, true),
        Err(_) => (original, false),
    }
}

/// Ask for guidance on a subtask that failed twice on the executor.
pub fn failure_prompt(task: &str, subtask: &PlanSubtask, output_tail: &str) -> String {
    format!(
        "You are the advisor of a coding agent orchestrator. The subtask below failed twice on \
the executor (a cheaper model). Read the output, state the likely cause in a few lines and write \
concrete instructions for the executor's next attempt, in the same language as the task. Do not \
run anything.\n\n\
Overall task:\n{task}\n\n\
Subtask {} ({}):\n{}\n\n\
Last lines of the attempts:\n{output_tail}",
        subtask.id, subtask.title, subtask.prompt
    )
}

/// Subtask prompt for the attempt that follows the advisor's guidance.
pub fn with_advice(prompt: &str, advice: &str) -> String {
    format!(
        "{prompt}\n\nThe previous attempts failed. Advisor guidance:\n{}",
        advice.trim()
    )
}

/// Ask the advisor to write the final result from the subtasks' outputs.
pub fn consolidate_prompt(task: &str, results_md: &str) -> String {
    format!(
        "You are the advisor of a coding agent orchestrator. The subtasks of the task below have \
finished. Write the consolidated result for the user in Markdown, in the same language as the \
task: what was done, what failed and what is still missing, in a few lines. Use only what is in \
the outputs.\n\n\
Task:\n{task}\n\n\
Subtask outputs:\n{results_md}"
    )
}

/// Graph of a run with its advisor calls as extra nodes. Node indices:
/// subtasks first (plan order), then advisor calls (call order).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvisorGraph {
    /// Column of every node, subtasks then advisor calls.
    pub levels: Vec<usize>,
    /// Extra (from, to) edges that link advisor nodes to subtasks.
    pub edges: Vec<(usize, usize)>,
}

/// Place advisor calls on the dependency graph:
/// - plan review: first column, feeding the subtasks with no dependency;
/// - repeated failure: the column before the subtask it helped, feeding it;
/// - consolidation: last column, fed by the subtasks nothing depends on.
///
/// Subtasks move one column right when a plan or failure node needs the
/// column before them.
pub fn advisor_graph(plan: &Plan, calls: &[(AdvisorPoint, Option<String>)]) -> AdvisorGraph {
    let n = plan.subtasks.len();
    let base = dependency_levels(plan);
    let shift = usize::from(
        calls
            .iter()
            .any(|(p, _)| matches!(p, AdvisorPoint::Plan | AdvisorPoint::Failure)),
    );
    let mut levels: Vec<usize> = base.iter().map(|l| l + shift).collect();
    let last = levels.iter().copied().max().map_or(shift, |m| m + 1);
    let index = |id: &str| plan.subtasks.iter().position(|t| t.id == id);
    let roots: Vec<usize> = (0..n)
        .filter(|&i| {
            plan.subtasks[i]
                .depends_on
                .iter()
                .all(|d| index(d).is_none())
        })
        .collect();
    let sinks: Vec<usize> = (0..n)
        .filter(|&i| {
            let id = &plan.subtasks[i].id;
            !plan.subtasks.iter().any(|t| t.depends_on.contains(id))
        })
        .collect();
    let mut edges = Vec::new();
    for (k, (point, subtask)) in calls.iter().enumerate() {
        let node = n + k;
        match point {
            AdvisorPoint::Plan => {
                levels.push(0);
                edges.extend(roots.iter().map(|&r| (node, r)));
            }
            AdvisorPoint::Failure => match subtask.as_deref().and_then(index) {
                Some(i) => {
                    levels.push(levels[i].saturating_sub(1));
                    edges.push((node, i));
                }
                None => levels.push(0),
            },
            AdvisorPoint::Consolidate => {
                levels.push(last);
                edges.extend(sinks.iter().map(|&s| (s, node)));
            }
        }
    }
    AdvisorGraph { levels, edges }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advisor_nodes_sit_before_and_after_the_subtasks() {
        let plan = parse_plan(
            r#"{"subtasks":[
                {"id":"a","title":"A","prompt":"p","tier":"light"},
                {"id":"b","title":"B","prompt":"p","tier":"light","depends_on":["a"]},
                {"id":"c","title":"C","prompt":"p","tier":"light"}
            ]}"#,
        )
        .unwrap();
        let g = advisor_graph(
            &plan,
            &[
                (AdvisorPoint::Plan, None),
                (AdvisorPoint::Failure, Some("b".into())),
                (AdvisorPoint::Consolidate, None),
            ],
        );
        // a, b, c, plan, failure(b), consolidate
        assert_eq!(g.levels, [1, 2, 1, 0, 1, 3]);
        assert_eq!(g.edges, [(3, 0), (3, 2), (4, 1), (1, 5), (2, 5)]);

        // Consolidation only: nothing shifts.
        let g = advisor_graph(&plan, &[(AdvisorPoint::Consolidate, None)]);
        assert_eq!(g.levels, [0, 1, 0, 2]);
        assert!(advisor_graph(&plan, &[]).edges.is_empty());
    }

    #[test]
    fn defaults_use_light_executor_and_heavy_advisor() {
        let s = AdvisorSettings::default_for(AgentKind::Claude);
        assert_eq!(s.executor.model, "haiku");
        assert_eq!(s.advisor.model, "opus");
        assert_eq!(s.call_limit(), DEFAULT_ADVISOR_CALLS);
        let none = AdvisorSettings {
            max_calls: 0,
            ..s.clone()
        };
        assert_eq!(none.call_limit(), 1);
        let many = AdvisorSettings {
            max_calls: 500,
            ..s
        };
        assert_eq!(many.call_limit(), MAX_ADVISOR_CALLS);
    }

    #[test]
    fn settings_round_trip_with_default_limit() {
        let json = r#"{"executor":{"provider":"claude","model":"haiku"},
            "advisor":{"provider":"codex","model":"gpt-5","effort":"high"}}"#;
        let s: AdvisorSettings = serde_json::from_str(json).unwrap();
        assert_eq!(s.max_calls, DEFAULT_ADVISOR_CALLS);
        assert_eq!(s.advisor.effort.as_deref(), Some("high"));
        let back: AdvisorSettings =
            serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn usage_comes_from_the_result_event() {
        let line = r#"{"type":"result","subtype":"success","total_cost_usd":0.0412,
            "usage":{"input_tokens":1200,"cache_read_input_tokens":800,"output_tokens":350},
            "result":"ok"}"#
            .replace('\n', "");
        let u = parse_usage_line(&line).unwrap();
        assert_eq!(u.input_tokens, 2000);
        assert_eq!(u.output_tokens, 350);
        assert_eq!(u.cost_usd, Some(0.0412));
        assert!(parse_usage_line(r#"{"type":"assistant","message":{}}"#).is_none());
        assert!(parse_usage_line("any text with result").is_none());
        assert!(parse_usage_line(r#"{"type":"result","result":"no usage"}"#).is_none());
    }

    #[test]
    fn usage_adds_and_formats_in_portuguese() {
        let mut total = Usage::default();
        total.add(Usage {
            input_tokens: 10_000,
            output_tokens: 2_345,
            cost_usd: None,
        });
        assert_eq!(total.to_string(), "12,3 mil tokens");
        total.add(Usage {
            input_tokens: 0,
            output_tokens: 0,
            cost_usd: Some(0.5),
        });
        assert_eq!(total.to_string(), "12,3 mil tokens · US$ 0,5000");
        assert_eq!(format_tokens(850), "850 tokens");
        assert_eq!(format_tokens(1_250_000), "1,2 mi tokens");
        assert_eq!(format_cost(3.456), "US$ 3,46");
    }

    #[test]
    fn budget_stops_at_the_limit() {
        let mut b = AdvisorBudget::new(2);
        assert!(b.take());
        assert!(b.take());
        assert!(!b.take());
        assert_eq!(b.used, 2);
        assert_eq!(b.remaining(), 0);
    }

    #[test]
    fn failures_retry_then_ask_then_give_up() {
        assert_eq!(after_failure(1, 3), FailureStep::Retry);
        assert_eq!(after_failure(2, 3), FailureStep::AskAdvisor);
        assert_eq!(after_failure(2, 0), FailureStep::GiveUp);
        assert_eq!(after_failure(3, 3), FailureStep::GiveUp);
    }

    #[test]
    fn reviewed_plan_falls_back_to_the_executor_plan() {
        let original =
            parse_plan(r#"{"subtasks":[{"id":"1","title":"A","prompt":"p","tier":"light"}]}"#)
                .unwrap();
        let prompt = plan_review_prompt("task", &original);
        assert!(prompt.contains("\"id\":\"1\""));
        let (same, used) = reviewed_plan(original.clone(), "I don't know");
        assert!(!used);
        assert_eq!(same, original);
        let better = r#"{"subtasks":[{"id":"1","title":"A","prompt":"p","tier":"light"},
            {"id":"2","title":"B","prompt":"q","tier":"standard","depends_on":["1"]}]}"#;
        let (plan, used) = reviewed_plan(original, better);
        assert!(used);
        assert_eq!(plan.subtasks.len(), 2);
    }

    #[test]
    fn advice_is_appended_to_the_subtask_prompt() {
        let p = with_advice("Run the tests", "  Install the dependency first.\n");
        assert!(p.starts_with("Run the tests"));
        assert!(p.contains("Advisor guidance:"));
        assert!(p.ends_with("Install the dependency first."));
    }
}
