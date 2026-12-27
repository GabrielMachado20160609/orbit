//! Reabrir aba ou painel fechado (Ctrl+Shift+T).
//!
//! Antes de fechar uma aba ou um painel, o Orbit guarda o que precisa para trazê-lo de
//! volta: a sessão (com o mesmo id, para o agente retomar a conversa), a pasta, os blocos,
//! o texto da tela e o desenho dos painéis. Reabrir refaz a aba como na volta do app:
//! o shell abre na mesma pasta com a tela anterior acima do prompt, e o agente retoma
//! a conversa. Arquivos voltam pelo caminho.
//!
//! A pilha fica só na memória, com as últimas [`MAX_CLOSED`] abas e painéis.

use super::*;
use orbit_core::PersistedPaneNode;

/// Quantas abas e painéis fechados ficam guardados.
pub(super) const MAX_CLOSED: usize = 20;

/// Uma sessão de terminal guardada ao fechar.
pub(super) struct ClosedSession {
    pub session: Session,
    pub display_mode: DisplayMode,
    /// Tela e histórico acima do prompt, como no salvamento do scrollback.
    pub screen: Option<String>,
}

/// O que foi fechado.
pub(super) enum ClosedContent {
    /// Aba de terminal inteira, com o desenho dos painéis.
    Tab {
        sessions: Vec<ClosedSession>,
        layout: Option<PersistedPaneNode>,
        active_index: usize,
        fallback_title: String,
        custom_title: Option<String>,
        /// Posição da aba na barra quando foi fechada.
        index: usize,
    },
    /// Um painel de uma aba que continuou aberta.
    Pane {
        session: ClosedSession,
        origin_tab: TabId,
    },
    /// Aba de arquivo (editor, imagem ou PDF).
    File(PathBuf),
}

pub(super) struct ClosedEntry {
    pub workspace_id: WorkspaceId,
    pub content: ClosedContent,
}

/// Pilha das abas e painéis fechados, do mais recente ao mais antigo.
#[derive(Default)]
pub(super) struct ClosedStack {
    entries: Vec<ClosedEntry>,
}

impl ClosedStack {
    pub fn push(&mut self, entry: ClosedEntry) {
        self.entries.push(entry);
        if self.entries.len() > MAX_CLOSED {
            self.entries.remove(0);
        }
    }

    /// Tira o fechamento mais recente do workspace.
    pub fn pop_for(&mut self, workspace_id: WorkspaceId) -> Option<ClosedEntry> {
        let index = self
            .entries
            .iter()
            .rposition(|e| e.workspace_id == workspace_id)?;
        Some(self.entries.remove(index))
    }

    #[cfg(test)]
    pub fn has_for(&self, workspace_id: WorkspaceId) -> bool {
        self.entries.iter().any(|e| e.workspace_id == workspace_id)
    }

    /// Esquece a sessão, que voltou por outro caminho com o mesmo id. Uma aba sem nenhuma
    /// sessão sai da pilha.
    pub fn forget_session(&mut self, id: SessionId) {
        self.entries.retain_mut(|entry| match &mut entry.content {
            ClosedContent::Tab {
                sessions, layout, ..
            } => {
                let before = sessions.len();
                sessions.retain(|s| s.session.id != id);
                if sessions.len() != before {
                    *layout = None;
                }
                !sessions.is_empty()
            }
            ClosedContent::Pane { session, .. } => session.session.id != id,
            ClosedContent::File(_) => true,
        });
    }

