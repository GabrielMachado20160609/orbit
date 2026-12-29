//! Runs a Flow: plans a task, runs its nodes with the agent CLIs and collects the result.
//!
//! The scheduling rules live in `orbit_core::orchestrator_run`; this module owns the worker
//! threads and child processes and has no user interface, so the desktop app and
//! `orbit-server` can drive the same runner. Workers never touch the state: they push
//! [`OrchEvent`]s into a queue that the owner drains with [`FlowRunner::poll`] on a short timer
//! while [`FlowRunner::is_active`].

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use orbit_core::flow::{FlowRunStatus, FlowRunSummary};
use orbit_core::orchestrator_advisor::{
    after_failure, consolidate_prompt, failure_prompt, parse_usage_line, plan_review_prompt,
    reviewed_plan, with_advice, AdvisorBudget, AdvisorPoint, AdvisorSettings, FailureStep, Role,
    Usage,
};
use orbit_core::orchestrator_history::{
    history_dir, prune_runs_in, save_run_in, AdvisorCallRecord, AdvisorRunRecord,
    OrchestratorRunRecord, SubtaskRecord,
};
use orbit_core::orchestrator_outcome::{node_prompt, strip_outcome_block, FileStat};
use orbit_core::worktree_setup::WorktreeSetup;
use orbit_core::{
    can_rerun, consolidate_results, dependency_commits, dependency_outcomes, display_output_line,
    headless_command, headless_result_text, initial_runs, is_finished, mark_skips, model_for,
    parse_plan, planning_prompt, ready_batch, reset_for_rerun, resolve_subtask_model,
    worktree_plan, AgentKind, HeadlessAccess, ManualEntry, ManualProfile, ModelChoice, NodeOutcome,
    OrchestratorMode, OrchestratorProvider, Plan, PlanSubtask, SubtaskRun, SubtaskState, TaskTier,
    VaultExposure, VaultScope, Verdict, MAX_PARALLEL_SUBTASKS, OUTPUT_TAIL_LINES,
};
use orbit_core::{
    codebase_map, depends_on, review_instructions, squad_planning_prompt, squad_ready_batch,
    with_review_feedback, AgentRole, FlowBudget, FlowSpend, SquadPolicy,
};

use crate::activity::{ActivityFact, ActivityHandle};
use crate::flow_process::{run_process, OnLine};
use crate::flow_text::{tr, trf};
use crate::flow_worktree::{self, NodeError, NodeRequest};
/// Env var: path to a plan JSON used instead of calling the planner model
/// (dev/screenshot mode only; no LLM is contacted).
pub const FAKE_PLAN_ENV: &str = "ORBIT_ORCHESTRATOR_FAKE_PLAN";
/// Env var: shell command run (via `sh -c`) for each subtask instead of the
/// provider CLI. Receives `ORBIT_SUBTASK_ID`, `ORBIT_SUBTASK_TIER` and
/// `ORBIT_SUBTASK_PROMPT`. Defaults to a harmless `printf` in fake-plan mode.
pub const FAKE_CMD_ENV: &str = "ORBIT_ORCHESTRATOR_FAKE_CMD";
/// Env var: shell command run for each advisor call in fake mode. Receives
/// `ORBIT_ADVISOR_POINT` (plan, failure, consolidate) and `ORBIT_ADVISOR_PROMPT`.
pub const FAKE_ADVISOR_ENV: &str = "ORBIT_ORCHESTRATOR_FAKE_ADVISOR";

/// Generous per-process timeout.
pub const PROCESS_TIMEOUT: Duration = Duration::from_secs(20 * 60);

/// Lines of output kept for the summary per subtask.
const SUMMARY_TAIL_LINES: usize = 12;

/// How one attempt of a node ended.
#[derive(Debug)]
pub enum NodeEnd {
    /// The agent ran. `outcome` is present when it succeeded and its work was handed over.
    Exited {
        code: Option<i32>,
        outcome: Option<NodeOutcome>,
    },
    /// The host could not isolate the node or commit its work.
    Failed(String),
    /// A person has to decide before the node can go on.
    Attention {
        message: String,
        outcome: NodeOutcome,
    },
}

#[derive(Debug)]
pub enum OrchEvent {
    Planned {
        generation: u64,
        result: Result<Plan, String>,
    },
    /// `attempt` tells apart a node rerun from the attempt it replaced.
    Output {
        generation: u64,
        id: String,
        attempt: u64,
        line: String,
    },
    Exited {
        generation: u64,
        id: String,
        attempt: u64,
        end: NodeEnd,
    },
    /// Tokens/cost reported by a CLI run.
    Usage {
        generation: u64,
        role: Role,
        /// Subtask id or advisor node id; `None` for the planner.
        node: Option<String>,
        usage: Usage,
    },
    /// Output line of an advisor call (`call` indexes `advisor_calls`).
    AdvisorOutput {
        generation: u64,
        call: usize,
        line: String,
    },
    /// Answer of an advisor call: the result text, or why it failed.
    Advised {
        generation: u64,
        call: usize,
        result: Result<String, String>,
    },
}

/// How subtasks (and the planner) are executed.
#[derive(Debug, Clone)]
pub struct RunnerConfig {
    pub kind: AgentKind,
    pub provider_name: String,
    pub program: PathBuf,
    pub cwd: PathBuf,
    pub fake_plan: Option<PathBuf>,
    pub fake_cmd: Option<String>,
    /// MANUAL mode: tier table + per-subtask overrides. `None` = AUTO.
    pub manual: Option<ManualSetup>,
    /// ADVISOR mode: executor and advisor models. `None` = not in ADVISOR.
    pub advisor: Option<AdvisorSetup>,
    /// SQUAD mode: roles, cross-review and budget. `None` = not in SQUAD.
    pub squad: Option<SquadSetup>,
    /// Reference notes from the vaults mapped to the project (opt-in), appended to prompts.
    pub vault_context: Option<String>,
    /// Vault content linked to the project, the same for planner, advisor and every node.
    pub vaults: VaultScope,
    /// Variables of the project's environment profile.
    pub session_env: Vec<(String, String)>,
    /// What to copy and run in each new worktree.
    pub worktree_setup: WorktreeSetup,
    /// Let nodes that change code run any command without asking. Off unless the person chose it.
    pub skip_permissions: bool,
    /// Extra limits asked for by whoever started the run.
    pub limits: RunLimits,
}

/// Limits of one run on top of its mode. The default adds none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RunLimits {
    /// The plan waits in [`Phase::Review`] in any mode.
    pub require_approval: bool,
    /// Fewer steps at once than [`MAX_PARALLEL_SUBTASKS`].
    pub max_parallel: Option<usize>,
    /// Budget of a run that is not in SQUAD mode, which carries its own.
    pub budget: FlowBudget,
}

/// ADVISOR-mode selection carried by a run.
#[derive(Debug, Clone)]
pub struct AdvisorSetup {
    pub settings: AdvisorSettings,
    /// Usable providers and the program that runs each.
    pub programs: HashMap<AgentKind, PathBuf>,
}

/// SQUAD-mode selection carried by a run.
#[derive(Debug, Clone)]
pub struct SquadSetup {
    pub policy: SquadPolicy,
    pub budget: FlowBudget,
    /// Usable providers and the program that runs each.
    pub programs: HashMap<AgentKind, PathBuf>,
    /// Give the planner the structural index of the repository.
    pub codebase_map: bool,
    /// Provider and tier of each subtask, filled when the plan is accepted.
    pub assignments: HashMap<String, (AgentKind, TaskTier)>,
}

impl SquadSetup {
    fn available(&self) -> Vec<AgentKind> {
        AgentKind::ALL
            .iter()
            .copied()
            .filter(|k| self.programs.contains_key(k))
            .collect()
    }
}

/// MANUAL-mode selection data carried by a run.
#[derive(Debug, Clone)]
pub struct ManualSetup {
    pub profile: ManualProfile,
    /// Subtask id -> override chosen before execution.
    pub overrides: HashMap<String, ManualEntry>,
    /// Usable providers and the program that runs each.
    pub programs: HashMap<AgentKind, PathBuf>,
}

impl RunnerConfig {
    /// Attach the project's reference-vault context and linked content.
    pub fn with_vault_context(mut self, context: Option<String>, vaults: VaultScope) -> Self {
        self.vault_context = context;
        self.vaults = vaults;
        self
    }

    /// Prompt with the vault context appended (`max_chars` of context).
    fn prompt_with_vaults(&self, prompt: &str, max_chars: usize) -> String {
        orbit_core::with_vault_context(prompt, self.vault_context.as_deref(), max_chars)
    }

    /// Export the project environment to a spawned process and return what `kind` gets for the
    /// linked vault content.
    fn apply_vault_env(
        &self,
        cmd: &mut Command,
        kind: AgentKind,
        access: HeadlessAccess,
    ) -> VaultExposure {
        let program = self.program_for(kind);
        // Headless runs carry the context in the prompt and never set a system prompt.
        let exposure = self.vaults.expose_headless(kind, access, Some(&program));
        // Environment profile of the project (Settings > Agents), e.g. Microsoft Foundry.
        let mut env = self.session_env.clone();
        exposure.apply_env(&mut env);
        cmd.envs(env.iter().map(|(k, v)| (k, v)));
        exposure
    }

    /// Switch this run to MANUAL mode. In fake mode every provider counts as
    /// available so the table can be exercised without installed CLIs.
    pub fn with_manual(
        mut self,
        profile: ManualProfile,
        providers: &[OrchestratorProvider],
    ) -> Self {
        let programs = self.usable_programs(providers);
        self.manual = Some(ManualSetup {
            profile,
            overrides: HashMap::new(),
            programs,
        });
        self
    }

    /// Switch this run to ADVISOR mode.
    pub fn with_advisor(
        mut self,
        settings: AdvisorSettings,
        providers: &[OrchestratorProvider],
    ) -> Self {
        let programs = self.usable_programs(providers);
        self.advisor = Some(AdvisorSetup { settings, programs });
        self
    }

    /// Switch this run to SQUAD mode.
    pub fn with_squad(
        mut self,
        policy: SquadPolicy,
        budget: FlowBudget,
        providers: &[OrchestratorProvider],
    ) -> Self {
        let programs = self.usable_programs(providers);
        self.squad = Some(SquadSetup {
            policy,
            budget,
            programs,
            codebase_map: true,
            assignments: HashMap::new(),
        });
        self
    }

