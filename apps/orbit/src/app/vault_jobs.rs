//! Reads of project files and vault notes that must never run on the UI thread, and the agents,
//! AI prompts and Flow runs that wait for them.

use std::collections::HashMap;
use std::path::PathBuf;

use iced::Task;
use orbit_core::agent_resume::LaunchMode;
use orbit_core::project_config::{self, ProjectFile};
use orbit_core::remote::NoteScope;
use orbit_core::vault_links::Resolution;
use orbit_core::{
    build_ai_vault_context, orchestrator_providers, resolve_active_provider, AgentKind, BlockId,
    SessionId, VaultAccess, VaultScope, Workspace, WorkspaceId,
};

use super::{Message, OrbitApp, WorkspaceLinks};
use crate::git_panel::run_blocking;
use crate::orchestrator_ui::{truncate_chars, RunTarget, RunnerConfig};

/// Size of the general notes block kept per project.
const GENERAL_CONTEXT_CHARS: usize = 2500;
/// Part of it given to a new agent tab.
const LAUNCH_CONTEXT_CHARS: usize = 2000;
/// Notes chosen for one AI prompt about a terminal block.
const PROMPT_CONTEXT_CHARS: usize = 2500;
/// Notes chosen for one Flow task.
const FLOW_CONTEXT_CHARS: usize = 6000;

/// Agent tab whose process starts once the project file and the notes have been read.
#[derive(Debug, Clone)]
pub(super) enum WaitingAgent {
    Builtin {
        kind: AgentKind,
        binary_path: PathBuf,
        cwd: PathBuf,
        mode: LaunchMode,
    },
    Custom {
        id: String,
        cwd: PathBuf,
    },
}

/// AI action about a terminal, run again once its notes are ready.
#[derive(Debug, Clone)]
pub enum PromptAction {
    ExplainError(SessionId, BlockId),
    AnalyzeOutput(SessionId, BlockId),
    ExplainCommand(SessionId, Option<String>),
    GenerateCommand(SessionId, Option<String>),
    ContinueWithAgent(SessionId, BlockId),
    FixWithAgent(SessionId, BlockId),
    SendFailures(SessionId, BlockId),
}

impl PromptAction {
    fn session(&self) -> SessionId {
        match self {
            Self::ExplainError(sid, _)
            | Self::AnalyzeOutput(sid, _)
            | Self::ExplainCommand(sid, _)
            | Self::GenerateCommand(sid, _)
            | Self::ContinueWithAgent(sid, _)
            | Self::FixWithAgent(sid, _)
            | Self::SendFailures(sid, _) => *sid,
        }
    }
}

#[derive(Debug)]
struct FlowStart {
    seq: u64,
    task: String,
}

#[derive(Default)]
pub(super) struct VaultJobs {
    /// Handed to iced at the end of the current `update`.
    tasks: Vec<Task<Message>>,
    next_seq: u64,
    /// Latest read of each project folder; results of older ones are discarded.
    links_seq: HashMap<WorkspaceId, u64>,
    links_loading: HashMap<WorkspaceId, u64>,
    contexts: HashMap<WorkspaceId, (VaultAccess, Option<String>)>,
    contexts_loading: HashMap<WorkspaceId, VaultAccess>,
    waiting: HashMap<SessionId, (WorkspaceId, WaitingAgent)>,
    /// Notes of the [`PromptAction`] being run right now.
    prompt_context: Option<Option<String>>,
    flow: Option<FlowStart>,
}

impl VaultJobs {
    fn next_seq(&mut self) -> u64 {
        self.next_seq += 1;
        self.next_seq
    }

    pub(super) fn links_seq(&self, id: WorkspaceId) -> u64 {
        self.links_seq.get(&id).copied().unwrap_or_default()
    }

    /// Whether the agent of `sid` is about to start.
    pub(super) fn is_waiting(&self, sid: SessionId) -> bool {
        self.waiting.contains_key(&sid)
    }

    /// Task of the Flow run whose notes are being read.
    pub(super) fn flow_task(&self) -> Option<&str> {
        self.flow.as_ref().map(|f| f.task.as_str())
    }