    /// Esquece o que era de um workspace removido.
    pub fn forget_workspace(&mut self, workspace_id: WorkspaceId) {
        self.entries.retain(|e| e.workspace_id != workspace_id);
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

impl OrbitApp {
    fn capture_closed_session(&self, session_id: SessionId) -> Option<ClosedSession> {
        let session = self.session_ref(session_id)?.clone();
        let mut session = session;
        if let Some(term) = self.terminals.get(&session_id) {
            session.blocks = term.blocks().blocks().to_vec();
        }
        // Agentes voltam pela própria conversa; a tela salva só serve ao shell.
        let screen = (session.kind == SessionKind::Shell
            && !self.agent_trackers.contains_key(&session_id))
        .then(|| match self.terminals.get(&session_id) {
            Some(term) => term.saved_scrollback(),
            // Closed before being restored at startup: its screen is still only on disk.
            None if self.config.restore_scrollback && self.startup_restore.contains(session_id) => {
                self.storage.load_scrollback(session_id)
            }
            None => None,
        })
        .flatten();
        Some(ClosedSession {
            display_mode: self
                .session_display_modes
                .get(&session_id)
                .copied()
                .unwrap_or(self.default_display_mode),
            session,
            screen,
        })
    }

    /// Guarda a aba antes de fechá-la.
    pub(super) fn remember_closed_tab(&mut self, tab_id: TabId) {
        let ws_id = self.active_workspace;
        let Some(tabs) = self.workspace_tabs.get(&ws_id) else {
            return;
        };
        let Some(index) = tabs.tabs().iter().position(|t| t.id == tab_id) else {
            return;
        };
        let tab = &tabs.tabs()[index];
        let content = if let Some((ordered, active_index, layout)) = tab.export_layout() {
            let sessions: Vec<ClosedSession> = ordered
                .iter()
                .filter_map(|sid| self.capture_closed_session(*sid))
                .collect();
            if sessions.is_empty() {
                return;
            }
            // Sem todas as sessões, o desenho não fecha; os painéis voltam lado a lado.
            let layout = (sessions.len() == ordered.len()).then_some(layout);
            ClosedContent::Tab {
                sessions,
                layout,
                active_index,
                fallback_title: tab.fallback_title().to_string(),
                custom_title: tab.custom_title.clone(),
                index,
            }
        } else if let Some(path) = tab.file_id().and_then(|id| self.file_tab_path(id)) {
            ClosedContent::File(path)
        } else {
            return;
        };
        self.closed_tabs.push(ClosedEntry {
            workspace_id: ws_id,
            content,
        });
    }

    /// Guarda um painel antes de fechá-lo. O último painel de uma aba conta como a aba.
    pub(super) fn remember_closed_pane(&mut self, pane: Option<pane_grid::Pane>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        if tab.pane_count() <= 1 {
            let id = tab.id;
            self.remember_closed_tab(id);
            return;
        }
        let Some((panes, focused, _)) = tab.terminal_parts() else {
            return;
        };
        let Some(&sid) = panes.get(pane.unwrap_or(focused)) else {
            return;
        };
        let origin_tab = tab.id;
        if let Some(session) = self.capture_closed_session(sid) {
            self.closed_tabs.push(ClosedEntry {
                workspace_id: self.active_workspace,
                content: ClosedContent::Pane {
                    session,
                    origin_tab,
                },
            });
        }
    }

    /// Guarda o painel de `sid`, em qualquer workspace, antes de fechá-lo.
    pub(super) fn remember_closed_session(&mut self, sid: SessionId) {
        let found = self.workspace_tabs.iter().find_map(|(ws, tabs)| {
            tabs.tabs()
                .iter()
                .enumerate()
                .find(|(_, tab)| tab.contains_session(sid).is_some())
                .map(|(index, tab)| {
                    (
                        *ws,
                        index,
                        tab.id,
                        tab.pane_count(),
                        tab.fallback_title().to_string(),
                        tab.custom_title.clone(),
                    )
                })
        });
        let (
            Some((workspace_id, index, origin_tab, panes, fallback_title, custom_title)),
            Some(session),
        ) = (found, self.capture_closed_session(sid))
        else {
            return;
        };
        let content = if panes > 1 {
            ClosedContent::Pane {
                session,
                origin_tab,
            }
        } else {
            ClosedContent::Tab {
                sessions: vec![session],
                layout: None,
                active_index: 0,
                fallback_title,
                custom_title,
                index,
            }
        };
        self.closed_tabs.push(ClosedEntry {
            workspace_id,
            content,
        });
    }

    pub(super) fn file_tab_path(&self, file_id: FileId) -> Option<PathBuf> {
        if let Some(doc) = self.editors.get(&file_id) {
            return Some(doc.path.clone());
        }
        if let Some(viewer) = self.image_viewers.get(&file_id) {
            return Some(viewer.path.clone());
        }
        self.pdf_viewers.get(&file_id).map(|v| v.path.clone())
    }

    /// Ctrl+Shift+T: traz de volta a última aba ou painel fechado neste workspace.
    pub(super) fn reopen_closed(&mut self) -> Task<Message> {
        let ws_id = self.active_workspace;
        let Some(entry) = self.closed_tabs.pop_for(ws_id) else {
            self.block_notice = Some(tr("Nenhuma aba fechada para reabrir").to_string());
            return Task::none();
        };
        match entry.content {
            ClosedContent::File(path) => {
                if !path.exists() {
                    self.block_notice = Some(trf(
                        "O arquivo {path} não existe mais",
                        &[("path", &path.display())],
                    ));
                    return Task::none();
                }
                return self.open_file_in_active_workspace(path, None, None);
            }
            ClosedContent::Tab {
                sessions,
                layout,
                active_index,
                fallback_title,
                custom_title,
                index,
            } => {
                let ids: Vec<SessionId> = sessions.iter().map(|s| s.session.id).collect();
                for closed in sessions {
                    self.revive_session(closed);
                }
                if let Some(mut tab) =
                    TerminalTab::from_persisted(&ids, layout.as_ref(), active_index, fallback_title)
                {
                    tab.custom_title = custom_title;
                    self.workspace_tabs
                        .entry(ws_id)
                        .or_default()
                        .insert_reopened_tab(index, tab);
                }
            }
            ClosedContent::Pane {
                session,
                origin_tab,
            } => {
                let sid = session.session.id;
                let fallback = session.session.title.clone();
                self.revive_session(session);
                let tabs = self.workspace_tabs.entry(ws_id).or_default();
                let back_in_place = tabs
                    .tab_by_id(origin_tab)
                    .is_some_and(TerminalTab::is_terminal)
                    && {
                        tabs.select_tab(origin_tab);
                        tabs.split_focused(tabs.next_split_axis(), sid).is_some()
                    };
                if !back_in_place {
                    tabs.open_tab(sid, fallback);
                }
            }
        }
        self.sync_terminal_focus();
        self.persist_state();
        Task::none()
    }

    /// Recoloca a sessão no workspace e liga o terminal dela como na volta do app.
    fn revive_session(&mut self, closed: ClosedSession) {
        let ClosedSession {
            session,
            display_mode,
            screen,
        } = closed;
        let sid = session.id;
        let cwd = resolve_existing_dir(
            &session.cwd,
            &self
                .active_workspace()
                .map(|w| w.cwd.clone())
                .unwrap_or_default(),
        );
        let kind = session.kind;
        let agent_kind = session.agent_kind;
        let custom_agent = session.custom_agent.clone();
        let blocks = session.blocks.clone();
        if let Some(ws) = self.active_workspace_mut() {
            let mut session = session;
            session.cwd = cwd.clone();
            session.active_block_id = None;
            ws.sessions.push(session);
        }
        self.session_display_modes.insert(sid, display_mode);
        match kind {
            SessionKind::Shell => {
                self.init_session_runtime(sid, cwd);
                if let Some(term) = self.terminals.get_mut(&sid) {
                    if !blocks.is_empty() {
                        term.restore_blocks(blocks);
                    }
                    if let Some(screen) = screen {
                        term.restore_scrollback(&screen, tr("── aba reaberta ──"));
                    }
                }
            }
            SessionKind::Agent => {
                if let Some(custom) = custom_agent {
                    self.start_custom_agent_runtime(sid, &custom, cwd);
                } else {
                    self.restore_agent_runtime(sid, agent_kind, cwd);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_entry(ws: WorkspaceId, name: &str) -> ClosedEntry {
        ClosedEntry {
            workspace_id: ws,
            content: ClosedContent::File(PathBuf::from(name)),
        }
    }

    fn path_of(entry: ClosedEntry) -> PathBuf {
        match entry.content {
            ClosedContent::File(p) => p,
            _ => unreachable!(),
        }
    }

    #[test]
    fn pops_latest_of_the_workspace_and_keeps_the_others() {
        let a = uuid::Uuid::new_v4();
        let b = uuid::Uuid::new_v4();
        let mut stack = ClosedStack::default();
        stack.push(file_entry(a, "a1"));
        stack.push(file_entry(b, "b1"));
        stack.push(file_entry(a, "a2"));
        assert_eq!(path_of(stack.pop_for(a).unwrap()), PathBuf::from("a2"));
        assert_eq!(path_of(stack.pop_for(a).unwrap()), PathBuf::from("a1"));
        assert!(stack.pop_for(a).is_none());
        assert!(stack.has_for(b));
        stack.forget_workspace(b);
        assert!(!stack.has_for(b));
    }

    #[test]
    fn keeps_only_the_most_recent() {
        let ws = uuid::Uuid::new_v4();
        let mut stack = ClosedStack::default();
        for i in 0..(MAX_CLOSED + 5) {
            stack.push(file_entry(ws, &i.to_string()));
        }
        assert_eq!(stack.len(), MAX_CLOSED);
        let last = MAX_CLOSED + 4;
        assert_eq!(
            path_of(stack.pop_for(ws).unwrap()),
            PathBuf::from(last.to_string())
        );
    }

    fn closed(session: &Session) -> ClosedSession {
        ClosedSession {
            session: session.clone(),
            display_mode: DisplayMode::Raw,
            screen: None,
        }
    }

    #[test]
    fn a_session_resumed_elsewhere_leaves_the_stack() {
        let mut ws = Workspace::new("Loja", "/work/loja");
        let ids: Vec<SessionId> = (0..3)
            .map(|_| ws.add_agent_session(AgentKind::Claude))
            .collect();
        let session = |i: usize| closed(ws.sessions.iter().find(|s| s.id == ids[i]).unwrap());
        let tab = |sessions: Vec<ClosedSession>| ClosedContent::Tab {
            sessions,
            layout: None,
            active_index: 0,
            fallback_title: "claude".into(),
            custom_title: None,
            index: 0,
        };
        let mut stack = ClosedStack::default();
        for content in [
            tab(vec![session(0)]),
            tab(vec![session(1), session(2)]),
            ClosedContent::File("/work/loja/a.rs".into()),
        ] {
            stack.push(ClosedEntry {
                workspace_id: ws.id,
                content,
            });
        }
        stack.forget_session(ids[0]);
        assert_eq!(stack.len(), 2);
        // Uma aba dividida volta só com o outro painel.
        stack.forget_session(ids[1]);
        assert_eq!(stack.len(), 2);
        assert!(matches!(
            stack.pop_for(ws.id).unwrap().content,
            ClosedContent::File(_)
        ));
        let ClosedContent::Tab { sessions, .. } = stack.pop_for(ws.id).unwrap().content else {
            panic!("devia ser a aba");
        };
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session.id, ids[2]);
    }
}