    /// Program of every usable provider. In fake mode every provider counts as
    /// available so the tables can be exercised without installed CLIs.
    fn usable_programs(&self, providers: &[OrchestratorProvider]) -> HashMap<AgentKind, PathBuf> {
        let mut programs: HashMap<AgentKind, PathBuf> = providers
            .iter()
            .filter(|p| p.available)
            .map(|p| {
                (
                    p.kind,
                    p.resolved_path
                        .clone()
                        .unwrap_or_else(|| PathBuf::from(p.kind.binary())),
                )
            })
            .collect();
        if self.is_fake() {
            for &k in AgentKind::ALL {
                programs
                    .entry(k)
                    .or_insert_with(|| PathBuf::from(k.binary()));
            }
        }
        programs
            .entry(self.kind)
            .or_insert_with(|| self.program.clone());
        programs
    }

    /// Build from the active provider (or fake mode from the environment).
    /// Returns `None` when there is neither a provider nor a fake plan.
    pub fn resolve(active: Option<&OrchestratorProvider>, cwd: PathBuf) -> Option<Self> {
        let fake_plan = std::env::var_os(FAKE_PLAN_ENV)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let fake_cmd = std::env::var(FAKE_CMD_ENV).ok().filter(|v| !v.is_empty());
        match active {
            Some(p) => Some(Self {
                kind: p.kind,
                provider_name: p.name.clone(),
                program: p
                    .resolved_path
                    .clone()
                    .unwrap_or_else(|| PathBuf::from(p.kind.binary())),
                cwd,
                fake_plan,
                fake_cmd,
                manual: None,
                advisor: None,
                squad: None,
                vault_context: None,
                vaults: VaultScope::default(),
                session_env: Vec::new(),
                worktree_setup: WorktreeSetup::default(),
                skip_permissions: false,
                limits: RunLimits::default(),
            }),
            None => fake_plan.map(|fp| Self {
                kind: AgentKind::Claude,
                provider_name: AgentKind::Claude.display_name().to_string(),
                program: PathBuf::from(AgentKind::Claude.binary()),
                cwd,
                fake_plan: Some(fp),
                fake_cmd,
                manual: None,
                advisor: None,
                squad: None,
                vault_context: None,
                vaults: VaultScope::default(),
                session_env: Vec::new(),
                worktree_setup: WorktreeSetup::default(),
                skip_permissions: false,
                limits: RunLimits::default(),
            }),
        }
    }

    fn is_fake(&self) -> bool {
        self.fake_plan.is_some() || self.fake_cmd.is_some()
    }

    /// Provider and model of a subtask: AUTO tier default, or in MANUAL the
    /// override / profile entry.
    pub fn resolve_model(&self, id: &str, tier: TaskTier) -> (AgentKind, ModelChoice) {
        if let Some(squad) = &self.squad {
            let (kind, tier) = squad
                .assignments
                .get(id)
                .copied()
                .unwrap_or((self.kind, tier));
            return (kind, model_for(kind, tier));
        }
        if let Some(a) = &self.advisor {
            return self.advisor_entry(&a.settings.executor, &a.programs, TaskTier::Light);
        }
        match &self.manual {
            Some(m) => {
                let available: Vec<AgentKind> = m.programs.keys().copied().collect();
                resolve_subtask_model(
                    OrchestratorMode::Manual,
                    self.kind,
                    Some(&m.profile),
                    m.overrides.get(id),
                    tier,
                    &available,
                )
            }
            None => (self.kind, model_for(self.kind, tier)),
        }
    }

    /// Entry of the ADVISOR settings, or the active provider's tier default
    /// when the entry points at a provider that is not available.
    fn advisor_entry(
        &self,
        entry: &ManualEntry,
        programs: &HashMap<AgentKind, PathBuf>,
        fallback: TaskTier,
    ) -> (AgentKind, ModelChoice) {
        entry
            .resolved()
            .filter(|(k, _)| programs.contains_key(k))
            .unwrap_or_else(|| (self.kind, model_for(self.kind, fallback)))
    }

    /// Provider and model of the advisor (ADVISOR mode only).
    pub fn advisor_model(&self) -> Option<(AgentKind, ModelChoice)> {
        let a = self.advisor.as_ref()?;
        Some(self.advisor_entry(&a.settings.advisor, &a.programs, TaskTier::Heavy))
    }

    /// Provider and model of the planner: the executor in ADVISOR mode.
    fn planner_model(&self) -> (AgentKind, ModelChoice) {
        if let Some(squad) = &self.squad {
            let architect = PlanSubtask {
                role: Some(AgentRole::Architect),
                ..PlanSubtask::default()
            };
            let (kind, tier) = squad
                .policy
                .route(&architect, self.kind, &squad.available(), None);
            return (kind, model_for(kind, tier));
        }
        match &self.advisor {
            Some(a) => self.advisor_entry(&a.settings.executor, &a.programs, TaskTier::Light),
            None => (self.kind, model_for(self.kind, TaskTier::Standard)),
        }
    }

    /// Program that runs `kind`.
    fn program_for(&self, kind: AgentKind) -> PathBuf {
        self.manual
            .as_ref()
            .and_then(|m| m.programs.get(&kind))
            .or_else(|| self.advisor.as_ref().and_then(|a| a.programs.get(&kind)))
            .or_else(|| self.squad.as_ref().and_then(|s| s.programs.get(&kind)))
            .cloned()
            .unwrap_or_else(|| {
                if kind == self.kind {
                    self.program.clone()
                } else {
                    PathBuf::from(kind.binary())
                }
            })
    }

    /// Command for one advisor call.
    fn advisor_command(&self, point: AdvisorPoint, prompt: &str) -> Command {
        if self.is_fake() {
            let script = std::env::var(FAKE_ADVISOR_ENV)
                .ok()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "printf 'advice: %s\\n' \"$ORBIT_ADVISOR_POINT\"".to_string());
            let mut c = Command::new("sh");
            c.arg("-c")
                .arg(script)
                .env("ORBIT_ADVISOR_POINT", point.id())
                .env("ORBIT_ADVISOR_PROMPT", prompt);
            self.apply_vault_env(&mut c, self.kind, HeadlessAccess::ReadOnly);
            return c;
        }
        let (kind, model) = self
            .advisor_model()
            .unwrap_or_else(|| (self.kind, model_for(self.kind, TaskTier::Heavy)));
        let prompt = self.prompt_with_vaults(prompt, 3000);
        self.agent_command(kind, &model, &prompt, HeadlessAccess::ReadOnly)
    }

    /// Headless command of `kind` with the project's environment.
    fn agent_command(
        &self,
        kind: AgentKind,
        model: &ModelChoice,
        prompt: &str,
        access: HeadlessAccess,
    ) -> Command {
        // The exposure depends only on the provider, so it is computed once and used for both
        // the environment and the arguments.
        let mut env_only = Command::new("");
        let exposure = self.apply_vault_env(&mut env_only, kind, access);
        let (_, args) = headless_command(kind, model, prompt, access, &exposure);
        let (program, args) = orbit_pty::direct_program(&self.program_for(kind), args);
        let mut c = Command::new(program);
        c.args(args);
        for (key, value) in env_only.get_envs() {
            if let Some(value) = value {
                c.env(key, value);
            }
        }
        c
    }

    /// Model label for a subtask (shown in nodes and the inspector).
    pub fn model_label(&self, id: &str, tier: TaskTier) -> String {
        self.resolve_model(id, tier).1.to_string()
    }

    /// Override chosen for a subtask, if any (MANUAL mode).
    pub fn override_for(&self, id: &str) -> Option<&ManualEntry> {
        self.manual.as_ref().and_then(|m| m.overrides.get(id))
    }

    /// Command of a node. `dependencies` go into the prompt as delimited data.
    fn subtask_command(&self, t: &PlanSubtask, dependencies: &[(String, NodeOutcome)]) -> Command {
        let review = t.reviews.as_deref().filter(|_| self.squad.is_some());
        let task = match review {
            Some(target) => format!("{}\n\n{}", t.prompt, review_instructions(target)),
            None => t.prompt.clone(),
        };
        if self.is_fake() {
            let script = self
                .fake_cmd
                .clone()
                .unwrap_or_else(|| "printf 'simulated: %s\\n' \"$ORBIT_SUBTASK_ID\"".to_string());
            let mut c = Command::new("sh");
            c.arg("-c").arg(script);
            c.env("ORBIT_SUBTASK_ID", &t.id)
                .env("ORBIT_SUBTASK_TIER", t.tier.id())
                .env("ORBIT_SUBTASK_PROMPT", node_prompt(&task, dependencies));
            let access = HeadlessAccess::for_node(t.changes_code, self.skip_permissions);
            self.apply_vault_env(&mut c, self.kind, access);
            c
        } else {
            let (kind, model) = self.resolve_model(&t.id, t.tier);
            let prompt = node_prompt(&self.prompt_with_vaults(&task, 2000), dependencies);
            let access = HeadlessAccess::for_node(t.changes_code, self.skip_permissions);
            self.agent_command(kind, &model, &prompt, access)
        }
    }
}

type Queue = Arc<Mutex<Vec<OrchEvent>>>;

fn push(queue: &Queue, ev: OrchEvent) {
    if let Ok(mut q) = queue.lock() {
        q.push(ev);
    }
}

fn spawn_planner(
    cfg: RunnerConfig,
    task: String,
    providers: Vec<OrchestratorProvider>,
    generation: u64,
    queue: Queue,
    cancel: Arc<AtomicBool>,
) {
    std::thread::spawn(move || {
        let result = if let Some(path) = &cfg.fake_plan {
            std::fs::read_to_string(path)
                .map_err(|e| {
                    trf(
                        "could not read {path}: {err}",
                        &[("path", &path.display()), ("err", &e)],
                    )
                })
                .and_then(|raw| parse_plan(&raw).map_err(|e| e.to_string()))
        } else {
            let base = match &cfg.squad {
                Some(squad) => {
                    let map = squad.codebase_map.then(|| codebase_map(&cfg.cwd)).flatten();
                    squad_planning_prompt(&task, &providers, map.as_deref())
                }
                None => planning_prompt(&task, &providers),
            };
            let prompt = cfg.prompt_with_vaults(&base, 6000);
            let (kind, model) = cfg.planner_model();
            let cmd = cfg.agent_command(kind, &model, &prompt, HeadlessAccess::ReadOnly);
            let stdout = Arc::new(Mutex::new(String::new()));
            let stderr = Arc::new(Mutex::new(String::new()));
            let (o, e) = (stdout.clone(), stderr.clone());
            let code = run_process(
                cmd,
                &cfg.cwd,
                PROCESS_TIMEOUT,
                &cancel,
                Arc::new(move |is_err, line| {
                    let buf = if is_err { &e } else { &o };
                    if let Ok(mut b) = buf.lock() {
                        b.push_str(&line);
                        b.push('\n');
                    }
                }),
            );
            let out = stdout.lock().map(|s| s.clone()).unwrap_or_default();
            for usage in out.lines().filter_map(parse_usage_line) {
                push(
                    &queue,
                    OrchEvent::Usage {
                        generation,
                        role: Role::Executor,
                        node: None,
                        usage,
                    },
                );
            }
            if code != Some(0) && out.trim().is_empty() {
                let err = stderr.lock().map(|s| s.clone()).unwrap_or_default();
                let last = err.lines().last().unwrap_or(tr("no output")).to_string();
                Err(trf("the planner failed ({last})", &[("last", &last)]))
            } else {
                parse_plan(&headless_result_text(&out)).map_err(|e| e.to_string())
            }
        };
        push(&queue, OrchEvent::Planned { generation, result });
    });
}

