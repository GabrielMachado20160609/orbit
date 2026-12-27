//! AUTO orchestrator engine (process side) and graph canvas.
//!
//! The pure scheduling logic lives in `orbit_core::orchestrator_run`; this
//! module owns the worker threads and child processes. Workers never touch
//! UI state: they push [`OrchEvent`]s into a shared queue that the app drains
//! on a short timer tick while a run is active, so the event loop is never
//! blocked.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iced::widget::canvas::{self, Frame, Geometry, LineDash, Path as CanvasPath, Stroke};
use iced::widget::text_editor;
use iced::{
    alignment, mouse, Color, Font, Pixels, Point, Rectangle, Renderer, Size, Theme, Vector,
};
use orbit_core::orchestrator_advisor::{
    advisor_graph, after_failure, consolidate_prompt, failure_prompt, parse_usage_line,
    plan_review_prompt, reviewed_plan, with_advice, AdvisorBudget, AdvisorPoint, AdvisorSettings,
    FailureStep, Role, Usage,
};
use orbit_core::orchestrator_history::{
    history_dir, prune_runs_in, save_run_in, AdvisorCallRecord, AdvisorRunRecord,
    OrchestratorRunRecord, SubtaskRecord,
};
use orbit_core::worktree_setup::{self, WorktreeSetup};
use orbit_core::{
    can_rerun, consolidate_results, display_output_line, format_duration, headless_command,
    headless_result_text, initial_runs, is_finished, mark_skips, model_for, parse_plan,
    planning_prompt, ready_batch, reset_for_rerun, resolve_subtask_model, worktree_plan, AgentKind,
    ManualEntry, ManualProfile, ModelChoice, OrchestratorMode, OrchestratorProvider, Plan,
    PlanSubtask, SubtaskRun, SubtaskState, TaskTier, MAX_PARALLEL_SUBTASKS, OUTPUT_TAIL_LINES,
};

use crate::i18n::{tr, trf};
use crate::theme::ThemeTokens;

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

/// Limite do comando de preparo de uma worktree.
const SETUP_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Lines of output kept for the summary per subtask.
const SUMMARY_TAIL_LINES: usize = 12;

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
        code: Option<i32>,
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
    /// Reference notes from the vaults mapped to the project (opt-in), appended to prompts.
    pub vault_context: Option<String>,
    /// Vaults mapped to the project; exported as `ORBIT_PROJECT_VAULTS`.
    pub linked_vaults: Vec<PathBuf>,
    /// Variáveis do perfil de ambiente do projeto.
    pub session_env: Vec<(String, String)>,
    /// O que copiar e rodar em cada worktree nova.
    pub worktree_setup: WorktreeSetup,
}

/// ADVISOR-mode selection carried by a run.
#[derive(Debug, Clone)]
pub struct AdvisorSetup {
    pub settings: AdvisorSettings,
    /// Usable providers and the program that runs each.
    pub programs: HashMap<AgentKind, PathBuf>,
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
    /// Attach the project's reference-vault context and the vault paths.
    pub fn with_vault_context(mut self, context: Option<String>, vaults: Vec<PathBuf>) -> Self {
        self.vault_context = context;
        self.linked_vaults = vaults;
        self
    }

    /// Prompt with the vault context appended (`max_chars` of context).
    fn prompt_with_vaults(&self, prompt: &str, max_chars: usize) -> String {
        orbit_core::with_vault_context(prompt, self.vault_context.as_deref(), max_chars)
    }

    /// Export `ORBIT_PROJECT_VAULTS` (OS path list) to a spawned process.
    fn apply_vault_env(&self, cmd: &mut Command) {
        // Perfil de ambiente do projeto (Configurações > Agentes), ex.: Microsoft Foundry.
        cmd.envs(self.session_env.iter().map(|(k, v)| (k, v)));
        if self.linked_vaults.is_empty() {
            return;
        }
        if let Ok(joined) = std::env::join_paths(&self.linked_vaults) {
            cmd.env("ORBIT_PROJECT_VAULTS", joined);
        }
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
                vault_context: None,
                linked_vaults: Vec::new(),
                session_env: Vec::new(),
                worktree_setup: WorktreeSetup::default(),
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
                vault_context: None,
                linked_vaults: Vec::new(),
                session_env: Vec::new(),
                worktree_setup: WorktreeSetup::default(),
            }),
        }
    }

    fn is_fake(&self) -> bool {
        self.fake_plan.is_some() || self.fake_cmd.is_some()
    }

    /// Provider and model of a subtask: AUTO tier default, or in MANUAL the
    /// override / profile entry.
    pub fn resolve_model(&self, id: &str, tier: TaskTier) -> (AgentKind, ModelChoice) {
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
                .unwrap_or_else(|| "printf 'conselho: %s\\n' \"$ORBIT_ADVISOR_POINT\"".to_string());
            let mut c = Command::new("sh");
            c.arg("-c")
                .arg(script)
                .env("ORBIT_ADVISOR_POINT", point.id())
                .env("ORBIT_ADVISOR_PROMPT", prompt);
            self.apply_vault_env(&mut c);
            return c;
        }
        let (kind, model) = self
            .advisor_model()
            .unwrap_or_else(|| (self.kind, model_for(self.kind, TaskTier::Heavy)));
        let prompt = self.prompt_with_vaults(prompt, 3000);
        let (_, args) = headless_command(kind, &model, &prompt);
        let (program, args) = orbit_pty::direct_program(&self.program_for(kind), args);
        let mut c = Command::new(program);
        c.args(args);
        self.apply_vault_env(&mut c);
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

    fn subtask_command(&self, t: &PlanSubtask) -> Command {
        if self.is_fake() {
            let script = self
                .fake_cmd
                .clone()
                .unwrap_or_else(|| "printf 'simulado: %s\\n' \"$ORBIT_SUBTASK_ID\"".to_string());
            let mut c = Command::new("sh");
            c.arg("-c").arg(script);
            c.env("ORBIT_SUBTASK_ID", &t.id)
                .env("ORBIT_SUBTASK_TIER", t.tier.id())
                .env("ORBIT_SUBTASK_PROMPT", &t.prompt);
            self.apply_vault_env(&mut c);
            c
        } else {
            let (kind, model) = self.resolve_model(&t.id, t.tier);
            let prompt = self.prompt_with_vaults(&t.prompt, 2000);
            let (_, args) = headless_command(kind, &model, &prompt);
            let (program, args) = orbit_pty::direct_program(&self.program_for(kind), args);
            let mut c = Command::new(program);
            c.args(args);
            self.apply_vault_env(&mut c);
            c
        }
    }
}

type Queue = Arc<Mutex<Vec<OrchEvent>>>;

fn push(queue: &Queue, ev: OrchEvent) {
    if let Ok(mut q) = queue.lock() {
        q.push(ev);
    }
}

/// Kill a child and, on Unix, its whole process group.
fn kill_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-KILL", "--", &format!("-{}", child.id())])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn spawn_reader<R: Read + Send + 'static>(
    stream: R,
    is_err: bool,
    on_line: Arc<dyn Fn(bool, String) + Send + Sync>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let reader = BufReader::new(stream);
        for line in reader.lines() {
            match line {
                Ok(l) => on_line(is_err, l),
                Err(_) => break,
            }
        }
    })
}

