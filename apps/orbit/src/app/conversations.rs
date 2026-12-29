//! Retomar conversas dos agentes: a busca das antigas e a conversa de cada aba aberta.
//!
//! Enquanto a aba roda, o Orbit descobre qual conversa da CLI está nela e guarda o id na sessão
//! ([`orbit_core::Session::conversation`]), para reabrir o app ou a aba e continuar de onde
//! parou. No Claude Code o id da conversa é o da aba, até um `/clear` ou `/resume` trocar.

use super::*;
use crate::conversation_search::{self, Outcome};
use orbit_core::agent_conversations::{self, Conversation, SeenConversation, Sources};
use orbit_core::remote::conversation_errors;
use orbit_core::remote_conversations::{self, Access};

/// Por que a aba de uma conversa não abriu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotOpened {
    /// O agente não está instalado.
    Agent,
    /// Nenhum projeto para a aba.
    Workspace,
    /// O agente não iniciou.
    Start,
}

/// Uma conversa que um celular pediu para retomar.
#[derive(Debug, Clone)]
pub struct PhoneResume {
    device_id: String,
    workspace_id: String,
    id: String,
    found: Option<Conversation>,
}

fn refused(workspace_id: String, id: String, code: &str) -> RemoteMessage {
    RemoteMessage::ConversationRefused {
        workspace_id,
        id,
        code: code.to_string(),
    }
}

impl OrbitApp {
    /// Abre (ou fecha) a busca de conversas antigas.
    pub(super) fn open_conversations(&mut self) -> Task<Message> {
        if self.conversations.is_open() {
            self.conversations.close();
            self.sync_terminal_focus();
            return Task::none();
        }
        let project = self
            .active_workspace()
            .map(|w| (w.name.clone(), w.cwd.clone()));
        let folders = self.workspaces.iter().map(|w| w.cwd.clone()).collect();
        // A busca lê a pasta do Claude do projeto na tela.
        let claude_dir = self.workspace_claude_dir(self.active_workspace());
        let sources =
            Sources::detect(self.storage.config_dir(), folders).with_claude_dir(claude_dir);
        if self.palette.is_open() {
            self.palette.close();
        }
        self.agent_picker_open = false;
        let task = self.conversations.open(sources, project);
        self.sync_terminal_focus();
        task.map(Message::Conversations)
    }

    pub(super) fn handle_conversations(&mut self, msg: conversation_search::Msg) -> Task<Message> {
        let (outcome, task) = self.conversations.update(msg);
        match outcome {
            Outcome::None => {}
            Outcome::Closed => self.sync_terminal_focus(),
            Outcome::Resume(conversation) => match self.resume_conversation(&conversation) {
                Ok(()) => {
                    self.conversations.close();
                    self.sync_terminal_focus();
                }
                Err(error) => self.conversations.fail(error),
            },
        }
        task.map(Message::Conversations)
    }

    /// Id da conversa da CLI na aba, se o Orbit sabe.
    pub(super) fn session_conversation(&self, session: &Session) -> Option<String> {
        session.conversation.clone().or_else(|| {
            session
                .agent_kind
                .is_some_and(orbit_core::agent_resume::takes_tab_id)
                .then(|| session.id.to_string())
        })
    }

    /// Conversa do Claude Code na aba: a do transcript que os painéis leem.
    pub(super) fn claude_conversation_id(&self, sid: SessionId) -> SessionId {
        self.session_ref(sid)
            .and_then(|s| s.conversation.as_deref())
            .and_then(|id| id.parse().ok())
            .unwrap_or(sid)
    }

    /// Continua `conversation` numa aba nova, ou vai para a aba em que ela já está aberta.
    fn resume_conversation(&mut self, conversation: &Conversation) -> Result<(), String> {
        let opened = self.open_conversation(conversation, self.active_workspace);
        let name = conversation.agent.binary();
        let sid = opened.map_err(|reason| match reason {
            NotOpened::Agent => trf("Agente '{name}' não encontrado no PATH", &[("name", &name)]),
            NotOpened::Workspace => tr("Abra um projeto para retomar a conversa").to_string(),
            NotOpened::Start => trf(
                "Não foi possível iniciar o agente '{name}'.",
                &[("name", &name)],
            ),
        })?;
        self.focus_session_anywhere(sid);
        Ok(())
    }