fn spawn_advisor(
    cfg: RunnerConfig,
    point: AdvisorPoint,
    prompt: String,
    call: usize,
    generation: u64,
    queue: Queue,
    cancel: Arc<AtomicBool>,
) {
    std::thread::spawn(move || {
        let stdout = Arc::new(Mutex::new(String::new()));
        let last_err = Arc::new(Mutex::new(String::new()));
        let (o, e, q) = (stdout.clone(), last_err.clone(), queue.clone());
        let code = run_process(
            cfg.advisor_command(point, &prompt),
            &cfg.cwd,
            PROCESS_TIMEOUT,
            &cancel,
            Arc::new(move |is_err, line| {
                if let Some(usage) = parse_usage_line(&line) {
                    push(
                        &q,
                        OrchEvent::Usage {
                            generation,
                            role: Role::Advisor,
                            node: Some(advisor_node_id(call)),
                            usage,
                        },
                    );
                }
                if let Some(text) = display_output_line(&line) {
                    push(
                        &q,
                        OrchEvent::AdvisorOutput {
                            generation,
                            call,
                            line: text,
                        },
                    );
                }
                if is_err {
                    if let Ok(mut b) = e.lock() {
                        *b = line;
                    }
                } else if let Ok(mut b) = o.lock() {
                    b.push_str(&line);
                    b.push('\n');
                }
            }),
        );
        let out = stdout.lock().map(|s| s.clone()).unwrap_or_default();
        let text = headless_result_text(&out);
        let result = if code == Some(0) && !text.trim().is_empty() {
            Ok(text)
        } else {
            let err = last_err.lock().map(|s| s.clone()).unwrap_or_default();
            let why = if err.trim().is_empty() {
                tr("no answer").to_string()
            } else {
                err
            };
            Err(trf("the advisor failed ({why})", &[("why", &why)]))
        };
        push(
            &queue,
            OrchEvent::Advised {
                generation,
                call,
                result,
            },
        );
    });
}

/// Stdout kept to read the final answer from.
const ANSWER_BYTES: usize = 512 * 1024;

/// Append a line, dropping the oldest half when the text gets too long.
fn push_answer(answer: &mut String, line: &str) {
    answer.push_str(line);
    answer.push('\n');
    if answer.len() > ANSWER_BYTES {
        let mut cut = answer.len() - ANSWER_BYTES / 2;
        while !answer.is_char_boundary(cut) {
            cut += 1;
        }
        answer.drain(..cut);
    }
}

/// One attempt of a node, with everything its worker thread needs.
struct NodeJob {
    cfg: RunnerConfig,
    run_id: String,
    node: PlanSubtask,
    title: String,
    /// Outcomes of the direct dependencies, for the prompt.
    dependencies: Vec<(String, NodeOutcome)>,
    /// Commits the node starts from.
    commits: Vec<String>,
    multi_node: bool,
    generation: u64,
    attempt: u64,
}

impl NodeJob {
    /// Prepare the folder, run the agent and hand over its work. Blocks.
    fn run(&self, cancel: &AtomicBool, on_line: &OnLine) -> NodeEnd {
        let request = NodeRequest {
            run_id: &self.run_id,
            node: &self.node,
            commits: &self.commits,
            multi_node: self.multi_node,
        };
        let setup = &self.cfg.worktree_setup;
        let workspace =
            match flow_worktree::prepare(&self.cfg.cwd, setup, &request, cancel, on_line) {
                Ok(workspace) => workspace,
                Err(NodeError::Failed(message)) => return NodeEnd::Failed(message),
                Err(NodeError::Conflict { files, message }) => {
                    let outcome = NodeOutcome {
                        summary: message.clone(),
                        verdict: Some(Verdict::Blocked),
                        files: files
                            .into_iter()
                            .map(|path| FileStat {
                                path,
                                ..FileStat::default()
                            })
                            .collect(),
                        ..NodeOutcome::default()
                    };
                    return NodeEnd::Attention { message, outcome };
                }
            };
        let stopped = NodeEnd::Exited {
            code: None,
            outcome: None,
        };
        // Stopped during the setup: the agent does not even start.
        if cancel.load(Ordering::SeqCst) {
            return stopped;
        }
        let answer = Arc::new(Mutex::new(String::new()));
        let (sink, forward) = (answer.clone(), on_line.clone());
        let code = run_process(
            self.cfg.subtask_command(&self.node, &self.dependencies),
            &workspace.cwd,
            PROCESS_TIMEOUT,
            cancel,
            Arc::new(move |is_err, line| {
                if !is_err {
                    if let Ok(mut answer) = sink.lock() {
                        push_answer(&mut answer, &line);
                    }
                }
                forward(is_err, line);
            }),
        );
        if code != Some(0) {
            return NodeEnd::Exited {
                code,
                outcome: None,
            };
        }
        let mut outcome = answer
            .lock()
            .map(|a| NodeOutcome::from_output(&a))
            .unwrap_or_default();
        if let Some(worktree) = &workspace.worktree {
            if cancel.load(Ordering::SeqCst) {
                return stopped;
            }
            if worktree.detached {
                flow_worktree::discard_review(worktree);
            } else {
                match flow_worktree::commit_changes(
                    worktree,
                    &self.title,
                    &self.run_id,
                    &self.node.id,
                    cancel,
                    on_line,
                ) {
                    Ok(done) => {
                        outcome.commit = done.commit;
                        outcome.files = done.files;
                    }
                    Err(message) => return NodeEnd::Failed(message),
                }
            }
        }
        NodeEnd::Exited {
            code,
            outcome: Some(outcome),
        }
    }
}

fn spawn_node(job: NodeJob, queue: Queue, cancel: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let (generation, attempt, id) = (job.generation, job.attempt, job.node.id.clone());
        let (q, line_id) = (queue.clone(), id.clone());
        let on_line: OnLine = Arc::new(move |_is_err, line| {
            if let Some(usage) = parse_usage_line(&line) {
                push(
                    &q,
                    OrchEvent::Usage {
                        generation,
                        role: Role::Executor,
                        node: Some(line_id.clone()),
                        usage,
                    },
                );
            }
            // The outcome block is for the runner, not for the person reading the output.
            if let Some(text) = display_output_line(&line).and_then(|t| strip_outcome_block(&t)) {
                push(
                    &q,
                    OrchEvent::Output {
                        generation,
                        id: line_id.clone(),
                        attempt,
                        line: text,
                    },
                );
            }
        });
        let end = job.run(&cancel, &on_line);
        push(
            &queue,
            OrchEvent::Exited {
                generation,
                id,
                attempt,
                end,
            },
        );
    });
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Planning,
    /// MANUAL mode: plan ready, waiting for the user to review and execute.
    Review,
    Running,
    Finished,
    Stopped,
    Error(String),
}

/// Append `line` to an output tail, keeping its last `max_lines` lines.
fn push_tail(tail: &mut String, line: &str, max_lines: usize) {
    if !tail.is_empty() {
        tail.push('\n');
    }
    tail.push_str(line.trim_end_matches(['\r', '\n']));
    let count = tail.lines().count();
    if count > max_lines {
        *tail = tail
            .lines()
            .skip(count - max_lines)
            .collect::<Vec<_>>()
            .join("\n");
    }
}

/// One advisor call of an ADVISOR-mode run.
#[derive(Debug, Clone)]
pub struct AdvisorCall {
    pub point: AdvisorPoint,
    /// Subtask the call is about (repeated failure only).
    pub subtask: Option<String>,
    /// Running, then Done or Failed.
    pub state: SubtaskState,
    pub started_at: Instant,
    pub duration: Option<Duration>,
    pub output_tail: String,
    /// What the run did with the answer.
    pub outcome: Option<String>,
    /// Provider and model that answered.
    pub kind: AgentKind,
    pub model: String,
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

impl AdvisorCall {
    /// Duration so far (running) or final duration.
    pub fn elapsed(&self, now: Instant) -> Option<Duration> {
        match self.state {
            SubtaskState::Running => Some(now.saturating_duration_since(self.started_at)),
            _ => self.duration,
        }
    }
}

/// Prefix of advisor node ids on the graph and in the selection.
pub const ADVISOR_NODE_PREFIX: &str = "advisor:";

/// Graph/selection id of advisor call `call`.
pub fn advisor_node_id(call: usize) -> String {
    format!("{ADVISOR_NODE_PREFIX}{call}")
}

/// Call index of an advisor node id.
pub fn advisor_call_index(id: &str) -> Option<usize> {
    id.strip_prefix(ADVISOR_NODE_PREFIX)?.parse().ok()
}

/// Runs kept on disk.
pub const HISTORY_KEEP: usize = 100;

/// State of one Flow, from planning to the saved result.
pub struct FlowRunner {
    pub task: String,
    pub phase: Phase,
    pub plan: Option<Plan>,
    pub runs: Vec<SubtaskRun>,
    pub summary: Option<String>,
    pub cfg: Option<RunnerConfig>,
    pub started_at: Option<Instant>,
    pub finished_at: Option<Instant>,
    /// Persisted past runs, newest first.
    pub history: Vec<OrchestratorRunRecord>,
    /// Activity Insights; the default records nothing.
    pub activity: ActivityHandle,
    /// Id of the past run open in read-only mode.
    pub viewing: Option<String>,
    /// Where finished runs are written.
    pub history_dir: PathBuf,
    view_models: HashMap<String, String>,
    view_providers: HashMap<String, String>,
    view_provider: String,
    started_rfc: String,
    stopped: bool,
    run_id: String,
    generation: u64,
    queue: Queue,
    cancel: Arc<AtomicBool>,
    /// Latest attempt per subtask; events from older attempts are ignored.
    attempts: HashMap<String, u64>,
    /// Cancel flag of each subtask's latest attempt.
    node_cancels: HashMap<String, Arc<AtomicBool>>,
    /// How many times each subtask was started in this run.
    starts: HashMap<String, u64>,
    /// ADVISOR mode: calls made in this run, in order.
    pub advisor_calls: Vec<AdvisorCall>,
    /// Tokens and cost per role in this run.
    pub usage: HashMap<Role, Usage>,
    /// Tokens and cost per graph node (subtask or advisor call).
    pub node_usage: HashMap<String, Usage>,
    /// Call limit of the ADVISOR run opened from history.
    view_advisor_limit: Option<u32>,
    budget: AdvisorBudget,
    /// Executor failures per subtask (ADVISOR mode).
    failures: HashMap<String, u32>,
    /// Advisor guidance per subtask, added to its next prompt.
    advice: HashMap<String, String>,
    /// Plan waiting for the advisor's review.
    pending_plan: Option<Plan>,
    /// The advisor is writing the final result.
    consolidating: bool,
    /// SQUAD mode: times each node was reopened by a review.
    review_rounds: HashMap<String, u8>,
    /// SQUAD mode: review findings per node, added to its next prompt.
    feedback: HashMap<String, Vec<(String, NodeOutcome)>>,
    /// SQUAD mode: reviewed nodes with a verdict still to be acted on.
    unsettled: HashSet<String>,
    /// Node attempts started, for the budget.
    dispatched: usize,
    /// Why the budget stopped the run from starting more nodes.
    budget_notice: Option<String>,
}

impl Default for FlowRunner {
    fn default() -> Self {
        Self::new(history_dir())
    }
}

impl FlowRunner {
    /// Idle runner that saves finished runs in `history_dir`.
    pub fn new(history_dir: PathBuf) -> Self {
        Self {
            task: String::new(),
            phase: Phase::Idle,
            plan: None,
            runs: Vec::new(),
            summary: None,
            cfg: None,
            started_at: None,
            finished_at: None,
            history: Vec::new(),
            activity: ActivityHandle::default(),
            viewing: None,
            history_dir,
            view_models: HashMap::new(),
            view_providers: HashMap::new(),
            view_provider: String::new(),
            started_rfc: String::new(),
            stopped: false,
            run_id: String::new(),
            generation: 0,
            queue: Arc::new(Mutex::new(Vec::new())),
            cancel: Arc::new(AtomicBool::new(false)),
            attempts: HashMap::new(),
            node_cancels: HashMap::new(),
            starts: HashMap::new(),
            advisor_calls: Vec::new(),
            usage: HashMap::new(),
            node_usage: HashMap::new(),
            view_advisor_limit: None,
            budget: AdvisorBudget::new(0),
            failures: HashMap::new(),
            advice: HashMap::new(),
            pending_plan: None,
            consolidating: false,
            review_rounds: HashMap::new(),
            feedback: HashMap::new(),
            unsettled: HashSet::new(),
            dispatched: 0,
            budget_notice: None,
        }
    }