    fn cached(&self, id: WorkspaceId, access: &VaultAccess) -> Option<&Option<String>> {
        self.contexts
            .get(&id)
            .filter(|(cached, _)| cached == access)
            .map(|(_, context)| context)
    }

    pub(super) fn context_ready(
        &mut self,
        id: WorkspaceId,
        access: VaultAccess,
        context: Option<String>,
    ) {
        if self.contexts_loading.get(&id) == Some(&access) {
            self.contexts_loading.remove(&id);
            self.contexts.insert(id, (access, context));
        }
    }

    pub(super) fn forget_contexts(&mut self) {
        self.contexts.clear();
    }

    pub(super) fn forget_session(&mut self, sid: SessionId) {
        self.waiting.remove(&sid);
    }

    pub(super) fn forget_workspace(&mut self, id: WorkspaceId) {
        self.links_seq.remove(&id);
        self.links_loading.remove(&id);
        self.contexts.remove(&id);
        self.contexts_loading.remove(&id);
        self.waiting.retain(|_, (ws, _)| *ws != id);
    }
}

/// What is needed to work out the notes a project may reach, away from the UI thread.
#[derive(Debug, Clone)]
pub(super) struct VaultSnapshot {
    workspace: Workspace,
    vaults: Vec<PathBuf>,
    /// `None` = not read yet in this run.
    project: Option<ProjectFile>,
}

impl VaultSnapshot {
    /// Reads the project file when needed. Never call it on the UI thread.
    fn resolve_with_file(&self) -> (Resolution, bool) {
        let loaded;
        let file = match &self.project {
            Some(file) => file,
            None => {
                loaded = project_config::load(&self.workspace.cwd);
                &loaded
            }
        };
        let resolution =
            self.workspace
                .resolve_vaults(&self.vaults, &file.config.vault_links, Some(&file.root));
        (resolution, file.restricts_vaults())
    }

    /// Reads the project file when needed. Never call it on the UI thread.
    fn resolve(&self) -> Resolution {
        self.resolve_with_file().0
    }

    /// Notes a paired device or the API may reach. Never call it on the UI thread.
    pub(super) fn note_scope(&self) -> NoteScope {
        let (resolution, restricts) = self.resolve_with_file();
        if resolution.declares_links() || restricts {
            NoteScope::linked(resolution.access, &self.vaults)
        } else {
            NoteScope::all(self.vaults.clone())
        }
    }
}

impl OrbitApp {
    /// `task` plus the background reads asked for while it was built.
    pub(super) fn with_background_jobs(&mut self, task: Task<Message>) -> Task<Message> {
        if self.vault_jobs.tasks.is_empty() {
            return task;
        }
        Task::batch(std::iter::once(task).chain(self.vault_jobs.tasks.drain(..)))
    }

    pub(super) fn vault_snapshot(&self, ws: &Workspace) -> VaultSnapshot {
        VaultSnapshot {
            workspace: ws.clone(),
            vaults: self.config.vaults.clone(),
            project: self.project_files.get(&ws.id).cloned(),
        }
    }

    fn workspace_by_id(&self, id: WorkspaceId) -> Option<&Workspace> {
        self.workspaces.iter().find(|w| w.id == id)
    }

    /// Read the folder of a project again: project file, Git remote and branch, tasks.
    pub(super) fn queue_workspace_links_load(&mut self, id: WorkspaceId) {
        let Some(cwd) = self.workspace_by_id(id).map(|w| w.cwd.clone()) else {
            return;
        };
        let seq = self.vault_jobs.next_seq();
        self.vault_jobs.links_seq.insert(id, seq);
        self.vault_jobs.links_loading.insert(id, seq);
        let root = cwd.clone();
        self.vault_jobs.tasks.push(Task::perform(
            run_blocking(move || WorkspaceLinks::detect(&cwd)),
            move |links| Message::WorkspaceLinksReady {
                workspace_id: id,
                seq,
                // Agents wait for this answer, so a failed read still has to give one.
                links: links.unwrap_or_else(|| WorkspaceLinks::unreadable(root.clone())),
            },
        ));
    }