/// Run a command to completion with captured stdout/stderr, a timeout and a
/// cancel flag. Returns the exit code (`None` when killed or not started).
pub fn run_process(
    mut cmd: Command,
    cwd: &Path,
    timeout: Duration,
    cancel: &AtomicBool,
    on_line: Arc<dyn Fn(bool, String) + Send + Sync>,
) -> Option<i32> {
    cmd.current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            on_line(
                true,
                trf("erro ao iniciar o processo: {err}", &[("err", &e)]),
            );
            return None;
        }
    };
    let mut readers = Vec::new();
    if let Some(out) = child.stdout.take() {
        readers.push(spawn_reader(out, false, on_line.clone()));
    }
    if let Some(err) = child.stderr.take() {
        readers.push(spawn_reader(err, true, on_line.clone()));
    }
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                for r in readers {
                    let _ = r.join();
                }
                return status.code();
            }
            Ok(None) => {}
            Err(e) => {
                on_line(
                    true,
                    trf("erro aguardando o processo: {err}", &[("err", &e)]),
                );
                kill_tree(&mut child);
                return None;
            }
        }
        if cancel.load(Ordering::SeqCst) {
            kill_tree(&mut child);
            on_line(true, tr("interrompido").to_string());
            return None;
        }
        if started.elapsed() > timeout {
            kill_tree(&mut child);
            on_line(
                true,
                trf(
                    "tempo esgotado ({minutes} min)",
                    &[("minutes", &(timeout.as_secs() / 60))],
                ),
            );
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn git_toplevel(cwd: &Path) -> Option<PathBuf> {
    let out = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty()).then(|| PathBuf::from(s))
}

/// Pick the working directory for a subtask, creating a git worktree when
/// the plan says so. Falls back to `cwd` (with a notice) on any failure.
fn prepare_cwd(
    cfg: &RunnerConfig,
    run_id: &str,
    t: &PlanSubtask,
    cancel: &AtomicBool,
    on_line: &Arc<dyn Fn(bool, String) + Send + Sync>,
) -> PathBuf {
    let notice = |text: String| on_line(true, text);
    if !t.changes_code {
        return cfg.cwd.clone();
    }
    let top = git_toplevel(&cfg.cwd);
    let root = top.clone().unwrap_or_else(|| cfg.cwd.clone());
    let plan = worktree_plan(run_id, &t.id, t.changes_code, &root, top.is_some());
    if !plan.use_worktree {
        notice(tr("aviso: fora de um repositório git; executando no diretório atual").into());
        return cfg.cwd.clone();
    }
    if plan.path.join(".git").exists() {
        // Rerun of the same subtask: keep working in the worktree it already has.
        notice(trf(
            "reaproveitando a worktree {branch} em {path}",
            &[("branch", &plan.branch), ("path", &plan.path.display())],
        ));
        if setup_marker(&plan.path).is_some_and(|marker| marker.exists()) {
            set_up_worktree(&cfg.worktree_setup, &root, &plan.path, cancel, on_line);
        }
        return plan.path;
    }
    if let Some(parent) = plan.path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let out = Command::new("git")
        .arg("worktree")
        .arg("add")
        .arg("-b")
        .arg(&plan.branch)
        .arg(&plan.path)
        .arg("HEAD")
        .current_dir(&root)
        .stdin(Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => {
            notice(trf(
                "worktree {branch} em {path}",
                &[("branch", &plan.branch), ("path", &plan.path.display())],
            ));
            set_up_worktree(&cfg.worktree_setup, &root, &plan.path, cancel, on_line);
            plan.path
        }
        Ok(o) => {
            notice(trf(
                "aviso: git worktree falhou ({err}); executando no diretorio atual",
                &[("err", &String::from_utf8_lossy(&o.stderr).trim())],
            ));
            cfg.cwd.clone()
        }
        Err(e) => {
            notice(trf(
                "aviso: git indisponivel ({err}); executando no diretorio atual",
                &[("err", &e)],
            ));
            cfg.cwd.clone()
        }
    }
}

/// Existe enquanto o preparo de uma worktree não termina. Fica na pasta do git dela, fora dos
/// arquivos do projeto.
fn setup_marker(worktree: &Path) -> Option<PathBuf> {
    let out = Command::new("git")
        .args(["rev-parse", "--absolute-git-dir"])
        .current_dir(worktree)
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())?;
    let dir = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Some(PathBuf::from(dir).join("orbit-preparo"))
}

/// Completa uma worktree nova com os arquivos locais e o comando que a pessoa escolheu para o
/// repositório. Espera o comando, porque a subtarefa pode precisar das dependências; se ele
/// falhar, a subtarefa roda do mesmo jeito.
fn set_up_worktree(
    setup: &WorktreeSetup,
    root: &Path,
    worktree: &Path,
    cancel: &AtomicBool,
    on_line: &Arc<dyn Fn(bool, String) + Send + Sync>,
) {
    let files = worktree_setup::copy_files(root, worktree, setup.copy_text());
    if !files.is_empty() {
        let files = files.join(", ");
        on_line(true, trf("copiado: {files}", &[("files", &files)]));
    }
    let Some(command) = setup.command() else {
        return;
    };
    on_line(true, trf("preparo: {command}", &[("command", &command)]));
    // Interrompido no meio, o preparo roda de novo quando a subtarefa for reexecutada.
    let marker = setup_marker(worktree);
    if let Some(marker) = &marker {
        let _ = std::fs::write(marker, "");
    }
    if cancel.load(Ordering::SeqCst) {
        return;
    }
    let mut shell = crate::bang_command::shell_command(command);
    shell.env("GIT_TERMINAL_PROMPT", "0");
    let code = run_process(shell, worktree, SETUP_TIMEOUT, cancel, on_line.clone());
    if cancel.load(Ordering::SeqCst) {
        return;
    }
    if let Some(marker) = &marker {
        let _ = std::fs::remove_file(marker);
    }
    if code != Some(0) {
        on_line(
            true,
            tr("aviso: o preparo falhou; a subtarefa segue sem ele").to_string(),
        );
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
                        "nao foi possivel ler {path}: {err}",
                        &[("path", &path.display()), ("err", &e)],
                    )
                })
                .and_then(|raw| parse_plan(&raw).map_err(|e| e.to_string()))
        } else {
            let prompt = cfg.prompt_with_vaults(&planning_prompt(&task, &providers), 6000);
            let (kind, model) = cfg.planner_model();
            let (_, args) = headless_command(kind, &model, &prompt);
            let mut cmd = Command::new(cfg.program_for(kind));
            cmd.args(args);
            cfg.apply_vault_env(&mut cmd);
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
                let last = err.lines().last().unwrap_or(tr("sem saida")).to_string();
                Err(trf("o planejador falhou ({last})", &[("last", &last)]))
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
                tr("sem resposta").to_string()
            } else {
                err
            };
            Err(trf("o conselheiro falhou ({why})", &[("why", &why)]))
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