    /// Id of the current run; names its worktrees and its history file.
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// The run on screen as clients see it; `None` when idle or with a past run open.
    pub fn flow_summary(&self) -> Option<FlowRunSummary> {
        if self.is_viewing() {
            return None;
        }
        let status = match &self.phase {
            Phase::Idle => return None,
            Phase::Planning => Some(FlowRunStatus::Planning),
            Phase::Review => Some(FlowRunStatus::Review),
            Phase::Running => Some(FlowRunStatus::Running),
            // The steps tell how it ended.
            Phase::Finished | Phase::Stopped | Phase::Error(_) => None,
        };
        // A finished run is in the history, with the time it finished.
        let stored = self.history.iter().find(|r| r.id == self.run_id);
        let summary = match stored.filter(|_| status.is_none()) {
            Some(record) => record.into(),
            None => match self.to_record() {
                Some(record) => FlowRunSummary {
                    // Written just now: it would make every view different.
                    finished_at_ms: None,
                    ..(&record).into()
                },
                None => {
                    let provider = self.cfg.as_ref().map_or("", |cfg| cfg.kind.id());
                    let run = FlowRunSummary::without_plan(
                        &self.run_id,
                        &self.task,
                        provider,
                        &self.started_rfc,
                    );
                    match self.phase {
                        Phase::Stopped => run.at(FlowRunStatus::Stopped),
                        _ => run,
                    }
                }
            },
        };
        Some(match (&self.phase, status) {
            (Phase::Error(error), _) => summary.failed(error),
            (_, Some(status)) => summary.at(status),
            _ => summary,
        })
    }

    pub fn is_active(&self) -> bool {
        matches!(self.phase, Phase::Planning | Phase::Review | Phase::Running)
    }

    /// Adds the persisted runs read at startup. A run finished meanwhile is already listed and
    /// newer than its file, so it stays.
    pub fn merge_history(&mut self, loaded: Vec<OrchestratorRunRecord>) {
        for run in loaded {
            if !self.history.iter().any(|r| r.id == run.id) {
                self.history.push(run);
            }
        }
    }

    /// Read-only view of a past run?
    pub fn is_viewing(&self) -> bool {
        self.viewing.is_some()
    }

    /// Model label shown for a subtask (live config or stored record).
    pub fn model_label(&self, id: &str, tier: TaskTier) -> String {
        if let Some(m) = self.view_models.get(id) {
            return m.clone();
        }
        self.cfg
            .as_ref()
            .map_or_else(String::new, |c| c.model_label(id, tier))
    }

    /// Provider display name of a subtask (live config or stored record).
    pub fn subtask_provider_name(&self, id: &str, tier: TaskTier) -> String {
        if let Some(p) = self.view_providers.get(id) {
            return p.clone();
        }
        match &self.cfg {
            Some(c) => c.resolve_model(id, tier).0.display_name().to_string(),
            None => self.view_provider.clone(),
        }
    }

    /// MANUAL override (provider/model) for a subtask; only before executing.
    pub fn set_override(&mut self, id: &str, entry: ManualEntry) {
        if self.phase != Phase::Review {
            return;
        }
        if let Some(m) = self.cfg.as_mut().and_then(|c| c.manual.as_mut()) {
            m.overrides.insert(id.to_string(), entry);
        }
    }

    pub fn clear_override(&mut self, id: &str) {
        if self.phase != Phase::Review {
            return;
        }
        if let Some(m) = self.cfg.as_mut().and_then(|c| c.manual.as_mut()) {
            m.overrides.remove(id);
        }
    }

    /// Leave the review step and dispatch the plan.
    pub fn confirm_run(&mut self) {
        if self.phase != Phase::Review {
            return;
        }
        let now = Instant::now();
        self.phase = Phase::Running;
        self.started_at = Some(now);
        self.dispatch(now);
    }

    /// Drop a plan that was never executed.
    fn discard_review(&mut self) {
        self.new_generation();
        self.plan = None;
        self.runs.clear();
        self.set_summary(None);
        self.phase = Phase::Idle;
        self.started_at = None;
        self.finished_at = None;
        self.task.clear();
    }

    /// Id of the run highlighted in the sidebar.
    pub fn current_run_id(&self) -> Option<&str> {
        if let Some(v) = &self.viewing {
            return Some(v);
        }
        matches!(self.phase, Phase::Finished | Phase::Stopped).then_some(self.run_id.as_str())
    }

    /// Back to the planning state ("Nova").
    pub fn reset(&mut self) {
        if self.is_active() {
            return;
        }
        self.new_generation();
        self.viewing = None;
        self.view_models.clear();
        self.view_providers.clear();
        self.view_provider.clear();
        self.task.clear();
        self.plan = None;
        self.runs.clear();
        self.set_summary(None);
        self.phase = Phase::Idle;
        self.started_at = None;
        self.finished_at = None;
        self.stopped = false;
    }

    /// Open a stored run read-only: rebuilds graph, inspector and summary
    /// without dispatching any process.
    pub fn open_record(&mut self, rec: &OrchestratorRunRecord, now: Instant) {
        if self.is_active() || rec.subtasks.is_empty() {
            return;
        }
        self.new_generation();
        self.view_models = rec
            .subtasks
            .iter()
            .map(|s| (s.id.clone(), s.model.clone()))
            .collect();
        self.view_providers = rec
            .subtasks
            .iter()
            .filter_map(|s| {
                let kind = AgentKind::from_id(s.provider.as_deref()?)?;
                Some((s.id.clone(), kind.display_name().to_string()))
            })
            .collect();
        self.view_provider = orbit_core::orchestrator_providers(&[])
            .iter()
            .find(|p| p.id == rec.provider)
            .map_or_else(|| rec.provider.clone(), |p| p.name.clone());
        let plan = Plan {
            subtasks: rec
                .subtasks
                .iter()
                .map(|s| PlanSubtask {
                    id: s.id.clone(),
                    title: s.title.clone(),
                    prompt: String::new(),
                    tier: s.tier,
                    reason: s.reason.clone(),
                    depends_on: s.depends_on.clone(),
                    changes_code: s.changes_code,
                    role: s.role,
                    agent: None,
                    reviews: s.reviews.clone(),
                })
                .collect(),
        };
        let total = Duration::from_millis(rec.total_duration_ms().unwrap_or(0));
        let run_start = now.checked_sub(total).unwrap_or(now);
        self.runs = plan
            .subtasks
            .iter()
            .zip(&rec.subtasks)
            .map(|(t, s)| {
                let mut r = SubtaskRun::from_subtask(t);
                r.state = s.state;
                r.output_tail = s.output_tail.clone().unwrap_or_default();
                r.outcome = s.outcome.clone();
                r.duration = s.duration_ms.map(Duration::from_millis);
                if let (Some(off), Some(_)) = (s.start_ms, s.duration_ms) {
                    r.started_at = Some(run_start + Duration::from_millis(off));
                }
                r
            })
            .collect();
        self.review_rounds = rec
            .subtasks
            .iter()
            .filter(|s| s.review_rounds > 0)
            .map(|s| (s.id.clone(), s.review_rounds))
            .collect();
        self.plan = Some(plan);
        self.task = rec.task.clone();
        self.set_summary(rec.summary.clone());
        self.cfg = None;
        self.stopped = rec.stopped;
        self.phase = if rec.stopped {
            Phase::Stopped
        } else {
            Phase::Finished
        };
        self.finished_at = Some(now);
        self.started_at = Some(run_start);
        self.viewing = Some(rec.id.clone());
        if let Some(a) = &rec.advisor {
            self.restore_advisor(rec, a, run_start);
        }
    }