    pub(super) fn workspace_links_ready(
        &mut self,
        id: WorkspaceId,
        seq: u64,
        links: WorkspaceLinks,
    ) {
        if self.vault_jobs.links_seq(id) != seq || self.workspace_by_id(id).is_none() {
            return;
        }
        self.vault_jobs.links_loading.remove(&id);
        self.apply_workspace_links(id, links);
        if id == self.active_workspace {
            self.queue_vault_context(id);
        }
        self.resume_waiting_agents(id);
    }

    /// Prepare the general notes block of a project, so new agent tabs find it ready.
    pub(super) fn queue_vault_context(&mut self, id: WorkspaceId) {
        let Some(ws) = self.workspace_by_id(id) else {
            return;
        };
        if !self.project_files.contains_key(&id) {
            // Runs again when the project file is read.
            return;
        }
        let access = self.vault_resolution(ws).access;
        if !access.is_empty() && self.vault_jobs.cached(id, &access).is_none() {
            let name = ws.name.clone();
            self.build_vault_context(id, name, access);
        }
    }

    fn build_vault_context(&mut self, id: WorkspaceId, name: String, access: VaultAccess) {
        if self.vault_jobs.contexts_loading.get(&id) == Some(&access) {
            return;
        }
        self.vault_jobs.contexts_loading.insert(id, access.clone());
        let scanned = access.clone();
        self.vault_jobs.tasks.push(Task::perform(
            run_blocking(move || {
                build_ai_vault_context(&scanned, &name, None, GENERAL_CONTEXT_CHARS)
            }),
            move |context| Message::VaultContextReady {
                workspace_id: id,
                access: access.clone(),
                context: context.flatten(),
            },
        ));
    }

    /// Notes for the agent about to start in `sid`. `None` = something still has to be read:
    /// `launch` is kept and runs again by itself when that is done.
    pub(super) fn launch_vault_context(
        &mut self,
        sid: SessionId,
        id: WorkspaceId,
        launch: WaitingAgent,
        wants_context: bool,
    ) -> Option<Option<String>> {
        self.vault_jobs.waiting.remove(&sid);
        let Some(ws) = self.workspace_by_id(id) else {
            return Some(None);
        };
        if !self.project_files.contains_key(&id) {
            self.vault_jobs.waiting.insert(sid, (id, launch));
            if !self.vault_jobs.links_loading.contains_key(&id) {
                self.queue_workspace_links_load(id);
            }
            return None;
        }
        if !wants_context {
            return Some(None);
        }
        let access = self.vault_resolution(ws).access;
        if access.is_empty() {
            return Some(None);
        }
        let name = ws.name.clone();
        let ready = self.vault_jobs.cached(id, &access).map(|c| {
            c.as_deref()
                .map(|c| truncate_chars(c, LAUNCH_CONTEXT_CHARS))
        });
        if ready.is_none() {
            self.vault_jobs.waiting.insert(sid, (id, launch));
        }
        // With a ready block, the next tab still gets notes edited since it was built.
        self.build_vault_context(id, name, access);
        ready
    }

    /// Start the agents of a project that were waiting for its file or its notes.
    pub(super) fn resume_waiting_agents(&mut self, id: WorkspaceId) {
        let ready: Vec<SessionId> = self
            .vault_jobs
            .waiting
            .iter()
            .filter(|(_, (ws, _))| *ws == id)
            .map(|(sid, _)| *sid)
            .collect();
        for sid in ready {
            let Some((_, agent)) = self.vault_jobs.waiting.remove(&sid) else {
                continue;
            };
            match agent {
                WaitingAgent::Builtin {
                    kind,
                    binary_path,
                    cwd,
                    mode,
                } => self.init_agent_runtime(sid, kind, binary_path, cwd, mode),
                WaitingAgent::Custom { id, cwd } => self.start_custom_agent_runtime(sid, &id, cwd),
            }
        }
        self.sync_terminal_focus();
    }