    /// Aba com `conversation`: a que já a tem, ou uma nova no projeto da pasta dela. Sem um
    /// projeto com essa pasta, a aba abre em `fallback`. Não troca o projeto que está na tela.
    fn open_conversation(
        &mut self,
        conversation: &Conversation,
        fallback: WorkspaceId,
    ) -> Result<SessionId, NotOpened> {
        let kind = conversation.agent;
        let open = self
            .workspaces
            .iter()
            .flat_map(|w| &w.sessions)
            .find(|s| {
                s.agent_kind == Some(kind)
                    && self.session_conversation(s).as_deref() == Some(conversation.id.as_str())
            })
            .map(|s| s.id);
        if let Some(sid) = open.filter(|sid| self.host.contains(*sid)) {
            return Ok(sid);
        }
        let binary_path = self.agent_binary(kind).ok_or(NotOpened::Agent)?;
        // O agente da aba saiu: ele volta nela mesma.
        let (ws_id, session_id) = match open {
            Some(sid) => (self.workspace_of(sid).ok_or(NotOpened::Workspace)?, sid),
            None => self.add_conversation_session(conversation, fallback)?,
        };
        // Dados de status de uma aba antiga com este id apontariam para outra conversa.
        let _ = std::fs::remove_file(agent_costs::status_file(
            self.storage.config_dir(),
            session_id,
        ));
        self.session_display_modes
            .insert(session_id, DisplayMode::Raw);
        // As notas ligadas que o agente recebe são as do projeto ativo.
        let on_screen = std::mem::replace(&mut self.active_workspace, ws_id);
        self.init_agent_runtime(
            session_id,
            kind,
            binary_path,
            conversation.cwd.clone(),
            LaunchMode::Restore,
        );
        self.active_workspace = on_screen;
        if !self.host.contains(session_id) && !self.vault_jobs.is_waiting(session_id) {
            if open.is_none() {
                self.cleanup_sessions(&[session_id]);
            }
            return Err(NotOpened::Start);
        }
        if open.is_none() {
            // "Reabrir aba fechada" não pode trazer uma segunda aba com o mesmo id.
            self.closed_tabs.forget_session(session_id);
            self.workspace_tabs
                .entry(ws_id)
                .or_default()
                .open_tab(session_id, kind.tab_title());
        }
        self.unhide_project(ws_id);
        self.persist_state();
        Ok(session_id)
    }

    pub(super) fn workspace_of(&self, sid: SessionId) -> Option<WorkspaceId> {
        self.workspaces
            .iter()
            .find(|w| w.session(sid).is_some())
            .map(|w| w.id)
    }

    /// Sessão nova para `conversation`, ainda sem o agente nem a aba.
    fn add_conversation_session(
        &mut self,
        conversation: &Conversation,
        fallback: WorkspaceId,
    ) -> Result<(WorkspaceId, SessionId), NotOpened> {
        let ws_id = self
            .workspaces
            .iter()
            .filter(|w| agent_conversations::is_within(&conversation.cwd, &w.cwd))
            .max_by_key(|w| w.cwd.as_os_str().len())
            .map_or(fallback, |w| w.id);
        // No Claude Code a aba usa o id da conversa, se ele está livre: assim o fluxo, o custo e
        // os pedidos dela seguem como numa aba que nasceu no Orbit.
        let tab_id = (conversation.agent == AgentKind::Claude)
            .then(|| conversation.id.parse::<SessionId>().ok())
            .flatten()
            .filter(|id| self.session_ref(*id).is_none());
        let ws = self
            .workspaces
            .iter_mut()
            .find(|w| w.id == ws_id)
            .ok_or(NotOpened::Workspace)?;
        let created = ws.add_agent_session(conversation.agent);
        let session = ws.session_mut(created).ok_or(NotOpened::Workspace)?;
        session.cwd = conversation.cwd.clone();
        match tab_id {
            Some(id) => session.id = id,
            None => session.conversation = Some(conversation.id.clone()),
        }
        Ok((ws_id, session.id))
    }

    /// O que um celular vê das conversas, no projeto `workspace_id`.
    fn phone_access(&self, workspace_id: &str) -> Option<Access> {
        let cwd = self.remote_workspace_cwd(workspace_id)?;
        let folders = self.workspaces.iter().map(|w| w.cwd.clone()).collect();
        Some(Access {
            cwd,
            sources: Sources::detect(self.storage.config_dir(), folders).with_claude_dir(
                self.workspace_claude_dir(
                    self.workspaces
                        .iter()
                        .find(|w| w.id.to_string() == workspace_id),
                ),
            ),
            open: self
                .workspaces
                .iter()
                .flat_map(|w| &w.sessions)
                .filter(|s| self.host.contains(s.id))
                .filter_map(|s| Some((s.agent_kind?, self.session_conversation(s)?)))
                .collect(),
            roots: None,
        })
    }

    /// A conversa da aba, para a visão Conversa do celular.
    pub(super) fn chat_for_phone(
        &self,
        device_id: String,
        session_id: String,
        revision: Option<String>,
    ) -> Task<Message> {
        let claude_dir = session_id
            .parse()
            .ok()
            .and_then(|sid| self.claude_dirs.get(&sid).cloned());
        let sources =
            Sources::detect(self.storage.config_dir(), Vec::new()).with_claude_dir(claude_dir);
        let conversation = session_id
            .parse()
            .ok()
            .and_then(|sid| self.session_ref(sid))
            .and_then(|s| Some((s.agent_kind?, self.session_conversation(s)?)));
        self.run_remote_background(device_id, move || {
            vec![agent_conversations::chat::for_phone(
                &sources,
                session_id,
                conversation,
                revision.as_deref(),
            )]
        })
    }