    /// Rebuild the ADVISOR part (nodes, consumption) of a stored run.
    fn restore_advisor(
        &mut self,
        rec: &OrchestratorRunRecord,
        a: &AdvisorRunRecord,
        base: Instant,
    ) {
        self.view_advisor_limit = Some(a.limit);
        self.budget = AdvisorBudget {
            limit: a.limit,
            used: u32::try_from(a.calls.len()).unwrap_or(u32::MAX),
        };
        self.usage = HashMap::from([
            (Role::Executor, a.executor_usage),
            (Role::Advisor, a.advisor_usage),
        ]);
        for s in &rec.subtasks {
            if let Some(u) = s.usage {
                self.node_usage.insert(s.id.clone(), u);
            }
        }
        self.advisor_calls = a
            .calls
            .iter()
            .enumerate()
            .map(|(i, c)| {
                if let Some(u) = c.usage {
                    self.node_usage.insert(advisor_node_id(i), u);
                }
                AdvisorCall {
                    point: c.point,
                    subtask: c.subtask.clone(),
                    state: c.state,
                    started_at: base + Duration::from_millis(c.start_ms.unwrap_or(0)),
                    duration: c.duration_ms.map(Duration::from_millis),
                    output_tail: c.output_tail.clone().unwrap_or_default(),
                    outcome: c.outcome.clone(),
                    kind: AgentKind::from_id(&c.provider).unwrap_or(AgentKind::Claude),
                    model: c.model.clone(),
                }
            })
            .collect();
    }

    /// Snapshot of the current run for persistence.
    pub fn to_record(&self) -> Option<OrchestratorRunRecord> {
        let plan = self.plan.as_ref()?;
        let cfg = self.cfg.as_ref()?;
        let subtasks = plan
            .subtasks
            .iter()
            .map(|t| {
                let run = self.runs.iter().find(|r| r.id == t.id);
                SubtaskRecord {
                    id: t.id.clone(),
                    title: run.map_or_else(|| t.title.clone(), |r| r.title.clone()),
                    tier: t.tier,
                    model: cfg.model_label(&t.id, t.tier),
                    provider: (cfg.manual.is_some() || cfg.squad.is_some())
                        .then(|| cfg.resolve_model(&t.id, t.tier).0.id().to_string()),
                    changes_code: t.changes_code,
                    state: run.map_or(SubtaskState::Pending, |r| r.state),
                    output_tail: run.map(|r| r.output_tail.clone()).filter(|o| !o.is_empty()),
                    duration_ms: run
                        .and_then(|r| r.duration)
                        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX)),
                    start_ms: run.and_then(|r| r.started_at).and_then(|st| {
                        let base = self.started_at?;
                        let d = st.saturating_duration_since(base);
                        Some(u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
                    }),
                    depends_on: t.depends_on.clone(),
                    reason: t.reason.clone(),
                    usage: Some(self.usage_of(&t.id))
                        .filter(|u| self.is_advisor() && !u.is_empty()),
                    outcome: run.and_then(|r| r.outcome.clone()),
                    role: t.role,
                    reviews: t.reviews.clone(),
                    review_rounds: self.review_rounds.get(&t.id).copied().unwrap_or(0),
                }
            })
            .collect();
        let advisor = cfg.advisor.as_ref().map(|a| AdvisorRunRecord {
            limit: a.settings.call_limit(),
            calls: self
                .advisor_calls
                .iter()
                .enumerate()
                .map(|(i, c)| AdvisorCallRecord {
                    point: c.point,
                    subtask: c.subtask.clone(),
                    state: c.state,
                    provider: c.kind.id().to_string(),
                    model: c.model.clone(),
                    start_ms: self
                        .started_at
                        .map(|base| millis(c.started_at.saturating_duration_since(base))),
                    duration_ms: c.duration.map(millis),
                    output_tail: Some(c.output_tail.clone()).filter(|o| !o.is_empty()),
                    outcome: c.outcome.clone(),
                    usage: Some(self.usage_of(&advisor_node_id(i))).filter(|u| !u.is_empty()),
                })
                .collect(),
            executor_usage: self.usage_for(Role::Executor),
            advisor_usage: self.usage_for(Role::Advisor),
        });
        Some(OrchestratorRunRecord {
            id: self.run_id.clone(),
            task: self.task.clone(),
            provider: cfg.kind.id().to_string(),
            started_at: self.started_rfc.clone(),
            finished_at: Some(chrono::Local::now().to_rfc3339()),
            summary: self.summary.clone(),
            subtasks,
            stopped: self.stopped,
            advisor,
        })
    }

    /// Persist the finished run (background thread) and list it in the sidebar.
    fn finalize(&mut self) {
        let Some(rec) = self.to_record() else {
            return;
        };
        self.history.retain(|r| r.id != rec.id);
        self.history.insert(0, rec.clone());
        self.history.truncate(HISTORY_KEEP);
        let dir = self.history_dir.clone();
        std::thread::spawn(move || {
            if save_run_in(&dir, &rec).is_ok() {
                prune_runs_in(&dir, HISTORY_KEEP);
            }
        });
    }

    fn new_generation(&mut self) {
        self.cancel_all_nodes();
        self.attempts.clear();
        self.starts.clear();
        self.advisor_calls.clear();
        self.usage.clear();
        self.failures.clear();
        self.advice.clear();
        self.pending_plan = None;
        self.consolidating = false;
        self.review_rounds.clear();
        self.feedback.clear();
        self.unsettled.clear();
        self.dispatched = 0;
        self.budget_notice = None;
        self.node_usage.clear();
        self.view_advisor_limit = None;
        self.reset_budget();
        self.cancel.store(true, Ordering::SeqCst);
        self.cancel = Arc::new(AtomicBool::new(false));
        self.generation += 1;
        self.run_id = format!(
            "{}-{}",
            chrono::Local::now().format("%Y%m%d-%H%M%S"),
            self.generation
        );
    }

    /// Start planning + execution for `task` in the background.
    pub fn start(&mut self, cfg: RunnerConfig, task: String, providers: Vec<OrchestratorProvider>) {
        let planner_task = task.clone();
        self.start_with_context(cfg, task, planner_task, providers);
    }

    /// Like `start`, but the planner gets `planner_task` (request + context) while the screen
    /// and the summary only show `task`.
    pub fn start_with_context(
        &mut self,
        cfg: RunnerConfig,
        task: String,
        planner_task: String,
        providers: Vec<OrchestratorProvider>,
    ) {
        self.new_generation();
        self.viewing = None;
        self.view_models.clear();
        self.view_providers.clear();
        self.view_provider.clear();
        self.stopped = false;
        self.started_rfc = chrono::Local::now().to_rfc3339();
        self.task = task.clone();
        self.plan = None;
        self.runs.clear();
        self.set_summary(None);
        self.phase = Phase::Planning;
        self.started_at = Some(Instant::now());
        self.finished_at = None;
        self.cfg = Some(cfg.clone());
        self.reset_budget();
        spawn_planner(
            cfg,
            planner_task,
            providers,
            self.generation,
            self.queue.clone(),
            self.cancel.clone(),
        );
    }

    /// Run the current plan again from scratch.
    pub fn rerun(&mut self) {
        let (Some(plan), Some(_)) = (self.plan.clone(), self.cfg.clone()) else {
            return;
        };
        self.new_generation();
        self.stopped = false;
        self.started_rfc = chrono::Local::now().to_rfc3339();
        self.runs = initial_runs(&plan);
        self.set_summary(None);
        self.phase = Phase::Running;
        self.started_at = Some(Instant::now());
        self.finished_at = None;
        self.dispatch(Instant::now());
    }

    /// Abort everything in flight: running subtasks become Failed, pending
    /// ones Skipped; late events from killed processes are ignored.
    pub fn stop(&mut self) {
        if !self.is_active() {
            return;
        }
        if self.phase == Phase::Review {
            self.discard_review();
            return;
        }
        self.cancel.store(true, Ordering::SeqCst);
        self.cancel_all_nodes();
        self.generation += 1;
        let now = Instant::now();
        for r in &mut self.runs {
            match r.state {
                SubtaskState::Running => {
                    r.finish(None, now);
                    r.push_output(tr("interrupted by the user"), OUTPUT_TAIL_LINES);
                }
                SubtaskState::Pending => r.state = SubtaskState::Skipped,
                _ => {}
            }
        }
        for c in &mut self.advisor_calls {
            if c.state == SubtaskState::Running {
                c.state = SubtaskState::Failed;
                c.duration = Some(now.saturating_duration_since(c.started_at));
                c.outcome = Some(tr("Interrupted by the user.").to_string());
            }
        }
        self.pending_plan = None;
        self.consolidating = false;
        self.phase = Phase::Stopped;
        self.stopped = true;
        self.finished_at = Some(now);
        if !self.runs.is_empty() {
            let md = self.summary_markdown(None);
            self.set_summary(Some(md));
            self.finalize();
        }
    }

    fn reset_budget(&mut self) {
        self.budget = AdvisorBudget::new(
            self.cfg
                .as_ref()
                .and_then(|c| c.advisor.as_ref())
                .map_or(0, |a| a.settings.call_limit()),
        );
    }

    /// True when the live run is in ADVISOR mode.
    pub fn is_advisor(&self) -> bool {
        self.cfg.as_ref().is_some_and(|c| c.advisor.is_some()) || self.view_advisor_limit.is_some()
    }

    /// Advisor call shown by a graph node id.
    pub fn advisor_call(&self, id: &str) -> Option<&AdvisorCall> {
        self.advisor_calls.get(advisor_call_index(id)?)
    }

    /// Tokens and cost of one graph node.
    pub fn usage_of(&self, id: &str) -> Usage {
        self.node_usage.get(id).copied().unwrap_or_default()
    }

    /// The advisor is reviewing the planner's plan.
    pub fn advisor_reviewing_plan(&self) -> bool {
        self.pending_plan.is_some()
    }

    /// Advisor calls used and allowed in this run.
    pub fn advisor_budget(&self) -> (u32, u32) {
        (self.budget.used, self.budget.limit)
    }

    /// Tokens and cost spent by `role` in this run.
    pub fn usage_for(&self, role: Role) -> Usage {
        self.usage.get(&role).copied().unwrap_or_default()
    }

    /// Start an advisor call; its answer arrives as [`OrchEvent::Advised`].
    fn call_advisor(
        &mut self,
        point: AdvisorPoint,
        subtask: Option<String>,
        prompt: String,
        now: Instant,
    ) {
        let Some(cfg) = self.cfg.clone() else {
            return;
        };
        let call = self.advisor_calls.len();
        let (kind, model) = cfg
            .advisor_model()
            .unwrap_or_else(|| (cfg.kind, model_for(cfg.kind, TaskTier::Heavy)));
        self.advisor_calls.push(AdvisorCall {
            point,
            subtask,
            state: SubtaskState::Running,
            started_at: now,
            duration: None,
            output_tail: String::new(),
            outcome: None,
            kind,
            model: model.to_string(),
        });
        spawn_advisor(
            cfg,
            point,
            prompt,
            call,
            self.generation,
            self.queue.clone(),
            self.cancel.clone(),
        );
    }