    /// Notes about `query` for an AI prompt on terminal `sid`. `None` = they are being read, and
    /// `action` runs again by itself when they are ready.
    pub(super) fn vault_context_for(
        &mut self,
        sid: SessionId,
        query: Option<&str>,
        action: PromptAction,
    ) -> Option<Option<String>> {
        if let Some(context) = self.vault_jobs.prompt_context.take() {
            return Some(context);
        }
        let id = self.workspace_of(sid).unwrap_or(self.active_workspace);
        let Some(ws) = self.workspace_by_id(id) else {
            return Some(None);
        };
        if self.project_files.contains_key(&id) && self.vault_resolution(ws).access.is_empty() {
            return Some(None);
        }
        let snapshot = self.vault_snapshot(ws);
        let query = query.map(str::to_string);
        self.vault_jobs.tasks.push(Task::perform(
            run_blocking(move || {
                build_ai_vault_context(
                    &snapshot.resolve().access,
                    &snapshot.workspace.name,
                    query.as_deref(),
                    PROMPT_CONTEXT_CHARS,
                )
            }),
            move |context| Message::VaultPromptReady {
                action: action.clone(),
                context: context.flatten(),
            },
        ));
        None
    }

    pub(super) fn run_prompt_action(
        &mut self,
        action: PromptAction,
        context: Option<String>,
    ) -> Task<Message> {
        if !self.terminals.contains_key(&action.session()) {
            return Task::none();
        }
        self.vault_jobs.prompt_context = Some(context);
        let task = match action {
            PromptAction::ExplainError(sid, block) => self.explain_block_error(sid, block),
            PromptAction::AnalyzeOutput(sid, block) => self.analyze_block_output(sid, block),
            PromptAction::ExplainCommand(sid, command) => {
                self.open_explain_command_for(sid, command)
            }
            PromptAction::GenerateCommand(sid, request) => self.open_generate_for(sid, request),
            PromptAction::ContinueWithAgent(sid, block) => {
                self.continue_block_with_agent(sid, block);
                Task::none()
            }
            PromptAction::FixWithAgent(sid, block) => {
                self.fix_block_with_agent(sid, block);
                Task::none()
            }
            PromptAction::SendFailures(sid, block) => self.send_failures(sid, block),
        };
        self.vault_jobs.prompt_context = None;
        task
    }

    /// Start a Flow run, reading the notes about `task` in the background first. `false` when no
    /// agent CLI is installed to run it.
    pub(super) fn dispatch_orchestrator_run(
        &mut self,
        task: String,
        planner_task: Option<String>,
        mut target: RunTarget,
    ) -> bool {
        let providers = orchestrator_providers(&self.detected_agents);
        let provider =
            resolve_active_provider(&providers, self.config.orchestrator_provider.as_deref());
        if RunnerConfig::resolve(provider, target.cwd.clone()).is_none() {
            return false;
        }
        // A queued task may run long after it was sent: use the links the project has now.
        let snapshot = self
            .workspace_by_id(target.vaults.workspace_id)
            .map(|ws| self.vault_snapshot(ws));
        if let Some(snapshot) = snapshot.as_ref().filter(|s| s.project.is_some()) {
            target.vaults.access = self.vault_resolution(&snapshot.workspace).access;
        }
        if target.vaults.access.is_empty() && snapshot.as_ref().is_none_or(|s| s.project.is_some())
        {
            return self.start_orchestrator_run_with_context(task, planner_task, target, None);
        }
        let seq = self.vault_jobs.next_seq();
        self.vault_jobs.flow = Some(FlowStart {
            seq,
            task: task.clone(),
        });
        let mut resolved = target.clone();
        self.vault_jobs.tasks.push(Task::perform(
            run_blocking(move || {
                if let Some(snapshot) = snapshot.filter(|s| s.project.is_none()) {
                    resolved.vaults.access = snapshot.resolve().access;
                }
                let context = build_ai_vault_context(
                    &resolved.vaults.access,
                    &resolved.workspace_name,
                    Some(&task),
                    FLOW_CONTEXT_CHARS,
                );
                (resolved, context)
            }),
            move |ready| {
                let (target, context) = ready.unwrap_or_else(|| (target.clone(), None));
                Message::FlowVaultContextReady {
                    seq,
                    planner_task: planner_task.clone(),
                    target,
                    context,
                }
            },
        ));
        true
    }