fn spawn_subtask(
    cfg: RunnerConfig,
    run_id: String,
    t: PlanSubtask,
    generation: u64,
    attempt: u64,
    queue: Queue,
    cancel: Arc<AtomicBool>,
) {
    std::thread::spawn(move || {
        let id = t.id.clone();
        let q = queue.clone();
        let line_id = id.clone();
        let on_line: Arc<dyn Fn(bool, String) + Send + Sync> = Arc::new(move |_is_err, line| {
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
            if let Some(text) = display_output_line(&line) {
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
        let cwd = prepare_cwd(&cfg, &run_id, &t, &cancel, &on_line);
        // Interrompida durante o preparo: o agente nem começa.
        let code = if cancel.load(Ordering::SeqCst) {
            None
        } else {
            run_process(
                cfg.subtask_command(&t),
                &cwd,
                PROCESS_TIMEOUT,
                &cancel,
                on_line,
            )
        };
        push(
            &queue,
            OrchEvent::Exited {
                generation,
                id,
                attempt,
                code,
            },
        );
    });
}

/// Quanto do resumo anterior entra como contexto de uma mensagem em fila.
const FOLLOWUP_CONTEXT_CHARS: usize = 4000;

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
    /// What the run did with the answer, in Portuguese.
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
pub const ADVISOR_NODE_PREFIX: &str = "conselheiro:";

/// Graph/selection id of advisor call `call`.
pub fn advisor_node_id(call: usize) -> String {
    format!("{ADVISOR_NODE_PREFIX}{call}")
}

/// Call index of an advisor node id.
pub fn advisor_call_index(id: &str) -> Option<usize> {
    id.strip_prefix(ADVISOR_NODE_PREFIX)?.parse().ok()
}

/// Projeto em que uma rodada trabalha.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunTarget {
    pub cwd: PathBuf,
    pub workspace_name: String,
    pub vaults: Vec<PathBuf>,
    /// Variáveis do perfil de ambiente do projeto.
    pub session_env: Vec<(String, String)>,
}

/// Mensagem na fila, com o projeto em que estava quem a enviou: ela pode rodar bem depois,
/// com outro projeto na tela.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedTask {
    pub text: String,
    pub target: RunTarget,
}

/// Próxima mensagem da fila, pronta para virar uma rodada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Followup {
    pub task: String,
    /// Texto do planejador: o pedido, com o contexto da rodada anterior quando é do mesmo projeto.
    pub planner_task: String,
    pub target: RunTarget,
}

/// All orchestrator state owned by the app.
pub struct OrchestratorState {
    pub task_input: String,
    /// Mensagens enviadas com o orquestrador ocupado; rodam em ordem ao terminar.
    pub queued: Vec<QueuedTask>,
    pub task: String,
    pub phase: Phase,
    pub plan: Option<Plan>,
    pub runs: Vec<SubtaskRun>,
    pub selected: Option<String>,
    pub summary: Option<String>,
    pub summary_content: text_editor::Content,
    pub cfg: Option<RunnerConfig>,
    pub started_at: Option<Instant>,
    pub finished_at: Option<Instant>,
    /// Persisted past runs, newest first.
    pub history: Vec<OrchestratorRunRecord>,
    /// Id of the past run open in read-only mode.
    pub viewing: Option<String>,
    /// Zoom/pan of the graph (in memory only).
    pub graph_view: GraphView,
    /// Where finished runs are written (overridable in tests).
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
}

/// Runs kept on disk.
pub const HISTORY_KEEP: usize = 100;

impl Default for OrchestratorState {
    fn default() -> Self {
        Self {
            task_input: String::new(),
            queued: Vec::new(),
            task: String::new(),
            phase: Phase::Idle,
            plan: None,
            runs: Vec::new(),
            selected: None,
            summary: None,
            summary_content: text_editor::Content::new(),
            cfg: None,
            started_at: None,
            finished_at: None,
            history: Vec::new(),
            viewing: None,
            graph_view: GraphView::FIT,
            // Unit tests never touch the user's real history.
            history_dir: if cfg!(test) {
                std::env::temp_dir().join(format!("orbit-orch-hist-{}", std::process::id()))
            } else {
                history_dir()
            },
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
        }
    }
}

impl OrchestratorState {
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

    #[cfg(test)]
    fn load_history(&mut self) {
        self.merge_history(orbit_core::orchestrator_history::load_runs_in(
            &self.history_dir,
        ));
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

    /// Drop a plan that was never executed, keeping the task text editable.
    fn discard_review(&mut self) {
        let task = self.task.clone();
        self.new_generation();
        self.plan = None;
        self.runs.clear();
        self.selected = None;
        self.set_summary(None);
        self.phase = Phase::Idle;
        self.started_at = None;
        self.finished_at = None;
        self.task_input = task;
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
        self.graph_view = GraphView::FIT;
        self.view_models.clear();
        self.view_providers.clear();
        self.view_provider.clear();
        self.task_input.clear();
        self.queued.clear();
        self.task.clear();
        self.plan = None;
        self.runs.clear();
        self.selected = None;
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
                r.duration = s.duration_ms.map(Duration::from_millis);
                if let (Some(off), Some(_)) = (s.start_ms, s.duration_ms) {
                    r.started_at = Some(run_start + Duration::from_millis(off));
                }
                r
            })
            .collect();
        self.selected = plan.subtasks.first().map(|t| t.id.clone());
        self.plan = Some(plan);
        self.task = rec.task.clone();
        self.task_input = rec.task.clone();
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
        self.graph_view = GraphView::FIT;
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
                    provider: cfg
                        .manual
                        .as_ref()
                        .map(|_| cfg.resolve_model(&t.id, t.tier).0.id().to_string()),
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

    /// Como `start`, mas o planejador recebe `planner_task` (pedido + contexto) enquanto a
    /// tela e o resumo mostram só `task`.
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
        self.selected = None;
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

    /// Guarda uma mensagem enviada com o orquestrador ocupado.
    pub fn enqueue(&mut self, message: &str, target: RunTarget) {
        let text = message.trim().to_string();
        if !text.is_empty() {
            self.queued.push(QueuedTask { text, target });
        }
    }