    /// Take a plan (from the planner or the advisor's review) and get ready to
    /// run it. Returns true when execution should start now.
    fn accept_plan(&mut self, plan: Plan) -> bool {
        self.runs = initial_runs(&plan);
        if let Some(cfg) = self.cfg.as_mut() {
            let active = cfg.kind;
            if let Some(squad) = cfg.squad.as_mut() {
                squad.assignments = squad.policy.assign(&plan, active, &squad.available());
            }
        }
        self.plan = Some(plan);
        if self
            .cfg
            .as_ref()
            .is_some_and(|c| c.manual.is_some() || c.limits.require_approval)
        {
            self.phase = Phase::Review;
            false
        } else {
            self.phase = Phase::Running;
            true
        }
    }

    /// Summary of the run: the advisor's text first (when there is one), the
    /// table of subtasks and, in ADVISOR mode, tokens and cost per role.
    fn summary_markdown(&self, advisor_text: Option<&str>) -> String {
        let mut md = consolidate_results(&self.task, &self.runs, SUMMARY_TAIL_LINES);
        if let Some(text) = advisor_text.map(str::trim).filter(|t| !t.is_empty()) {
            md = format!("{text}\n\n---\n\n{md}");
        }
        if let Some(reason) = &self.budget_notice {
            md.push_str(&format!(
                "\n\n**Budget:** {reason}. No further steps were started."
            ));
        }
        if self.is_advisor() {
            let (used, limit) = self.advisor_budget();
            md.push_str(&format!(
                "\n\n**Usage by role** (advisor called {used} of {limit} times)\n\n\
                 | Role | Usage |\n|---|---|\n"
            ));
            for role in [Role::Executor, Role::Advisor] {
                let u = self.usage_for(role);
                let value = if u.is_empty() {
                    tr("no data").to_string()
                } else {
                    u.to_string()
                };
                md.push_str(&format!("| {} | {value} |\n", role.display_name()));
            }
        }
        md
    }

    fn finish_run(&mut self, now: Instant, advisor_text: Option<&str>) {
        self.phase = Phase::Finished;
        self.finished_at = Some(now);
        let md = self.summary_markdown(advisor_text);
        self.set_summary(Some(md));
        self.finalize();
    }

    /// Apply an advisor answer. Returns true when the schedule should advance.
    fn on_advised(&mut self, call: usize, result: Result<String, String>, now: Instant) -> bool {
        let Some(c) = self.advisor_calls.get_mut(call) else {
            return false;
        };
        if c.state != SubtaskState::Running {
            return false;
        }
        c.state = if result.is_ok() {
            SubtaskState::Done
        } else {
            SubtaskState::Failed
        };
        c.duration = Some(now.saturating_duration_since(c.started_at));
        if let Err(e) = &result {
            push_tail(&mut c.output_tail, e, OUTPUT_TAIL_LINES);
        }
        let point = c.point;
        let subtask = c.subtask.clone();
        let (outcome, advance) = match point {
            AdvisorPoint::Plan => {
                let Some(original) = self.pending_plan.take() else {
                    return false;
                };
                let (plan, used) = match &result {
                    Ok(text) => reviewed_plan(original, text),
                    Err(_) => (original, false),
                };
                let outcome = if used {
                    tr("Plan reviewed by the advisor.")
                } else {
                    tr("Kept the executor plan.")
                };
                (outcome.to_string(), self.accept_plan(plan))
            }
            AdvisorPoint::Failure => {
                let Some(id) = subtask else {
                    return false;
                };
                let Some(r) = self
                    .runs
                    .iter_mut()
                    .find(|r| r.id == id && r.state == SubtaskState::Running)
                else {
                    return false;
                };
                match result {
                    Ok(text) => {
                        r.state = SubtaskState::Pending;
                        r.push_output(tr("retrying with the advisor guidance"), OUTPUT_TAIL_LINES);
                        self.advice.insert(id, text);
                        (tr("Guidance sent to the executor.").to_string(), true)
                    }
                    Err(e) => {
                        r.state = SubtaskState::Failed;
                        r.push_output(&e, OUTPUT_TAIL_LINES);
                        (tr("Step ended without guidance.").to_string(), true)
                    }
                }
            }
            AdvisorPoint::Consolidate => {
                self.consolidating = false;
                if self.phase == Phase::Running && is_finished(&self.runs) {
                    self.finish_run(now, result.as_deref().ok());
                }
                let outcome = if result.is_ok() {
                    tr("Result consolidated by the advisor.")
                } else {
                    tr("Result consolidated without the advisor.")
                };
                (outcome.to_string(), false)
            }
        };
        if let Some(c) = self.advisor_calls.get_mut(call) {
            c.outcome = Some(outcome);
        }
        advance
    }

    fn cancel_all_nodes(&mut self) {
        for flag in self.node_cancels.values() {
            flag.store(true, Ordering::SeqCst);
        }
        self.node_cancels.clear();
    }

    fn is_current(&self, id: &str, attempt: u64) -> bool {
        self.attempts.get(id) == Some(&attempt)
    }

    /// True for the history entry of the run that is live again after a
    /// step rerun, so the sidebar lists it once.
    pub fn is_live_record(&self, id: &str) -> bool {
        self.is_active() && self.viewing.is_none() && self.run_id == id
    }

    /// Whether the inspector can offer "Stop step" for `id`.
    pub fn can_stop_node(&self, id: &str) -> bool {
        self.phase == Phase::Running
            && self
                .runs
                .iter()
                .any(|r| r.id == id && r.state == SubtaskState::Running)
    }

    /// End of the worktree path of each running subtask.
    pub fn running_worktrees(&self) -> Vec<PathBuf> {
        self.runs
            .iter()
            .filter(|run| run.state == SubtaskState::Running)
            .map(|run| worktree_plan(&self.run_id, &run.id, true, Path::new("r"), true).path)
            .collect()
    }

    /// Whether the inspector can offer "Rerun step" for `id`: a live
    /// run (not one reopened from history) whose subtask finished and whose
    /// dependencies all succeeded.
    pub fn can_rerun_node(&self, id: &str) -> bool {
        self.viewing.is_none()
            && self.cfg.is_some()
            && !self.consolidating
            && matches!(
                self.phase,
                Phase::Running | Phase::Finished | Phase::Stopped
            )
            // Resetting a step that the budget cannot start again would lose its result.
            && self.over_budget().is_none()
            && self
                .plan
                .as_ref()
                .is_some_and(|plan| can_rerun(plan, &self.runs, id))
    }

    /// Titles of the subtasks `id` depends on, in plan order.
    pub fn dependency_titles(&self, id: &str) -> Vec<String> {
        let Some(plan) = self.plan.as_ref() else {
            return Vec::new();
        };
        let Some(t) = plan.subtasks.iter().find(|t| t.id == id) else {
            return Vec::new();
        };
        t.depends_on
            .iter()
            .map(|d| {
                self.runs
                    .iter()
                    .find(|r| &r.id == d)
                    .map_or_else(|| d.clone(), |r| r.title.clone())
            })
            .collect()
    }

    /// How many times `id` was started in this run (reruns included).
    pub fn attempt_count(&self, id: &str) -> u64 {
        self.starts.get(id).copied().unwrap_or(0)
    }

    /// Why a skipped subtask cannot be rerun by itself, when that is the case.
    pub fn skipped_hint(&self, id: &str) -> Option<String> {
        let run = self.runs.iter().find(|r| r.id == id)?;
        // Over budget nothing can be rerun, so there is no step to point the user to.
        if run.state != SubtaskState::Skipped
            || self.can_rerun_node(id)
            || self.viewing.is_some()
            || self.over_budget().is_some()
        {
            return None;
        }
        let plan = self.plan.as_ref()?;
        let t = plan.subtasks.iter().find(|t| t.id == id)?;
        let blocker = t.depends_on.iter().find_map(|d| {
            self.runs
                .iter()
                .find(|r| &r.id == d && r.state != SubtaskState::Done)
        })?;
        Some(trf(
            "Skipped because \"{title}\" did not finish. Rerun that step to continue from here.",
            &[("title", &blocker.title)],
        ))
    }

    /// Stop one running subtask. It becomes Failed, the subtasks that depend
    /// on it are Skipped and the rest of the run goes on.
    pub fn stop_node(&mut self, id: &str) {
        if !self.can_stop_node(id) {
            return;
        }
        if let Some(flag) = self.node_cancels.remove(id) {
            flag.store(true, Ordering::SeqCst);
        }
        // Late output and the exit of the killed process belong to an old attempt.
        *self.attempts.entry(id.to_string()).or_insert(0) += 1;
        let now = Instant::now();
        if let Some(r) = self.runs.iter_mut().find(|r| r.id == id) {
            r.finish(None, now);
            r.push_output(tr("step interrupted by the user"), OUTPUT_TAIL_LINES);
        }
        self.dispatch(now);
    }

    /// Run one finished subtask again, plus the subtasks that were skipped
    /// because of it. A finished or stopped run becomes active again and is
    /// saved over the same history entry when it ends.
    pub fn rerun_node(&mut self, id: &str) {
        if !self.can_rerun_node(id) {
            return;
        }
        let Some(plan) = self.plan.clone() else {
            return;
        };
        let reset = reset_for_rerun(&plan, &mut self.runs, id);
        if reset.is_empty() {
            return;
        }
        if self.cfg.as_ref().is_some_and(|c| c.squad.is_some()) {
            // A review of the old version says nothing about the new one.
            for t in &plan.subtasks {
                if t.reviews.as_ref().is_some_and(|r| reset.contains(r)) && !reset.contains(&t.id) {
                    self.restart_node(t);
                }
            }
        }
        for r in &reset {
            self.failures.remove(r);
            self.advice.remove(r);
            self.review_rounds.remove(r);
            self.feedback.remove(r);
            self.unsettled.remove(r);
        }
        self.budget_notice = None;
        if self.phase == Phase::Stopped {
            // Stop cancelled the shared flag; calls from now on need a fresh one.
            self.cancel = Arc::new(AtomicBool::new(false));
        }
        if self.phase != Phase::Running {
            self.phase = Phase::Running;
            self.stopped = false;
            self.finished_at = None;
            self.set_summary(None);
        }
        self.dispatch(Instant::now());
    }

    /// Put a node back to Pending, cancelling the attempt that is running.
    fn restart_node(&mut self, t: &PlanSubtask) {
        let Some(r) = self.runs.iter_mut().find(|r| r.id == t.id) else {
            return;
        };
        if r.state == SubtaskState::Running {
            if let Some(flag) = self.node_cancels.remove(&t.id) {
                flag.store(true, Ordering::SeqCst);
            }
            // What it still reports belongs to an old attempt.
            *self.attempts.entry(t.id.clone()).or_insert(0) += 1;
        }
        *r = SubtaskRun::from_subtask(t);
    }