    /// Whether a Flow start is still waiting for its notes.
    pub(super) fn flow_start_pending(&self) -> bool {
        self.vault_jobs.flow.is_some()
    }

    /// Vault content and notes for a run a paired device starts. The device waits for the run id,
    /// so unlike [`Self::dispatch_orchestrator_run`] this reads on the calling thread. The project
    /// file is read here when it was not yet, so that its links always apply.
    pub(super) fn remote_flow_vaults(
        &self,
        ws: &Workspace,
        task: &str,
    ) -> (VaultScope, Option<String>) {
        let mut scope = self.vault_scope(Some(ws));
        scope.access = self.vault_snapshot(ws).resolve().access;
        let context =
            build_ai_vault_context(&scope.access, &ws.name, Some(task), FLOW_CONTEXT_CHARS);
        (scope, context)
    }

    pub(super) fn flow_context_ready(
        &mut self,
        seq: u64,
        planner_task: Option<String>,
        target: RunTarget,
        context: Option<String>,
    ) {
        // Stopped before it started.
        let Some(start) = self.vault_jobs.flow.take_if(|f| f.seq == seq) else {
            return;
        };
        if self.orchestrator.is_active() {
            self.orchestrator.enqueue(&start.task, target);
            return;
        }
        let task = start.task.clone();
        if !self.start_orchestrator_run_with_context(task, planner_task, target, context) {
            self.restore_flow_input(start.task);
        }
    }

    /// Stop the run, or the start that is still reading notes. `false` when there was neither.
    pub(super) fn stop_orchestrator(&mut self) -> bool {
        if let Some(start) = self.vault_jobs.flow.take() {
            self.orchestrator.queued.clear();
            self.restore_flow_input(start.task);
            return true;
        }
        let active = self.orchestrator.is_active();
        self.orchestrator.stop();
        active
    }

    pub(super) fn restore_flow_input(&mut self, task: String) {
        if self.orchestrator.task_input.is_empty() {
            self.orchestrator.task_input = task;
        }
    }
}

#[cfg(test)]
mod tests {
    use orbit_core::{AgentKind, DetectedAgent, OrbitStorage};

    use super::*;

    const PROJECT: &str = "schema_version = 1\n\n[[links]]\nname = \"Board\"\nurl = \"https://example.com/board\"\n\n[[vault_links]]\nvault = \"Work\"\nscope = \"file\"\npath = \"Plan.md\"\n";

    struct Fixture {
        app: OrbitApp,
        /// Project with a file, linked to a whole vault on this computer. Not on screen.
        project: WorkspaceId,
        /// Last, because dropping the app still writes its state there.
        dir: TempDir,
    }

    struct TempDir(PathBuf);

    impl std::ops::Deref for TempDir {
        type Target = PathBuf;

        fn deref(&self) -> &PathBuf {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fixture() -> Fixture {
        let dir = TempDir(
            std::env::temp_dir().join(format!("orbit-vault-jobs-{}", uuid::Uuid::new_v4())),
        );
        let repo = dir.join("repo");
        let vault = dir.join("Work");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join(".orbit")).unwrap();
        std::fs::write(repo.join(".orbit/project.toml"), PROJECT).unwrap();
        std::fs::create_dir_all(vault.join(".obsidian")).unwrap();
        std::fs::write(vault.join("Plan.md"), "# Plan\nShip the billing work.").unwrap();

        let (mut app, _startup) = OrbitApp::with_storage(OrbitStorage::new(dir.join("config")));
        app.config.vaults = vec![vault.clone()];
        let mut ws = Workspace::new("repo", repo);
        ws.link_vault(&vault);
        let project = ws.id;
        app.workspaces.push(ws);
        Fixture { app, project, dir }
    }

    impl Fixture {
        fn cwd(&self) -> PathBuf {
            self.dir.join("repo")
        }

