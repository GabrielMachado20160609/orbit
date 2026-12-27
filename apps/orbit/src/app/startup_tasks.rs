//! What `OrbitApp` does after the window opens: background lookups and the restore of the saved
//! sessions, in the order decided by [`crate::startup::StartupRestore`].

use super::*;
use crate::git_panel::run_blocking;
use crate::startup::{PendingSessionRestore, TICK};

impl OrbitApp {
    /// Disk and process work the window does not need to wait for.
    pub(super) fn startup_background_tasks(&self) -> Task<Message> {
        let config_dir = self.storage.config_dir().to_path_buf();
        // Status line JSON files of tabs gone for more than a month.
        std::thread::spawn(move || {
            agent_costs::prune_status_files(&config_dir, StdDuration::from_secs(30 * 24 * 60 * 60));
        });

        let mut tasks = vec![
            // If the thread does not answer, detect again: the agent queue depends on this message.
            Task::perform(run_blocking(detect_agents), |found| {
                Message::StartupAgentsDetected(found.unwrap_or_else(detect_agents))
            }),
            self.load_project_images_task(),
        ];

        if let Some((workspace_id, cwd)) = self.active_workspace().map(|w| (w.id, w.cwd.clone())) {
            tasks.push(Task::perform(
                run_blocking(move || WorkspaceLinks::detect(&cwd)),
                move |links| match links {
                    Some(links) => Message::StartupWorkspaceLinksReady {
                        workspace_id,
                        links,
                    },
                    None => Message::Noop,
                },
            ));
        }

        let history_dir = self.orchestrator.history_dir.clone();
        tasks.push(Task::perform(
            run_blocking(move || orbit_core::orchestrator_history::load_runs_in(&history_dir)),
            |runs| Message::StartupOrchHistoryLoaded(runs.unwrap_or_default()),
        ));

        let snippets = self.snippets_path();
        let layouts = self.launch_configs_path();
        tasks.push(Task::perform(
            run_blocking(move || {
                (
                    orbit_core::snippets::load(&snippets).ok(),
                    orbit_core::launch_configs::load(&layouts).ok(),
                )
            }),
            |loaded| {
                let (snippets, layouts) = loaded.unwrap_or_default();
                Message::StartupSnippetsLoaded { snippets, layouts }
            },
        ));

        if !self.config.vaults.is_empty() {
            let vaults = self.config.vaults.clone();
            tasks.push(Task::perform(
                run_blocking(move || {
                    let index = orbit_core::notes::VaultIndex::scan(&vaults);
                    (vaults, index)
                }),
                |scanned| match scanned {
                    Some((vaults, index)) => Message::StartupVaultIndexLoaded { vaults, index },
                    None => Message::Noop,
                },
            ));
        }

        // On Windows the preference comes from the registry and was already read in `new`.
        if self.config.theme.is_system() && !cfg!(windows) {
            tasks.push(Task::perform(
                run_blocking(orbit_core::system_prefers_dark),
                |dark| dark.map_or(Message::Noop, Message::StartupOsThemeDetected),
            ));
        }
        Task::batch(tasks)
    }

    /// The window opened: start restoring sessions and rendering the reopened PDFs.
    pub(super) fn startup_window_ready(&mut self) -> Task<Message> {
        if self.startup_restore.window_ready() {
            return Task::none();
        }
        self.startup_trace.mark("window open");
        self.startup_restore.mark_window_ready();
        let mut tasks: Vec<Task<Message>> = self
            .pdf_viewers
            .iter_mut()
            .map(|(id, viewer)| {
                let id = *id;
                viewer.start().map(move |msg| Message::Pdf(id, msg))
            })
            .collect();
        tasks.push(self.schedule_restore_tick());
        Task::batch(tasks)
    }

    pub(super) fn startup_agents_detected(&mut self, found: Vec<DetectedAgent>) -> Task<Message> {
        self.apply_detected_agents(found);
        self.startup_trace.mark("agents detected");
        self.schedule_restore_tick()
    }

    /// Restores one session (or opens a file in the language server) and schedules the next one.
    pub(super) fn startup_restore_tick(&mut self) -> Task<Message> {
        self.startup_restore.end_tick();
        if let Some(item) = self.startup_restore.next_ready_session() {
            self.restore_pending_session(item);
            self.sync_terminal_focus();
        } else if let Some((file_id, root)) = self.startup_restore.take_lsp() {
            self.lsp_open_file(file_id, root);
        }
        self.schedule_restore_tick()
    }

    fn schedule_restore_tick(&mut self) -> Task<Message> {
        if self.startup_restore.is_done() {
            self.startup_trace.finish("restore finished");
        }
        if !self.startup_restore.begin_tick() {
            return Task::none();
        }
        Task::perform(tokio::time::sleep(TICK), |()| Message::StartupRestoreTick)
    }

    /// Restores `sid` now if it is still in the startup queue. An agent still waiting for detection
    /// moves to the front and is restored as soon as detection finishes.
    pub(super) fn ensure_session_live(&mut self, sid: SessionId) {
        if !self.startup_restore.contains(sid) {
            return;
        }
        match self.startup_restore.take_session(sid) {
            Some(item) => self.restore_pending_session(item),
            None => self.startup_restore.prioritize(&[sid]),
        }
    }

    fn restore_pending_session(&mut self, item: PendingSessionRestore) {
        let sid = item.session_id;
        let Some(ws_id) = self.workspace_of(sid) else {
            return;
        };
        if self.terminals.contains_key(&sid) {
            return;
        }
        // The agent receives the linked notes of the active project; switching projects during
        // startup must not hand one project's notes to another project's agent.
        let on_screen = std::mem::replace(&mut self.active_workspace, ws_id);
        match item.kind {
            SessionKind::Shell => {
                self.init_session_runtime(sid, item.cwd);
                if !item.blocks.is_empty() {
                    if let Some(term) = self.terminals.get_mut(&sid) {
                        term.restore_blocks(item.blocks);
                    }
                }
                self.restore_session_scrollback(sid);
            }
            SessionKind::Agent => {
                if let Some(custom) = item.custom_agent {
                    self.start_custom_agent_runtime(sid, &custom, item.cwd);
                } else {
                    self.restore_agent_runtime(sid, item.agent_kind, item.cwd);
                }
            }
        }
        self.active_workspace = on_screen;
    }

    pub(super) fn startup_snippets_loaded(
        &mut self,
        snippets: Option<Vec<orbit_core::snippets::Snippet>>,
        layouts: Option<Vec<orbit_core::launch_configs::LaunchConfig>>,
    ) {
        // If the files were already re-read in this run, that copy is newer.
        if let Some(list) = snippets.filter(|_| !self.snippets_read) {
            self.palette.set_snippets(&list);
            self.snippets = list;
        }
        if let Some(list) = layouts.filter(|_| !self.launch_configs_read) {
            self.palette.set_launch_configs(&list);
        }
    }

    pub(super) fn startup_workspace_links_ready(
        &mut self,
        workspace_id: WorkspaceId,
        links: WorkspaceLinks,
    ) {
        if self.workspaces.iter().any(|w| w.id == workspace_id) {
            self.apply_workspace_links(workspace_id, links);
        }
    }
}