    /// Whether the step budget covers reopening `target`: what is still pending, `target`
    /// itself and everything already started on top of it.
    fn can_afford_rework(&self, plan: &Plan, target: &str) -> bool {
        let Some(squad) = self.cfg.as_ref().and_then(|c| c.squad.as_ref()) else {
            return true;
        };
        let needed = self
            .runs
            .iter()
            .filter(|r| match r.state {
                SubtaskState::Pending => true,
                SubtaskState::Skipped => false,
                _ => r.id == target || depends_on(plan, &r.id, target),
            })
            .count();
        squad.budget.fits_nodes(self.dispatched, needed)
    }

    fn set_summary(&mut self, md: Option<String>) {
        self.summary = md;
    }

    /// Tells Activity Insights about the commit of a finished node.
    fn record_node(&self, id: &str, outcome: Option<&NodeOutcome>) {
        let (Some(cfg), Some(outcome)) = (self.cfg.as_ref(), outcome) else {
            return;
        };
        if outcome.commit.is_none() {
            return;
        }
        self.activity.record(ActivityFact::FlowNode {
            run: self.run_id.clone(),
            node: id.to_string(),
            root: cfg.cwd.clone(),
            files: outcome.files.clone(),
        });
    }

    /// Why the next node may not start (SQUAD mode).
    fn over_budget(&self) -> Option<String> {
        let cfg = self.cfg.as_ref()?;
        let budget = cfg.squad.as_ref().map_or(cfg.limits.budget, |s| s.budget);
        let mut used = Usage::default();
        for usage in self.usage.values() {
            used.add(*usage);
        }
        budget.exceeded(FlowSpend {
            cost_micros: (used.cost_usd.unwrap_or(0.0) * 1_000_000.0).round() as u64,
            tokens: used.total_tokens(),
            nodes: self.dispatched,
        })
    }

    /// Skip what has not started. Running nodes finish normally.
    fn stop_dispatching(&mut self, reason: String) {
        let message = format!("Not started: {reason}.");
        for r in &mut self.runs {
            if r.state == SubtaskState::Pending {
                r.state = SubtaskState::Skipped;
                r.push_output(&message, OUTPUT_TAIL_LINES);
            }
        }
        self.budget_notice = Some(reason);
    }

    /// Why the budget stopped this run, if it did.
    pub fn budget_notice(&self) -> Option<&str> {
        self.budget_notice.as_deref()
    }

    /// Times a review reopened `id` in this run.
    pub fn review_rounds(&self, id: &str) -> u8 {
        self.review_rounds.get(id).copied().unwrap_or(0)
    }

    /// Remember that a reviewer answered; [`Self::settle_review`] acts on it.
    fn note_review(&mut self, reviewer: &str) {
        if !self.cfg.as_ref().is_some_and(|c| c.squad.is_some()) {
            return;
        }
        let target = self
            .plan
            .as_ref()
            .and_then(|p| p.subtasks.iter().find(|t| t.id == reviewer))
            .and_then(|t| t.reviews.clone());
        self.unsettled.extend(target);
    }

    /// Cross-review: once every reviewer of `target` ended, however it ended, reopen the node
    /// when one of them asked for changes and the policy still allows a round. Everything built
    /// on the old version runs again too.
    fn settle_review(&mut self, plan: &Plan, max_rounds: u8, target: &str) {
        let is_reviewer = |t: &PlanSubtask| t.reviews.as_deref() == Some(target);
        let mut findings = Vec::new();
        for reviewer in plan.subtasks.iter().filter(|t| is_reviewer(t)) {
            let Some(run) = self.runs.iter().find(|r| r.id == reviewer.id) else {
                continue;
            };
            if !run.state.is_terminal() {
                return;
            }
            if let Some(o) = &run.outcome {
                if o.verdict == Some(Verdict::ChangesRequested) {
                    findings.push((reviewer.id.clone(), o.clone()));
                }
            }
        }
        self.unsettled.remove(target);
        if findings.is_empty() {
            self.feedback.remove(target);
            return;
        }
        if self.review_rounds(target) >= max_rounds
            || self.over_budget().is_some()
            || !self.can_afford_rework(plan, target)
        {
            for (reviewer, _) in &findings {
                if let Some(r) = self.runs.iter_mut().find(|r| r.id == *reviewer) {
                    r.push_output(
                        "Changes are still requested, but no further review round is allowed.",
                        OUTPUT_TAIL_LINES,
                    );
                }
            }
            return;
        }
        if reset_for_rerun(plan, &mut self.runs, target).is_empty() {
            return;
        }
        for t in &plan.subtasks {
            if depends_on(plan, &t.id, target) {
                self.restart_node(t);
            }
        }
        *self.review_rounds.entry(target.to_string()).or_insert(0) += 1;
        self.feedback.insert(target.to_string(), findings);
    }

    /// Launch every ready subtask (respecting the parallelism cap).
    fn dispatch(&mut self, now: Instant) {
        let (Some(plan), Some(cfg)) = (self.plan.clone(), self.cfg.clone()) else {
            return;
        };
        mark_skips(&plan, &mut self.runs);
        if let Some(squad) = &cfg.squad {
            for t in &plan.subtasks {
                if self.unsettled.contains(&t.id) {
                    self.settle_review(&plan, squad.policy.max_review_rounds, &t.id);
                }
            }
            // A reopened reviewer may still depend on a step that failed.
            mark_skips(&plan, &mut self.runs);
        }
        let parallel = cfg.limits.max_parallel.unwrap_or(MAX_PARALLEL_SUBTASKS);
        let batch = if cfg.squad.is_some() {
            squad_ready_batch(&plan, &self.runs, parallel)
        } else {
            ready_batch(&plan, &self.runs, parallel)
        };
        for id in batch {
            if let Some(reason) = self.over_budget() {
                self.stop_dispatching(reason);
                break;
            }
            let Some(mut t) = plan.subtasks.iter().find(|t| t.id == id).cloned() else {
                continue;
            };
            if let Some(advice) = self.advice.get(&id) {
                t.prompt = with_advice(&t.prompt, advice);
            }
            if let Some(reviews) = self.feedback.get(&id) {
                t.prompt = with_review_feedback(&t.prompt, reviews);
            }
            self.dispatched += 1;
            if let Some(r) = self.runs.iter_mut().find(|r| r.id == id) {
                r.start(now);
            }
            let attempt = {
                let n = self.attempts.entry(id.clone()).or_insert(0);
                *n += 1;
                *n
            };
            *self.starts.entry(id.clone()).or_insert(0) += 1;
            let cancel = Arc::new(AtomicBool::new(false));
            self.node_cancels.insert(id.clone(), cancel.clone());
            let job = NodeJob {
                cfg: cfg.clone(),
                run_id: self.run_id.clone(),
                title: if t.title.trim().is_empty() {
                    t.id.clone()
                } else {
                    t.title.clone()
                },
                dependencies: dependency_outcomes(&plan, &self.runs, &id),
                commits: dependency_commits(&plan, &self.runs, &id),
                multi_node: plan.subtasks.len() > 1,
                generation: self.generation,
                attempt,
                node: t,
            };
            spawn_node(job, self.queue.clone(), cancel);
        }
        if is_finished(&self.runs) && !self.consolidating {
            if self.is_advisor() && self.budget.take() {
                // The advisor writes the final result; the run ends when it answers.
                self.consolidating = true;
                let results = consolidate_results(&self.task, &self.runs, SUMMARY_TAIL_LINES);
                let prompt = consolidate_prompt(&self.task, &results);
                self.call_advisor(AdvisorPoint::Consolidate, None, prompt, now);
            } else {
                self.finish_run(now, None);
            }
        }
    }

    /// Drain worker events and advance the schedule. Called on every tick
    /// while a run is active.
    pub fn poll(&mut self, now: Instant) {
        let events: Vec<OrchEvent> = match self.queue.lock() {
            Ok(mut q) => std::mem::take(&mut *q),
            Err(_) => return,
        };
        let mut advance = false;
        for ev in events {
            match ev {
                OrchEvent::Planned { generation, result } if generation == self.generation => {
                    match result {
                        Ok(plan) => {
                            if self.is_advisor() && self.budget.take() {
                                let prompt = plan_review_prompt(&self.task, &plan);
                                self.pending_plan = Some(plan);
                                self.call_advisor(AdvisorPoint::Plan, None, prompt, now);
                            } else {
                                advance |= self.accept_plan(plan);
                            }
                        }
                        Err(e) => {
                            self.phase = Phase::Error(e);
                            self.finished_at = Some(now);
                        }
                    }
                }
                OrchEvent::Output {
                    generation,
                    id,
                    attempt,
                    line,
                } if generation == self.generation && self.is_current(&id, attempt) => {
                    if let Some(r) = self.runs.iter_mut().find(|r| r.id == id) {
                        for l in line.lines() {
                            r.push_output(l, OUTPUT_TAIL_LINES);
                        }
                    }
                }
                OrchEvent::Exited {
                    generation,
                    id,
                    attempt,
                    end,
                } if generation == self.generation && self.is_current(&id, attempt) => {
                    advance = true;
                    let (code, outcome) = match end {
                        NodeEnd::Exited { code, outcome } => (code, outcome),
                        // Another attempt would hit the same wall, so neither a retry nor the
                        // advisor is used here.
                        NodeEnd::Failed(message) => {
                            if let Some(r) = self.runs.iter_mut().find(|r| r.id == id) {
                                r.finish(None, now);
                                r.push_output(&message, OUTPUT_TAIL_LINES);
                            }
                            continue;
                        }
                        NodeEnd::Attention { message, outcome } => {
                            if let Some(r) = self.runs.iter_mut().find(|r| r.id == id) {
                                r.needs_attention(now);
                                r.outcome = Some(outcome);
                                r.push_output(&message, OUTPUT_TAIL_LINES);
                            }
                            continue;
                        }
                    };
                    self.record_node(&id, outcome.as_ref());
                    let step = (self.is_advisor() && code != Some(0)).then(|| {
                        let n = self.failures.entry(id.clone()).or_insert(0);
                        *n += 1;
                        after_failure(*n, self.budget.remaining())
                    });
                    let mut ask = None;
                    if let Some(r) = self.runs.iter_mut().find(|r| r.id == id) {
                        r.finish(code, now);
                        r.outcome = outcome;
                        match step {
                            Some(FailureStep::Retry) => {
                                r.state = SubtaskState::Pending;
                                r.push_output(tr("retrying on the executor"), OUTPUT_TAIL_LINES);
                            }
                            Some(FailureStep::AskAdvisor) => {
                                // Held as running while the advisor answers.
                                r.state = SubtaskState::Running;
                                r.push_output(tr("asking the advisor"), OUTPUT_TAIL_LINES);
                                ask = Some(orbit_core::tail_lines(&r.output_tail, 40));
                            }
                            Some(FailureStep::GiveUp) | None => {}
                        }
                    }
                    self.note_review(&id);
                    if let Some(tail) = ask {
                        let sub = self
                            .plan
                            .as_ref()
                            .and_then(|p| p.subtasks.iter().find(|t| t.id == id).cloned());
                        if let (Some(sub), true) = (sub, self.budget.take()) {
                            let prompt = failure_prompt(&self.task, &sub, &tail);
                            self.call_advisor(AdvisorPoint::Failure, Some(id), prompt, now);
                        }
                    }
                }
                OrchEvent::Usage {
                    generation,
                    role,
                    node,
                    usage,
                } if generation == self.generation => {
                    if let (true, Some(cfg)) = (generation == self.generation, &self.cfg) {
                        self.activity.record(ActivityFact::FlowUsage {
                            run: self.run_id.clone(),
                            cwd: cfg.cwd.clone(),
                            tokens: usage.total_tokens(),
                            cost_micros: (usage.cost_usd.unwrap_or(0.0) * 1e6).round() as u64,
                        });
                    }
                    self.usage.entry(role).or_default().add(usage);
                    if let Some(node) = node {
                        self.node_usage.entry(node).or_default().add(usage);
                    }
                }
                OrchEvent::AdvisorOutput {
                    generation,
                    call,
                    line,
                } if generation == self.generation => {
                    if let Some(c) = self.advisor_calls.get_mut(call) {
                        for l in line.lines() {
                            push_tail(&mut c.output_tail, l, OUTPUT_TAIL_LINES);
                        }
                    }
                }
                OrchEvent::Advised {
                    generation,
                    call,
                    result,
                } if generation == self.generation => {
                    advance |= self.on_advised(call, result, now);
                }
                _ => {}
            }
        }
        if advance && self.phase == Phase::Running {
            self.dispatch(now);
        }
    }