        /// What the background read answers.
        fn finish_links(&mut self) {
            let message = Message::WorkspaceLinksReady {
                workspace_id: self.project,
                seq: self.app.vault_jobs.links_seq(self.project),
                links: WorkspaceLinks::detect(&self.cwd()),
            };
            let _ = self.app.update(message);
        }

        fn finish_context(&mut self) {
            let access = self.app.vault_jobs.contexts_loading[&self.project].clone();
            let _ = self.app.update(Message::VaultContextReady {
                workspace_id: self.project,
                access,
                context: Some("notes".into()),
            });
        }

        #[cfg(unix)]
        fn install_agent(&mut self, kind: AgentKind) {
            use std::os::unix::fs::PermissionsExt;
            let bin = self.dir.join(kind.binary());
            std::fs::write(&bin, "#!/bin/sh\nsleep 20\n").unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            self.app.detected_agents = vec![DetectedAgent {
                kind,
                id: kind.binary().into(),
                name: kind.tab_title().into(),
                binary: kind.binary().into(),
                resolved_path: Some(bin),
            }];
        }
    }

    #[test]
    fn switching_projects_reads_the_file_and_the_notes_in_the_background() {
        let mut f = fixture();
        let _ = f.app.update(Message::SelectWorkspace(f.project));
        assert!(!f.app.project_files.contains_key(&f.project));
        assert!(f.app.vault_jobs.links_loading.contains_key(&f.project));

        f.finish_links();
        assert_eq!(f.app.project_files[&f.project].config.links.len(), 1);
        assert!(!f.app.vault_jobs.links_loading.contains_key(&f.project));
        // The notes are already being prepared for the first agent tab.
        assert!(f.app.vault_jobs.contexts_loading.contains_key(&f.project));
        assert!(f.app.vault_jobs.contexts.is_empty());
        f.finish_context();
        assert!(f.app.vault_jobs.contexts.contains_key(&f.project));
    }

    #[test]
    fn a_read_older_than_the_latest_one_is_discarded() {
        let mut f = fixture();
        f.app.queue_workspace_links_load(f.project);
        let old = f.app.vault_jobs.links_seq(f.project);
        f.app.queue_workspace_links_load(f.project);
        let links = WorkspaceLinks::detect(&f.cwd());
        f.app.workspace_links_ready(f.project, old, links);
        assert!(!f.app.project_files.contains_key(&f.project));
        f.finish_links();
        assert!(f.app.project_files.contains_key(&f.project));
    }

    #[cfg(unix)]
    #[test]
    fn an_agent_tab_waits_for_the_project_file_and_the_notes() {
        let mut f = fixture();
        f.install_agent(AgentKind::Codex);
        let sid = f
            .app
            .start_agent_tab(f.project, AgentKind::Codex, None, None)
            .expect("the tab opens at once");
        assert!(f.app.vault_jobs.is_waiting(sid) && !f.app.host.contains(sid));
        f.finish_links();
        assert!(f.app.vault_jobs.is_waiting(sid) && !f.app.host.contains(sid));
        f.finish_context();
        assert!(!f.app.vault_jobs.is_waiting(sid) && f.app.host.contains(sid));

        // The notes are ready now, so the next tab starts right away.
        let next = f
            .app
            .start_agent_tab(f.project, AgentKind::Codex, None, None)
            .unwrap();
        assert!(f.app.host.contains(next));
        f.app.cleanup_sessions(&[sid, next]);
    }

    #[cfg(unix)]
    #[test]
    fn a_closed_tab_does_not_start_its_agent_later() {
        let mut f = fixture();
        f.install_agent(AgentKind::Codex);
        let sid = f
            .app
            .start_agent_tab(f.project, AgentKind::Codex, None, None)
            .unwrap();
        f.app.cleanup_sessions(&[sid]);
        f.finish_links();
        assert!(!f.app.host.contains(sid) && !f.app.terminals.contains_key(&sid));
    }