    /// Tira a proxima mensagem da fila quando a rodada terminou bem.
    pub fn take_next_followup(&mut self) -> Option<Followup> {
        if self.phase != Phase::Finished || self.queued.is_empty() || self.viewing.is_some() {
            return None;
        }
        let QueuedTask { text: next, target } = self.queued.remove(0);
        if self.cfg.as_ref().is_some_and(|cfg| cfg.cwd != target.cwd) {
            // Outro projeto: o que a rodada anterior fez nao diz respeito a este pedido.
            return Some(Followup {
                task: next.clone(),
                planner_task: next,
                target,
            });
        }
        let summary = self.summary.as_deref().unwrap_or("").trim();
        let summary: String = summary.chars().take(FOLLOWUP_CONTEXT_CHARS).collect();
        let planner_task = format!(
            "Contexto: pedido anterior do usuario:\n{}\n\nResultado da rodada anterior:\n{summary}\n\n\
             Novo pedido do usuario (continue a partir do que ja foi feito):\n{next}",
            self.task
        );
        Some(Followup {
            task: next,
            planner_task,
            target,
        })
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
        self.queued.clear();
        self.cancel.store(true, Ordering::SeqCst);
        self.cancel_all_nodes();
        self.generation += 1;
        let now = Instant::now();
        for r in &mut self.runs {
            match r.state {
                SubtaskState::Running => {
                    r.finish(None, now);
                    r.push_output(tr("interrompido pelo usuário"), OUTPUT_TAIL_LINES);
                }
                SubtaskState::Pending => r.state = SubtaskState::Skipped,
                _ => {}
            }
        }
        for c in &mut self.advisor_calls {
            if c.state == SubtaskState::Running {
                c.state = SubtaskState::Failed;
                c.duration = Some(now.saturating_duration_since(c.started_at));
                c.outcome = Some(tr("Interrompido pelo usuário.").to_string());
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
        self.selected = plan.subtasks.first().map(|t| t.id.clone());
        self.plan = Some(plan);
        if self.cfg.as_ref().is_some_and(|c| c.manual.is_some()) {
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
        if self.is_advisor() {
            let (used, limit) = self.advisor_budget();
            md.push_str(&format!(
                "\n\n**Consumo por papel** (conselheiro chamado {used} de {limit} vezes)\n\n\
                 | Papel | Consumo |\n|---|---|\n"
            ));
            for role in [Role::Executor, Role::Advisor] {
                let u = self.usage_for(role);
                let value = if u.is_empty() {
                    tr("sem dados").to_string()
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
                    tr("Plano revisado pelo conselheiro.")
                } else {
                    tr("Mantido o plano do executor.")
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
                        r.push_output(
                            tr("nova tentativa com a orientacao do conselheiro"),
                            OUTPUT_TAIL_LINES,
                        );
                        self.advice.insert(id, text);
                        (tr("Orientação enviada ao executor.").to_string(), true)
                    }
                    Err(e) => {
                        r.state = SubtaskState::Failed;
                        r.push_output(&e, OUTPUT_TAIL_LINES);
                        (tr("Etapa encerrada sem orientação.").to_string(), true)
                    }
                }
            }
            AdvisorPoint::Consolidate => {
                self.consolidating = false;
                if self.phase == Phase::Running && is_finished(&self.runs) {
                    self.finish_run(now, result.as_deref().ok());
                }
                let outcome = if result.is_ok() {
                    tr("Resultado consolidado pelo conselheiro.")
                } else {
                    tr("Resultado consolidado sem o conselheiro.")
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

    /// Whether the inspector can offer "Parar etapa" for `id`.
    pub fn can_stop_node(&self, id: &str) -> bool {
        self.phase == Phase::Running
            && self
                .runs
                .iter()
                .any(|r| r.id == id && r.state == SubtaskState::Running)
    }

    /// Fim do caminho da worktree de cada subtarefa que está rodando.
    pub fn running_worktrees(&self) -> Vec<PathBuf> {
        self.runs
            .iter()
            .filter(|run| run.state == SubtaskState::Running)
            .map(|run| worktree_plan(&self.run_id, &run.id, true, Path::new("r"), true).path)
            .collect()
    }

    /// Whether the inspector can offer "Reexecutar etapa" for `id`: a live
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
        if run.state != SubtaskState::Skipped || self.can_rerun_node(id) || self.viewing.is_some() {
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
            "Ignorada porque \"{title}\" não concluiu. Reexecute essa etapa para continuar daqui.",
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
            r.push_output(tr("etapa interrompida pelo usuário"), OUTPUT_TAIL_LINES);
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
        for r in &reset {
            self.failures.remove(r);
            self.advice.remove(r);
        }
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

    fn set_summary(&mut self, md: Option<String>) {
        self.summary_content = text_editor::Content::with_text(md.as_deref().unwrap_or(""));
        self.summary = md;
    }

    /// Launch every ready subtask (respecting the parallelism cap).
    fn dispatch(&mut self, now: Instant) {
        let (Some(plan), Some(cfg)) = (self.plan.clone(), self.cfg.clone()) else {
            return;
        };
        mark_skips(&plan, &mut self.runs);
        for id in ready_batch(&plan, &self.runs, MAX_PARALLEL_SUBTASKS) {
            let Some(mut t) = plan.subtasks.iter().find(|t| t.id == id).cloned() else {
                continue;
            };
            if let Some(advice) = self.advice.get(&id) {
                t.prompt = with_advice(&t.prompt, advice);
            }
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
            spawn_subtask(
                cfg.clone(),
                self.run_id.clone(),
                t,
                self.generation,
                attempt,
                self.queue.clone(),
                cancel,
            );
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
                    code,
                } if generation == self.generation && self.is_current(&id, attempt) => {
                    let step = (self.is_advisor() && code != Some(0)).then(|| {
                        let n = self.failures.entry(id.clone()).or_insert(0);
                        *n += 1;
                        after_failure(*n, self.budget.remaining())
                    });
                    let mut ask = None;
                    if let Some(r) = self.runs.iter_mut().find(|r| r.id == id) {
                        r.finish(code, now);
                        match step {
                            Some(FailureStep::Retry) => {
                                r.state = SubtaskState::Pending;
                                r.push_output(tr("nova tentativa no executor"), OUTPUT_TAIL_LINES);
                            }
                            Some(FailureStep::AskAdvisor) => {
                                // Held as running while the advisor answers.
                                r.state = SubtaskState::Running;
                                r.push_output(tr("consultando o conselheiro"), OUTPUT_TAIL_LINES);
                                ask = Some(orbit_core::tail_lines(&r.output_tail, 40));
                            }
                            Some(FailureStep::GiveUp) | None => {}
                        }
                    }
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
                    advance = true;
                }
                OrchEvent::Usage {
                    generation,
                    role,
                    node,
                    usage,
                } if generation == self.generation => {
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

    pub fn selected_run(&self) -> Option<&SubtaskRun> {
        let id = self.selected.as_ref()?;
        self.runs.iter().find(|r| &r.id == id)
    }

    pub fn subtask_tier(&self, id: &str) -> Option<TaskTier> {
        self.plan
            .as_ref()?
            .subtasks
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.tier)
    }

    pub fn selected_subtask(&self) -> Option<&PlanSubtask> {
        let id = self.selected.as_ref()?;
        self.plan.as_ref()?.subtasks.iter().find(|t| &t.id == id)
    }
}

pub fn state_color(state: SubtaskState, t: &ThemeTokens) -> Color {
    match state {
        SubtaskState::Pending => t.fg4,
        SubtaskState::Running => t.accent,
        SubtaskState::Done => t.success,
        SubtaskState::Failed => t.danger,
        SubtaskState::Skipped => t.text_muted,
    }
}

/// One node as drawn on the graph.
pub struct GraphNode {
    pub id: String,
    pub title: String,
    /// Short model label (no effort suffix), shown on the second line.
    pub model: String,
    /// Formatted duration, drawn right-aligned on the title line.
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

pub const NODE_W: f32 = 196.0;
pub const NODE_H: f32 = 60.0;
const COL_GAP: f32 = 56.0;
const ROW_GAP: f32 = 26.0;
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
                GraphNode {
                    id: t.id.clone(),
                    title: run.map_or_else(|| t.title.clone(), |r| r.title.clone()),
                    model: short_model(&st.model_label(&t.id, t.tier)),
                    duration: run.and_then(|r| r.elapsed(now)).map(format_duration),
                    state,
                    advisor: false,
                }
            })
            .chain(st.advisor_calls.iter().enumerate().map(|(i, c)| GraphNode {
                id: advisor_node_id(i),
                title: tr("Conselheiro").to_string(),
                model: format!("{} · {}", tr(c.point.short_name()), short_model(&c.model)),
                duration: c.elapsed(now).map(format_duration),
                state: c.state,
                advisor: true,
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
        // Edges: Bézier from the right edge of the dependency to the left
        // edge of the dependent. Edges into a running node are dashed accent.
        for &(from, to) in &self.edges {
            let (a, b) = (rects[from], rects[to]);
            let p0 = Point::new(a.x + a.width, a.y + a.height / 2.0);
            let p1 = Point::new(b.x, b.y + b.height / 2.0);
            let dx = ((p1.x - p0.x) / 2.0).max(20.0);
            let path = CanvasPath::new(|p| {
                p.move_to(p0);
                p.bezier_curve_to(Point::new(p0.x + dx, p0.y), Point::new(p1.x - dx, p1.y), p1);
            });
            let active = self.nodes[to].state == SubtaskState::Running;
            let mut stroke = Stroke::default().with_width(1.5).with_color(if active {
                t.accent
            } else {
                t.line2
            });
            if active {
                stroke.line_dash = LineDash {
                    segments: &[4.0, 4.0],
                    offset: self.dash_offset,
                };
            }
            frame.stroke(&path, stroke);
        }

        for (i, (node, r)) in self.nodes.iter().zip(rects).enumerate() {
            let alpha = if node.state == SubtaskState::Pending {
                0.55
            } else {
                1.0
            };
            let selected = self.selected == Some(i);
            let shape = CanvasPath::rounded_rectangle(r.position(), r.size(), 10.0.into());
            frame.fill(&shape, fade(t.raised, alpha));
            let (ring, width) = if selected {
                (t.accent, 1.5)
            } else if node.advisor {
                (fade(t.accent, 0.3 * alpha), 1.0)
            } else {
                (fade(t.line2, alpha), 1.0)
            };
            frame.stroke(&shape, Stroke::default().with_width(width).with_color(ring));
            frame.fill(
                &CanvasPath::circle(Point::new(r.x + 16.0, r.y + 21.0), 3.0),
                fade(state_color(node.state, &t), alpha),
            );
            // Title (shortened when a duration shares the line).
            let max_title = if node.duration.is_some() { 17 } else { 24 };
            frame.fill_text(canvas::Text {
                content: truncate_chars(&node.title, max_title),
                position: Point::new(r.x + 27.0, r.y + 21.0),
                color: fade(t.text_primary, alpha),
                size: Pixels(13.0),
                font: self.ui_font,
                vertical_alignment: alignment::Vertical::Center,
                ..canvas::Text::default()
            });
            if let Some(d) = &node.duration {
                frame.fill_text(canvas::Text {
                    content: d.clone(),
                    position: Point::new(r.x + r.width - 12.0, r.y + 21.0),
                    color: fade(t.text_muted, alpha),
                    size: Pixels(11.5),
                    font: self.mono_font,
                    horizontal_alignment: alignment::Horizontal::Right,
                    vertical_alignment: alignment::Vertical::Center,
                    ..canvas::Text::default()
                });
            }
            frame.fill_text(canvas::Text {
                content: node.model.clone(),
                position: Point::new(r.x + 27.0, r.y + 41.0),
                color: fade(t.text_muted, alpha),
                size: Pixels(11.5),
                font: self.mono_font,
                vertical_alignment: alignment::Vertical::Center,
                ..canvas::Text::default()
            });
        }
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
        let track_w = (bounds.width - x0 - WF_PAD).max(1.0);
        for (row, bar) in self.rows.iter().enumerate() {
            let cy = WF_TOP + row as f32 * WF_ROW + WF_ROW / 2.0;
            frame.fill_text(canvas::Text {
                content: truncate_chars(&bar.title, 19),
                position: Point::new(WF_PAD, cy),
                color: if bar.selected {
                    t.text_primary
                } else {
                    t.text_muted
                },
                size: Pixels(11.0),
                font: self.mono_font,
                vertical_alignment: alignment::Vertical::Center,
                ..canvas::Text::default()
            });
            let (x, w) = waterfall_span(bar.start, bar.end, self.total, x0, track_w);
            let shape = CanvasPath::rounded_rectangle(
                Point::new(x, cy - WF_BAR_H / 2.0),
                Size::new(w, WF_BAR_H),
                3.0.into(),
            );
            frame.fill(&shape, state_color(bar.state, &t));
        }
        vec![frame.into_geometry()]
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn fake_cfg(cmd: &str, plan: &Path) -> RunnerConfig {
        RunnerConfig {
            kind: AgentKind::Claude,
            provider_name: "Claude Code".into(),
            program: PathBuf::from("claude-nao-usado"),
            cwd: std::env::temp_dir(),
            fake_plan: Some(plan.to_path_buf()),
            fake_cmd: Some(cmd.to_string()),
            manual: None,
            advisor: None,
            vault_context: None,
            linked_vaults: Vec::new(),
            session_env: Vec::new(),
            worktree_setup: WorktreeSetup::default(),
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
        OrchestratorState {
            history_dir,
            ..OrchestratorState::default()
        }
    }

    fn write_plan(name: &str, json: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("orbit-orch-{name}-{}.json", std::process::id()));
        std::fs::write(&p, json).unwrap();
        p
    }

    #[test]
    fn vault_context_is_exported_and_appended_to_prompts() {
        let vaults = vec![PathBuf::from("/v/a"), PathBuf::from("/v/b")];
        let cfg = fake_cfg(
            "printf '%s' \"$ORBIT_PROJECT_VAULTS\"",
            Path::new("/nao-usado"),
        )
        .with_vault_context(Some("## Notas\n- x".into()), vaults.clone());
        let t = PlanSubtask {
            id: "1".into(),
            title: String::new(),
            prompt: "p".into(),
            tier: TaskTier::Light,
            reason: String::new(),
            depends_on: Vec::new(),
            changes_code: false,
        };
        let lines = Arc::new(Mutex::new(Vec::new()));
        let l = lines.clone();
        let code = run_process(
            cfg.subtask_command(&t),
            &std::env::temp_dir(),
            Duration::from_secs(10),
            &AtomicBool::new(false),
            Arc::new(move |_, s| l.lock().unwrap().push(s)),
        );
        assert_eq!(code, Some(0));
        let joined = std::env::join_paths(&vaults).unwrap();
        assert_eq!(
            lines.lock().unwrap().clone(),
            vec![joined.to_string_lossy().to_string()]
        );
        assert_eq!(
            cfg.prompt_with_vaults("tarefa", 100),
            "tarefa\n\n## Notas\n- x"
        );
        let plain = fake_cfg("true", Path::new("/nao-usado"));
        assert_eq!(plain.prompt_with_vaults("tarefa", 100), "tarefa");
        assert!(plain.linked_vaults.is_empty());
    }

    #[test]
    fn run_process_captures_output_and_exit_code() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let l = lines.clone();
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "printf 'a\\nb\\n'; printf 'e\\n' >&2; exit 3"]);
        let code = run_process(
            cmd,
            &std::env::temp_dir(),
            Duration::from_secs(10),
            &AtomicBool::new(false),
            Arc::new(move |is_err, s| l.lock().unwrap().push((is_err, s))),
        );
        assert_eq!(code, Some(3));
        let got = lines.lock().unwrap().clone();
        assert!(got.contains(&(false, "a".into())));
        assert!(got.contains(&(false, "b".into())));
        assert!(got.contains(&(true, "e".into())));
    }

    #[test]
    fn run_process_honors_timeout_and_cancel() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 30"]);
        let t0 = Instant::now();
        let code = run_process(
            cmd,
            &std::env::temp_dir(),
            Duration::from_millis(200),
            &AtomicBool::new(false),
            Arc::new(|_, _| {}),
        );
        assert_eq!(code, None);
        assert!(t0.elapsed() < Duration::from_secs(5));
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 30"]);
        let code = run_process(
            cmd,
            &std::env::temp_dir(),
            Duration::from_secs(60),
            &AtomicBool::new(true),
            Arc::new(|_, _| {}),
        );
        assert_eq!(code, None);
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
                {"id":"1","title":"Um","prompt":"p1","tier":"light"},
                {"id":"2","title":"Dois","prompt":"p2","tier":"heavy","depends_on":["1"]}
            ]}"#,
        );
        let dir = std::env::temp_dir().join(format!("orbit-orch-manual-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut st = state_in(dir.clone());
        let cfg =
            fake_cfg(r#"echo "feito $ORBIT_SUBTASK_ID""#, &plan).with_manual(manual_profile(), &[]);
        st.start(cfg, "tarefa".into(), Vec::new());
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
        st.set_override(
            "2",
            st.cfg.as_ref().unwrap().override_for("1").unwrap().clone(),
        );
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
    fn manual_command_uses_override_provider_and_model() {
        let mut cfg = RunnerConfig {
            kind: AgentKind::Claude,
            provider_name: "Claude Code".into(),
            program: PathBuf::from("/usr/bin/claude"),
            cwd: std::env::temp_dir(),
            fake_plan: None,
            fake_cmd: None,
            manual: None,
            advisor: None,
            vault_context: None,
            linked_vaults: Vec::new(),
            session_env: Vec::new(),
            worktree_setup: WorktreeSetup::default(),
        };
        let providers = orbit_core::orchestrator_providers(&[
            orbit_core::DetectedAgent::new(AgentKind::Claude, Some("/usr/bin/claude".into())),
            orbit_core::DetectedAgent::new(AgentKind::Codex, Some("/opt/codex".into())),
        ]);
        let t = PlanSubtask {
            id: "9".into(),
            title: "t".into(),
            prompt: "faca".into(),
            tier: TaskTier::Heavy,
            reason: String::new(),
            depends_on: vec![],
            changes_code: false,
        };
        // AUTO: tier default of the active provider.
        let c = cfg.subtask_command(&t);
        assert_eq!(c.get_program(), "/usr/bin/claude");
        assert!(c.get_args().any(|a| a == "opus"));

        // MANUAL: profile sends Heavy to codex.
        cfg = cfg.with_manual(manual_profile(), &providers);
        let c = cfg.subtask_command(&t);
        assert_eq!(c.get_program(), "/opt/codex");
        let args: Vec<_> = c
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert_eq!(args[0], "exec");
        assert!(args.contains(&"gpt-5".to_string()));

        // Override beats the profile; an uninstalled provider is ignored.
        cfg.manual.as_mut().unwrap().overrides.insert(
            "9".into(),
            ManualEntry {
                provider: "claude".into(),
                model: "sonnet".into(),
                effort: None,
            },
        );
        let c = cfg.subtask_command(&t);
        assert_eq!(c.get_program(), "/usr/bin/claude");
        assert!(c.get_args().any(|a| a == "sonnet"));
        cfg.manual.as_mut().unwrap().overrides.insert(
            "9".into(),
            ManualEntry {
                provider: "agy".into(),
                model: "gemini-omni-1.2-flash".into(),
                effort: None,
            },
        );
        // agy not installed -> falls back to the profile entry (codex).
        assert_eq!(cfg.subtask_command(&t).get_program(), "/opt/codex");
    }

    #[test]
    fn advisor_commands_use_the_executor_and_advisor_models() {
        let providers = orbit_core::orchestrator_providers(&[
            orbit_core::DetectedAgent::new(AgentKind::Claude, Some("/usr/bin/claude".into())),
            orbit_core::DetectedAgent::new(AgentKind::Codex, Some("/opt/codex".into())),
        ]);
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
        let cfg = RunnerConfig {
            kind: AgentKind::Claude,
            provider_name: "Claude Code".into(),
            program: PathBuf::from("/usr/bin/claude"),
            cwd: std::env::temp_dir(),
            fake_plan: None,
            fake_cmd: None,
            manual: None,
            advisor: None,
            vault_context: None,
            linked_vaults: Vec::new(),
            session_env: Vec::new(),
            worktree_setup: WorktreeSetup::default(),
        }
        .with_advisor(settings, &providers);
        let t = PlanSubtask {
            id: "1".into(),
            title: "t".into(),
            prompt: "faca".into(),
            tier: TaskTier::Heavy,
            reason: String::new(),
            depends_on: vec![],
            changes_code: false,
        };
        // Every subtask runs on the executor, whatever its tier.
        let c = cfg.subtask_command(&t);
        assert_eq!(c.get_program(), "/opt/codex");
        assert!(c.get_args().any(|a| a == "gpt-5-mini"));
        assert_eq!(cfg.planner_model().0, AgentKind::Codex);
        let c = cfg.advisor_command(AdvisorPoint::Plan, "revise");
        assert_eq!(c.get_program(), "/usr/bin/claude");
        assert!(c.get_args().any(|a| a == "opus"));
    }

    #[test]
    fn discarding_a_reviewed_plan_returns_to_idle_keeping_the_task() {
        let plan = write_plan(
            "discard",
            r#"{"subtasks":[{"id":"1","title":"Um","prompt":"p","tier":"light"}]}"#,
        );
        let dir = std::env::temp_dir().join(format!("orbit-orch-disc-{}", std::process::id()));
        let mut st = state_in(dir.clone());
        st.start(
            fake_cfg("true", &plan).with_manual(manual_profile(), &[]),
            "minha tarefa".into(),
            Vec::new(),
        );
        wait_until(&mut st, |s| s.phase == Phase::Review);
        st.stop();
        assert_eq!(st.phase, Phase::Idle);
        assert!(st.plan.is_none() && st.runs.is_empty());
        assert_eq!(st.task_input, "minha tarefa");
        assert!(st.history.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finished_run_is_persisted_and_reopens_read_only() {
        let plan = write_plan(
            "hist",
            r#"{"subtasks":[
                {"id":"1","title":"Um","prompt":"p1","tier":"light"},
                {"id":"2","title":"Dois","prompt":"p2","tier":"heavy","depends_on":["1"],"reason":"porque"}
            ]}"#,
        );
        let dir = std::env::temp_dir().join(format!("orbit-orch-hist-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut st = state_in(dir.clone());
        assert!(st.history.is_empty());
        st.start(
            fake_cfg(r#"echo "feito $ORBIT_SUBTASK_ID""#, &plan),
            "minha tarefa".into(),
            Vec::new(),
        );
        wait_until(&mut st, |s| !s.is_active());
        assert_eq!(st.history.len(), 1);
        // Saved on a background thread.
        let t0 = Instant::now();
        while orbit_core::orchestrator_history::load_runs_in(&dir).is_empty() {
            assert!(t0.elapsed() < Duration::from_secs(5), "arquivo nao gravado");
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
        assert_eq!(rec.task, "minha tarefa");
        assert_eq!(rec.subtasks[1].depends_on, ["1"]);
        fresh.open_record(&rec, Instant::now());
        assert!(fresh.is_viewing());
        assert_eq!(fresh.phase, Phase::Finished);
        assert!(!fresh.is_active());
        assert_eq!(fresh.runs.len(), 2);
        assert_eq!(fresh.runs[0].state, SubtaskState::Done);
        assert!(fresh.runs[0].output_tail.contains("feito 1"));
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
        let mut st = state_in(std::env::temp_dir().join("orbit-orch-nao-existe-xyz"));
        st.load_history();
        assert!(st.history.is_empty());
        assert!(st.current_run_id().is_none());
    }

    #[test]
    fn fake_plan_runs_end_to_end_with_skip() {
        let plan = write_plan(
            "e2e",
            r#"{"subtasks":[
                {"id":"1","title":"Um","prompt":"p1","tier":"light"},
                {"id":"2","title":"Dois","prompt":"p2","tier":"heavy","depends_on":["1"]},
                {"id":"3","title":"Tres","prompt":"p3","tier":"standard","depends_on":["2"]},
                {"id":"4","title":"Quatro","prompt":"p4","tier":"light"}
            ]}"#,
        );
        let cmd =
            r#"echo "rodando $ORBIT_SUBTASK_ID"; [ "$ORBIT_SUBTASK_ID" = 2 ] && exit 5; exit 0"#;
        let mut st = OrchestratorState::default();
        st.start(fake_cfg(cmd, &plan), "tarefa".into(), Vec::new());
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
        assert!(st.runs[0].output_tail.contains("rodando 1"));
        let md = st.summary.clone().unwrap();
        assert!(md.contains("Concluido com falhas"));
        assert_eq!(st.summary_content.text().trim_end(), md.trim_end());

        // Rerun the same plan.
        st.rerun();
        assert_eq!(st.phase, Phase::Running);
        wait_until(&mut st, |s| !s.is_active());
        assert_eq!(st.runs[3].state, SubtaskState::Done);
        let _ = std::fs::remove_file(plan);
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
        let plan = write_plan("bad", "nao e json");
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
    fn worktree_is_created_for_code_changes_in_git_repo() {
        let base = std::env::temp_dir().join(format!("orbit-wt-{}", std::process::id()));
        let repo = base.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            Command::new("git")
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap()
        };
        git(&["init", "-q"]);
        git(&[
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "i",
        ]);
        std::fs::write(repo.join(".git/info/exclude"), ".env\n").unwrap();
        std::fs::write(repo.join(".env"), "A=1").unwrap();
        let cfg = RunnerConfig {
            cwd: repo.clone(),
            worktree_setup: WorktreeSetup {
                copy: None,
                command: "echo pronto > preparo.txt && echo rodou".into(),
            },
            ..fake_cfg("pwd", Path::new("/nao-usado"))
        };
        let t = PlanSubtask {
            id: "s1".into(),
            title: String::new(),
            prompt: "p".into(),
            tier: TaskTier::Light,
            reason: String::new(),
            depends_on: Vec::new(),
            changes_code: true,
        };
        let notes = Arc::new(Mutex::new(Vec::new()));
        let sink = notes.clone();
        let on_line: Arc<dyn Fn(bool, String) + Send + Sync> =
            Arc::new(move |_, s| sink.lock().unwrap().push(s));
        let cancel = AtomicBool::new(false);
        let prepare = |t: &PlanSubtask| prepare_cwd(&cfg, "run1", t, &cancel, &on_line);
        let cwd = prepare(&t);
        assert_eq!(cwd, base.join(".orbit-worktrees/run1/s1"));
        assert!(cwd.join(".git").exists());
        // O que o git ignora veio junto e o comando rodou na worktree.
        assert_eq!(std::fs::read_to_string(cwd.join(".env")).unwrap(), "A=1");
        assert!(cwd.join("preparo.txt").exists() && !repo.join("preparo.txt").exists());
        let count = |text: &str| {
            let notes = notes.lock().unwrap();
            notes.iter().filter(|n| n.contains(text)).count()
        };
        assert_eq!((count("rodou"), count("copiado: .env")), (2, 1));
        // Not changing code: stays in cwd.
        let t2 = PlanSubtask {
            changes_code: false,
            ..t.clone()
        };
        assert_eq!(prepare(&t2), repo);
        // Rerun of the same subtask: reuses its worktree instead of falling back
        // to the user's own checkout.
        let again = prepare(&t);
        assert_eq!(again, cwd);
        assert_eq!(count("copiado"), 1);
        assert!(notes
            .lock()
            .unwrap()
            .iter()
            .any(|n| n.contains("reaproveitando")));
        // Branch exists but its worktree is gone: falls back with a notice.
        let _ = std::fs::remove_dir_all(&cwd);
        git(&["worktree", "prune"]);
        let fallback = prepare(&t);
        assert_eq!(fallback, repo);
        // Interrompida durante o preparo: a mesma worktree é preparada de novo, uma vez.
        let t3 = PlanSubtask {
            id: "3".into(),
            ..t.clone()
        };
        cancel.store(true, Ordering::SeqCst);
        let cwd = prepare(&t3);
        assert!(!cwd.join("preparo.txt").exists());
        cancel.store(false, Ordering::SeqCst);
        assert_eq!(prepare(&t3), cwd);
        assert!(cwd.join("preparo.txt").exists());
        std::fs::remove_file(cwd.join("preparo.txt")).unwrap();
        assert_eq!(prepare(&t3), cwd);
        assert!(!cwd.join("preparo.txt").exists());
        assert!(notes.lock().unwrap().iter().any(|n| n.contains("aviso")));
        let _ = std::fs::remove_dir_all(&base);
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
        assert!(!short_model("modelo-com-nome-extremamente-longo (high)").contains('('));
    }
    #[test]
    fn rerun_node_retries_failure_and_resumes_skipped_dependents() {
        let plan = write_plan(
            "rerun-node",
            r#"{"subtasks":[
                {"id":"1","title":"Um","prompt":"p1","tier":"light"},
                {"id":"2","title":"Dois","prompt":"p2","tier":"light","depends_on":["1"]}
            ]}"#,
        );
        let marker = std::env::temp_dir().join(format!("orbit-orch-marker-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let script = format!(
            r#"if [ "$ORBIT_SUBTASK_ID" = 1 ] && [ ! -f '{}' ]; then echo falhou; exit 1; fi; echo ok"#,
            marker.display()
        );
        let dir = std::env::temp_dir().join(format!("orbit-orch-rerun-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut st = state_in(dir);
        st.start(fake_cfg(&script, &plan), "tarefa".into(), Vec::new());
        wait_until(&mut st, |s| s.phase == Phase::Finished);
        assert_eq!(st.runs[0].state, SubtaskState::Failed);
        assert_eq!(st.runs[1].state, SubtaskState::Skipped);
        assert!(st.can_rerun_node("1"));
        assert!(!st.can_rerun_node("2"));
        assert!(st.skipped_hint("2").unwrap().contains("Um"));
        let run_id = st.run_id.clone();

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
                {"id":"1","title":"Um","prompt":"p1","tier":"light"},
                {"id":"2","title":"Dois","prompt":"p2","tier":"light","depends_on":["1"]}
            ]}"#,
        );
        // Subtask 1 only succeeds once the advisor's guidance is in its prompt.
        let script = r#"case "$ORBIT_SUBTASK_PROMPT" in *"Orientacao do conselheiro"*) echo ok;; *) if [ "$ORBIT_SUBTASK_ID" = 1 ]; then echo erro; exit 1; fi; echo '{"type":"result","usage":{"input_tokens":100,"output_tokens":20},"total_cost_usd":0.01}';; esac"#;
        let dir = std::env::temp_dir().join(format!("orbit-orch-adv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut st = state_in(dir);
        st.start(advisor_cfg(script, &plan, 4), "tarefa".into(), Vec::new());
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
        assert!(summary.starts_with("conselho: consolidate"), "{summary}");
        assert!(summary.contains("Consumo por papel"));
        assert!(summary.contains("3 de 4"));
        assert!(st.runs[0].output_tail.contains("nova tentativa"));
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
        assert_eq!(graph.nodes[3].model, "falha · opus");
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
            r#"{"subtasks":[{"id":"1","title":"Um","prompt":"p1","tier":"light"}]}"#,
        );
        let dir = std::env::temp_dir().join(format!("orbit-orch-advb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut st = state_in(dir);
        // One call: it goes to the plan review, none is left for the failure
        // or the consolidation.
        st.start(
            advisor_cfg("echo erro; exit 1", &plan, 1),
            "tarefa".into(),
            Vec::new(),
        );
        wait_until(&mut st, |s| s.phase == Phase::Finished);
        assert_eq!(st.runs[0].state, SubtaskState::Failed);
        assert_eq!(st.attempt_count("1"), 2);
        assert_eq!(st.advisor_calls.len(), 1);
        assert_eq!(st.advisor_budget(), (1, 1));
        let summary = st.summary.clone().unwrap_or_default();
        assert!(!summary.starts_with("conselho"));
        assert!(summary.contains("1 de 1"));
    }

    #[test]
    fn stop_node_fails_only_that_branch_and_ignores_its_late_exit() {
        let plan = write_plan(
            "stop-node",
            r#"{"subtasks":[
                {"id":"1","title":"Lenta","prompt":"p1","tier":"light"},
                {"id":"2","title":"Rapida","prompt":"p2","tier":"light"},
                {"id":"3","title":"Depois","prompt":"p3","tier":"light","depends_on":["1"]}
            ]}"#,
        );
        let script = r#"if [ "$ORBIT_SUBTASK_ID" = 1 ]; then sleep 30; fi; echo ok"#;
        let dir = std::env::temp_dir().join(format!("orbit-orch-stopn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut st = state_in(dir);
        st.start(fake_cfg(script, &plan), "tarefa".into(), Vec::new());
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
        assert!(st.runs[0].output_tail.contains("etapa interrompida"));
        // The killed process reports back; that old attempt must not change anything.
        std::thread::sleep(Duration::from_millis(400));
        st.poll(Instant::now());
        assert_eq!(st.runs[0].state, SubtaskState::Failed);
        assert!(!st.runs[0].output_tail.ends_with("interrompido"));
        assert!(t0.elapsed() < Duration::from_secs(10));
        // A stopped node can be run again; stopping is not an extra attempt.
        assert!(st.can_rerun_node("1"));
        assert_eq!(st.attempt_count("1"), 1);
    }

    #[test]
    fn orchestrator_labels_have_english() {
        use orbit_core::orchestrator_advisor::{AdvisorPoint, Role};
        use orbit_core::{PlanStatus, SubtaskState, TaskTier as Tier};
        let mut labels = Vec::new();
        for s in SubtaskState::ALL {
            labels.push(s.display_name());
        }
        for t in [Tier::Light, Tier::Standard, Tier::Heavy] {
            labels.push(t.display_name());
        }
        for p in [
            PlanStatus::Running,
            PlanStatus::Done,
            PlanStatus::DoneWithFailures,
            PlanStatus::Failed,
        ] {
            labels.push(p.display_name());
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
            // "Executor" is the same word in English.
            if label != "Executor" {
                assert!(crate::i18n::has_english(label), "{label:?}");
            }
        }
    }

    fn target(cwd: &str) -> RunTarget {
        RunTarget {
            cwd: PathBuf::from(cwd),
            workspace_name: "projeto".into(),
            vaults: Vec::new(),
            session_env: Vec::new(),
        }
    }

    #[test]
    fn a_queued_message_runs_in_the_project_it_was_sent_from() {
        let mut st = OrchestratorState {
            task: "primeira".into(),
            phase: Phase::Finished,
            cfg: Some(RunnerConfig {
                cwd: PathBuf::from("/api"),
                ..fake_cfg("true", Path::new("plano.json"))
            }),
            ..Default::default()
        };
        st.enqueue("no mesmo projeto", target("/api"));
        st.enqueue("em outro projeto", target("/site"));
        let same = st.take_next_followup().expect("follow-up");
        assert_eq!(same.target.cwd, PathBuf::from("/api"));
        assert!(same.planner_task.contains("primeira"));
        // O contexto do projeto anterior não vai junto.
        let other = st.take_next_followup().expect("follow-up");
        assert_eq!(other.target.cwd, PathBuf::from("/site"));
        assert_eq!(other.planner_task, "em outro projeto");
    }

    #[test]
    fn queued_messages_wait_for_a_finished_run_and_carry_its_context() {
        let mut st = OrchestratorState {
            task: "primeira".into(),
            ..Default::default()
        };
        st.enqueue("  segunda  ", target("/projeto"));
        st.enqueue("   ", target("/projeto"));
        assert_eq!(st.queued.len(), 1);
        assert_eq!(st.queued[0].text, "segunda");

        st.phase = Phase::Running;
        assert!(st.take_next_followup().is_none());

        st.phase = Phase::Finished;
        st.summary = Some("resumo da primeira".into());
        let next = st.take_next_followup().expect("follow-up");
        let planner = next.planner_task;
        assert_eq!(next.task, "segunda");
        assert_eq!(next.target, target("/projeto"));
        assert!(planner.contains("primeira") && planner.contains("resumo da primeira"));
        assert!(planner.ends_with("segunda"));
        assert!(st.queued.is_empty());
        assert!(st.take_next_followup().is_none());
    }

    #[test]
    fn stopping_or_resetting_drops_the_queue() {
        let mut st = OrchestratorState {
            phase: Phase::Running,
            ..Default::default()
        };
        st.enqueue("outra", target("/projeto"));
        st.stop();
        assert!(st.queued.is_empty());
        st.enqueue("mais uma", target("/projeto"));
        st.reset();
        assert!(st.queued.is_empty());
    }
}