    /// "3 de 5 etapas concluidas": only subtasks that finished successfully,
    /// matching the persisted history (`OrchestratorRunRecord::progress`).
    pub fn progress(&self) -> (usize, usize) {
        let done = self
            .runs
            .iter()
            .filter(|r| r.state == SubtaskState::Done)
            .count();
        (done, self.runs.len())
    }

    pub fn elapsed(&self, now: Instant) -> Option<Duration> {
        let start = self.started_at?;
        Some(
            self.finished_at
                .unwrap_or(now)
                .saturating_duration_since(start),
        )
    }

    pub fn subtask_tier(&self, id: &str) -> Option<TaskTier> {
        self.plan
            .as_ref()?
            .subtasks
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.tier)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(manual: bool) -> RunnerConfig {
        let cfg = RunnerConfig {
            kind: AgentKind::Claude,
            provider_name: "Claude Code".into(),
            program: PathBuf::from("/usr/bin/claude"),
            cwd: std::env::temp_dir(),
            fake_plan: None,
            fake_cmd: None,
            manual: None,
            advisor: None,
            squad: None,
            vault_context: None,
            vaults: VaultScope::default(),
            session_env: Vec::new(),
            worktree_setup: WorktreeSetup::default(),
            skip_permissions: false,
            limits: RunLimits::default(),
        };
        if !manual {
            return cfg;
        }
        let mut profile = ManualProfile::default_for(AgentKind::Claude);
        profile.set(TaskTier::Heavy, entry("codex", "gpt-5"));
        cfg.with_manual(profile, &providers())
    }

    fn entry(provider: &str, model: &str) -> ManualEntry {
        ManualEntry {
            provider: provider.into(),
            model: model.into(),
            effort: None,
        }
    }

    fn providers() -> Vec<OrchestratorProvider> {
        orbit_core::orchestrator_providers(&[
            orbit_core::DetectedAgent::new(AgentKind::Claude, Some("/usr/bin/claude".into())),
            orbit_core::DetectedAgent::new(AgentKind::Codex, Some("/opt/codex".into())),
        ])
    }

    fn node(changes_code: bool) -> PlanSubtask {
        PlanSubtask {
            id: "9".into(),
            title: "t".into(),
            prompt: "do it".into(),
            tier: TaskTier::Heavy,
            reason: String::new(),
            depends_on: Vec::new(),
            changes_code,
            ..PlanSubtask::default()
        }
    }

    fn args(c: &Command) -> Vec<String> {
        c.get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect()
    }

    #[test]
    fn manual_command_uses_override_provider_and_model() {
        // AUTO: tier default of the active provider.
        let c = config(false).subtask_command(&node(false), &[]);
        assert_eq!(c.get_program(), "/usr/bin/claude");
        assert!(args(&c).contains(&"opus".to_string()));

        // MANUAL: the profile sends Heavy to codex.
        let mut cfg = config(true);
        let c = cfg.subtask_command(&node(false), &[]);
        assert_eq!(c.get_program(), "/opt/codex");
        assert_eq!(args(&c)[..3], ["exec", "-m", "gpt-5"]);

        // An override beats the profile; an uninstalled provider is ignored.
        let mut choose = |e: ManualEntry| {
            let manual = cfg.manual.as_mut().unwrap();
            manual.overrides.insert("9".into(), e);
            cfg.subtask_command(&node(false), &[])
        };
        let c = choose(entry("claude", "sonnet"));
        assert_eq!(c.get_program(), "/usr/bin/claude");
        assert!(args(&c).contains(&"sonnet".to_string()));
        let c = choose(entry("agy", "gemini-omni-1.2-flash"));
        assert_eq!(c.get_program(), "/opt/codex");
    }

    #[test]
    fn only_code_nodes_get_edit_permission() {
        let mut cfg = config(false);
        let has = |cfg: &RunnerConfig, code: bool, flag: &str| {
            args(&cfg.subtask_command(&node(code), &[])).contains(&flag.to_string())
        };
        assert!(has(&cfg, true, "acceptEdits"));
        assert!(has(&cfg, false, "dontAsk"));
        cfg.skip_permissions = true;
        assert!(has(&cfg, true, "--dangerously-skip-permissions"));
        assert!(has(&cfg, false, "dontAsk"));
        assert!(!has(&cfg, false, "--dangerously-skip-permissions"));
    }

    #[test]
    fn advisor_commands_use_the_executor_and_advisor_models() {
        let settings = AdvisorSettings {
            executor: ManualEntry::new(
                AgentKind::Codex,
                &model_for(AgentKind::Codex, TaskTier::Light),
            ),
            advisor: ManualEntry::new(
                AgentKind::Claude,
                &model_for(AgentKind::Claude, TaskTier::Heavy),
            ),
            max_calls: 2,
        };
        let cfg = config(false).with_advisor(settings, &providers());
        // Every subtask runs on the executor, whatever its tier.
        let c = cfg.subtask_command(&node(false), &[]);
        assert_eq!(c.get_program(), "/opt/codex");
        assert!(args(&c).contains(&"gpt-5-mini".to_string()));
        assert_eq!(cfg.planner_model().0, AgentKind::Codex);
        let c = cfg.advisor_command(AdvisorPoint::Plan, "review");
        assert_eq!(c.get_program(), "/usr/bin/claude");
        assert!(args(&c).contains(&"opus".to_string()));
        assert!(args(&c).contains(&"dontAsk".to_string()));
    }

    #[test]
    fn vaults_reach_the_prompt_and_the_environment() {
        let vaults = vec![PathBuf::from("/v/a"), PathBuf::from("/v/b")];
        let plain = config(false);
        assert_eq!(plain.prompt_with_vaults("task", 100), "task");
        let scope = VaultScope {
            access: orbit_core::VaultAccess {
                vaults: vaults.clone(),
                folders: vec![PathBuf::from("/v/folder")],
                files: vec![PathBuf::from("/v/single.md")],
            },
            ..VaultScope::default()
        };
        let cfg = plain.with_vault_context(Some("## Notes\n- x".into()), scope);
        assert_eq!(cfg.prompt_with_vaults("task", 100), "task\n\n## Notes\n- x");

        let joined_vaults = std::env::join_paths(&vaults).unwrap();
        let assert_same_access = |cmd: &Command, label: &str| {
            let sent = args(cmd);
            let prompt = sent.iter().position(|a| a == "-p").map(|i| i + 1).unwrap();
            assert!(
                sent.iter().position(|a| a == "--add-dir").unwrap() < prompt,
                "{label}: vault flags must precede prompt"
            );
            assert!(
                !sent.contains(&"--append-system-prompt".to_string()),
                "{label}: headless run must not also set a system prompt"
            );
            assert!(
                cmd.get_envs()
                    .any(|(k, v)| k == "ORBIT_PROJECT_VAULTS"
                        && v == Some(joined_vaults.as_os_str())),
                "{label}: missing ORBIT_PROJECT_VAULTS"
            );
            assert!(
                cmd.get_envs()
                    .any(|(k, v)| k == "ORBIT_PROJECT_VAULT_FOLDERS"
                        && v == Some(std::ffi::OsStr::new("/v/folder"))),
                "{label}: missing ORBIT_PROJECT_VAULT_FOLDERS"
            );
            assert!(
                cmd.get_envs().any(|(k, v)| k == "ORBIT_PROJECT_VAULT_FILES"
                    && v == Some(std::ffi::OsStr::new("/v/single.md"))),
                "{label}: missing ORBIT_PROJECT_VAULT_FILES"
            );
        };

        // Planner, advisor, read-only node, and code/worktree node all receive the same access.
        let (p_kind, p_model) = cfg.planner_model();
        let planner = cfg.agent_command(
            p_kind,
            &p_model,
            &cfg.prompt_with_vaults("plan", 6000),
            HeadlessAccess::ReadOnly,
        );
        assert_same_access(&planner, "planner");

        let advisor = cfg.advisor_command(AdvisorPoint::Plan, "review");
        assert_same_access(&advisor, "advisor");

        let ro_node = cfg.subtask_command(&node(false), &[]);
        let sent = args(&ro_node);
        let prompt = sent.iter().position(|a| a == "-p").map(|i| i + 1).unwrap();
        assert!(sent[prompt].starts_with("do it\n\n## Notes\n- x"));
        assert_same_access(&ro_node, "read-only node");

        let code_node = cfg.subtask_command(&node(true), &[]);
        assert_same_access(&code_node, "worktree/code node");
    }

    #[test]
    fn long_answers_keep_their_end() {
        let mut answer = String::new();
        let line = "é".repeat(1000);
        for i in 0..1000 {
            push_answer(&mut answer, &format!("{line}{i}"));
        }
        assert!(answer.len() <= ANSWER_BYTES);
        assert!(answer.ends_with("999\n"));
    }
}