    #[cfg(unix)]
    #[test]
    fn a_remote_flow_task_reads_its_notes_before_starting() {
        let mut f = fixture();
        f.install_agent(AgentKind::Codex);
        let id = f.project.to_string();
        f.app
            .queue_orchestrator_task(&id, "bill customers")
            .unwrap();
        assert_eq!(f.app.vault_jobs.flow_task(), Some("bill customers"));
        assert!(!f.app.orchestrator.is_active());
        // Busy already: a second request waits its turn.
        f.app.queue_orchestrator_task(&id, "second").unwrap();
        assert_eq!(f.app.orchestrator.queued.len(), 1);

        // Stopping here wins over the notes that arrive later.
        let seq = f.app.vault_jobs.flow.as_ref().unwrap().seq;
        let target = f.app.orchestrator.queued[0].target.clone();
        assert!(f.app.stop_orchestrator());
        f.app.flow_context_ready(seq, None, target, None);
        assert!(!f.app.orchestrator.is_active() && f.app.orchestrator.queued.is_empty());
        assert_eq!(f.app.orchestrator.task_input, "bill customers");
    }

    #[test]
    fn an_unread_project_file_never_opens_every_vault_to_remote_notes() {
        let mut f = fixture();
        let ws = f.app.workspaces.last_mut().unwrap();
        let vault = ws.linked_vaults[0].clone();
        ws.unlink_vault(&vault);
        let snapshot = f
            .app
            .remote_workspace_vaults(&f.project.to_string())
            .unwrap();
        assert!(snapshot.project.is_none());
        // The repository declares a link that nobody approved here.
        assert!(snapshot.resolve().declares_links());
        assert!(!lists_the_note(&snapshot));
    }

    #[test]
    fn a_device_started_flow_honors_the_unread_project_file() {
        let mut f = fixture();
        let ws = f.app.workspaces.last_mut().unwrap();
        let vault = ws.linked_vaults[0].clone();
        ws.unlink_vault(&vault);
        assert!(!f.app.project_files.contains_key(&f.project));
        let ws = f.app.workspace_by_id(f.project).unwrap();
        let (scope, context) = f.app.remote_flow_vaults(ws, "billing");
        // The repository link is not approved here: no fallback to every vault.
        assert!(scope.access.is_empty());
        assert!(context.is_none());
    }

    fn lists_the_note(snapshot: &VaultSnapshot) -> bool {
        let message = orbit_core::remote::list_vault_notes(&snapshot.note_scope(), String::new());
        serde_json::to_string(&message).unwrap().contains("Plan.md")
    }

    #[test]
    fn invalid_or_rejected_project_file_never_falls_back_to_all_vaults() {
        for content in [
            "schema_version = 1\n[[vault_links]\n",
            "schema_version = 2\n",
            "schema_version = 1\n\n[[vault_links]]\nvault = \"Work\"\nscope = \"file\"\npath = \"../../secret.md\"\n",
        ] {
            let mut f = fixture();
            let ws = f.app.workspaces.last_mut().unwrap();
            let vault = ws.linked_vaults[0].clone();
            ws.unlink_vault(&vault);
            std::fs::write(f.cwd().join(".orbit/project.toml"), content).unwrap();
            let snapshot = f
                .app
                .remote_workspace_vaults(&f.project.to_string())
                .unwrap();
            assert!(snapshot.note_scope().roots.is_empty(), "{content}");
            assert!(!lists_the_note(&snapshot), "{content}");
        }

        #[cfg(unix)]
        {
            let mut f = fixture();
            let ws = f.app.workspaces.last_mut().unwrap();
            let vault = ws.linked_vaults[0].clone();
            ws.unlink_vault(&vault);
            let outside = f.dir.join("outside.toml");
            std::fs::write(&outside, PROJECT).unwrap();
            let target = f.cwd().join(".orbit/project.toml");
            std::fs::remove_file(&target).unwrap();
            std::os::unix::fs::symlink(&outside, &target).unwrap();
            let snapshot = f
                .app
                .remote_workspace_vaults(&f.project.to_string())
                .unwrap();
            assert!(snapshot.note_scope().roots.is_empty());
            assert!(!lists_the_note(&snapshot));
        }
    }
}