    /// Lista ou busca as conversas para um celular.
    pub(super) fn conversations_for_phone(
        &self,
        device_id: String,
        workspace_id: String,
        query: String,
        everywhere: bool,
    ) -> Task<Message> {
        let Some(access) = self.phone_access(&workspace_id) else {
            return self.send_workspace_not_found(device_id);
        };
        let stale = self.phone_searches.begin(&device_id);
        let search = remote_conversations::Search {
            workspace_id,
            query,
            everywhere,
        };
        self.run_remote_background(device_id, move || {
            remote_conversations::list(&access, search, &stale)
                .into_iter()
                .collect()
        })
    }

    /// Procura nos arquivos a conversa que um celular quer retomar.
    pub(super) fn find_for_phone(
        &self,
        device_id: String,
        workspace_id: String,
        id: String,
    ) -> Task<Message> {
        let Some(access) = self.phone_access(&workspace_id) else {
            let code = conversation_errors::WORKSPACE;
            return self.send_remote_message(device_id, refused(workspace_id, id, code));
        };
        let wanted = id.clone();
        Task::perform(
            crate::git_panel::run_blocking(move || remote_conversations::find(&access, &wanted)),
            move |found| {
                Message::ConversationForPhone(PhoneResume {
                    device_id: device_id.clone(),
                    workspace_id: workspace_id.clone(),
                    id: id.clone(),
                    found: found.flatten(),
                })
            },
        )
    }

    /// Abre a conversa achada, sem tirar a pessoa do projeto em que ela está no computador.
    pub(super) fn resume_for_phone(&mut self, resume: PhoneResume) -> Task<Message> {
        let PhoneResume {
            device_id,
            workspace_id,
            id,
            found,
        } = resume;
        // Revogado ou desconectado enquanto os arquivos eram lidos.
        if !self.remote.proto.is_connected(&device_id) {
            return Task::none();
        }
        let opened = match (found, workspace_id.parse::<WorkspaceId>()) {
            (_, Err(_)) => Err(conversation_errors::WORKSPACE),
            (None, _) => Err(conversation_errors::GONE),
            (Some(c), _) if !c.cwd.is_dir() => Err(conversation_errors::FOLDER),
            (Some(c), Ok(fallback)) => {
                self.open_conversation(&c, fallback)
                    .map_err(|reason| match reason {
                        NotOpened::Agent => conversation_errors::AGENT,
                        NotOpened::Workspace => conversation_errors::WORKSPACE,
                        NotOpened::Start => conversation_errors::START,
                    })
            }
        };
        let replies = match opened {
            Ok(sid) => {
                let names = self.agent_names();
                let workspaces = crate::remote::workspace_summaries(&self.workspaces, |id| {
                    let tracker = self.agent_trackers.get(&id)?;
                    Some(agent_report(tracker, names.get(&id)))
                });
                orbit_host::remote::resumed(workspaces, sid)
            }
            Err(code) => vec![refused(workspace_id, id, code)],
        };
        // Numa tarefa só: a lista chega antes do aviso de que a aba abriu.
        self.run_remote_background(device_id, move || replies)
    }

    /// Programa do agente, procurando de novo se ele foi instalado com o Orbit aberto.
    fn agent_binary(&mut self, kind: AgentKind) -> Option<PathBuf> {
        let find = |app: &Self| {
            app.detected_agents
                .iter()
                .find(|a| a.kind == kind)
                .and_then(|a| a.resolved_path.clone())
        };
        find(self).or_else(|| {
            self.rescan_agents();
            find(self)
        })
    }

    /// Guarda a conversa que a aba está usando. `status` é a linha de status, que no Antigravity
    /// traz também o título e a pasta.
    pub(super) fn note_conversation(
        &mut self,
        sid: SessionId,
        found: Option<String>,
        status: Option<&StatusSnapshot>,
    ) {
        let Some(id) = found.filter(|id| agent_conversations::valid_id(id)) else {
            return;
        };
        let Some(session) = self.session_mut(sid) else {
            return;
        };
        let Some(kind) = session.agent_kind else {
            return;
        };
        let cwd = session.cwd.clone();
        let stored =
            (!agent_resume::takes_tab_id(kind) || id != sid.to_string()).then(|| id.clone());
        if session.conversation != stored {
            session.conversation = stored;
            if kind == AgentKind::Claude {
                // Os leitores estão presos ao transcript da conversa anterior.
                self.usage_readers.remove(&sid);
                if self.agent_flow.as_ref().is_some_and(|p| p.sid == sid) {
                    self.agent_flow = None;
                }
            }
            self.persist_state();
        }
        if kind != AgentKind::Agy {
            return;
        }
        let Some((status, title)) = status.and_then(|s| Some((s, s.conversation_title.clone()?)))
        else {
            return;
        };
        let version = (
            id.clone(),
            title.clone(),
            status.tokens.map_or(0, |t| t.total()),
        );
        if self.seen_conversations.get(&sid) == Some(&version) {
            return;
        }
        let _ = agent_conversations::remember_seen(
            self.storage.config_dir(),
            SeenConversation {
                id,
                cwd: status.cwd.as_ref().map_or(cwd, PathBuf::from),
                title,
                updated: Utc::now(),
            },
        );
        self.seen_conversations.insert(sid, version);
    }
}
