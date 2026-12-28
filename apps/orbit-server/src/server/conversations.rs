//! Old conversations of this server's agents, requested by a phone: the list, the search and the
//! resume. Files are read outside the main loop, which only opens the session of what was found.

use orbit_core::agent_conversations::{self, Conversation, Sources};
use orbit_core::remote::conversation_errors as errors;
use orbit_core::remote_conversations::{self, Access, Search, Searches};
use orbit_core::AgentStatus;

use super::*;

/// Letters of the conversation name that become the tab name.
const TITLE_CHARS: usize = 60;

#[derive(Debug, Default)]
pub(super) struct PhoneConversations {
    searches: Searches,
    /// Found (or not) in the files, waiting for the main loop.
    found: Arc<Mutex<Vec<Resume>>>,
}

/// A conversation a phone asked to resume.
#[derive(Debug, Clone)]
struct Resume {
    device_id: String,
    workspace_id: String,
    id: String,
    skip_permissions: bool,
    conversation: Option<Conversation>,
}

impl ServerSession {
    /// CLI conversation in this session, if the server knows it.
    fn cli_conversation(&self) -> Option<(AgentKind, String)> {
        let kind = self.agent_kind?;
        let own = agent_resume::takes_tab_id(kind).then(|| self.id.to_string());
        Some((kind, self.conversation.clone().or(own)?))
    }
}

impl RuntimeCore {
    /// The session agent is running. After it exits, the session stays in the list.
    fn agent_alive(&self, sid: SessionId) -> bool {
        self.host.contains(sid)
            && self
                .trackers
                .get(&sid)
                .is_some_and(|t| t.status() != AgentStatus::Exited)
    }

    /// A phone only sees the conversations of the projects and of what `allowed_roots` allows: that
    /// is where it can already open an agent.
    fn conversation_access(&self, workspace_id: &str) -> Option<Access> {
        let cwd = self.workspace_cwd(workspace_id)?;
        let folders: Vec<PathBuf> = self.workspaces.iter().map(|w| w.path.clone()).collect();
        let roots = folders
            .iter()
            .chain(&self.config.allowed_roots)
            .cloned()
            .collect();
        Some(Access {
            cwd,
            sources: Sources::detect(&self.state_dir, folders),
            open: self
                .workspaces
                .iter()
                .flat_map(|w| &w.sessions)
                .filter(|s| self.agent_alive(s.id))
                .filter_map(ServerSession::cli_conversation)
                .collect(),
            roots: Some(roots),
        })
    }

    pub(super) fn list_conversations(
        &self,
        handle: DesktopHandle,
        device_id: String,
        workspace_id: String,
        query: String,
        everywhere: bool,
    ) {
        let access = self.conversation_access(&workspace_id);
        let stale = self.conversations.searches.begin(&device_id);
        let search = Search {
            workspace_id,
            query,
            everywhere,
        };
        tokio::spawn(async move {
            let reply = match access {
                Some(access) => tokio::task::spawn_blocking(move || {
                    remote_conversations::list(&access, search, &stale)
                })
                .await
                .unwrap_or_else(|_| {
                    Some(RemoteMessage::Error {
                        code: error_codes::INTERNAL_ERROR.to_string(),
                        message: "Task failed.".to_string(),
                    })
                }),
                None => Some(ws_not_found()),
            };
            if let Some(reply) = reply {
                let _ = handle.send(&device_id, reply).await;
            }
        });
    }

    /// Stores the conversation the agent says is in this session.
    pub(super) fn note_conversation(&mut self, sid: SessionId, id: String) {
        let found = (id != sid.to_string()).then_some(id);
        let session = self
            .workspaces
            .iter_mut()
            .flat_map(|w| &mut w.sessions)
            .find(|s| {
                s.id == sid
                    && s.agent_kind.is_some_and(|kind| {
                        agent_resume::takes_tab_id(kind) || kind == AgentKind::OpenCode
                    })
            });
        if let Some(session) = session.filter(|s| s.conversation != found) {
            session.conversation = found;
            self.dirty = true;
        }
    }

    /// The session conversation, for the phone's Conversation view.
    pub(super) fn read_chat(
        &self,
        handle: DesktopHandle,
        device_id: String,
        session_id: String,
        revision: Option<String>,
    ) {
        let sources = Sources::detect(&self.state_dir, Vec::new());
        let conversation = session_id
            .parse::<SessionId>()
            .ok()
            .and_then(|sid| {
                self.workspaces
                    .iter()
                    .flat_map(|w| &w.sessions)
                    .find(|s| s.id == sid)
            })
            .and_then(ServerSession::cli_conversation);
        tokio::spawn(async move {
            let reply = tokio::task::spawn_blocking(move || {
                agent_conversations::chat::for_phone(
                    &sources,
                    session_id,
                    conversation,
                    revision.as_deref(),
                )
            })
            .await;
            if let Ok(reply) = reply {
                let _ = handle.send(&device_id, reply).await;
            }
        });
    }

    /// Looks up the conversation in the files; [`Self::drain_resumes`] opens the session.
    pub(super) fn find_conversation(
        &self,
        device_id: String,
        workspace_id: String,
        id: String,
        skip_permissions: bool,
    ) {
        let access = self.conversation_access(&workspace_id);
        let found = Arc::clone(&self.conversations.found);
        tokio::task::spawn_blocking(move || {
            let conversation = access.and_then(|access| remote_conversations::find(&access, &id));
            let mut found = found.lock().unwrap_or_else(|e| e.into_inner());
            found.push(Resume {
                device_id,
                workspace_id,
                id,
                skip_permissions,
                conversation,
            });
        });
    }

    pub(super) fn drain_resumes(&mut self) -> Vec<(String, RemoteMessage)> {
        let found = {
            let mut found = self
                .conversations
                .found
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *found)
        };
        let mut outbound = Vec::new();
        for resume in found {
            // Revoked or disconnected while the files were being read.
            if !self.proto.is_connected(&resume.device_id) {
                continue;
            }
            let replies = match self.resume(&resume) {
                Ok(sid) => orbit_host::remote::resumed(self.workspace_summaries(), sid),
                Err(code) => vec![RemoteMessage::ConversationRefused {
                    workspace_id: resume.workspace_id,
                    id: resume.id,
                    code: code.to_string(),
                }],
            };
            outbound.extend(replies.into_iter().map(|m| (resume.device_id.clone(), m)));
        }
        outbound
    }

    /// Session with the conversation: the one that already has it, or a new one in the project of
    /// its folder.
    fn resume(&mut self, resume: &Resume) -> Result<SessionId, &'static str> {
        let requested = resume
            .workspace_id
            .parse::<WorkspaceId>()
            .ok()
            .filter(|id| self.workspaces.iter().any(|w| w.id == *id))
            .ok_or(errors::WORKSPACE)?;
        let conversation = resume.conversation.as_ref().ok_or(errors::GONE)?;
        let (kind, cwd) = (conversation.agent, conversation.cwd.clone());
        if !cwd.is_dir() {
            return Err(errors::FOLDER);
        }
        let wanted = (kind, conversation.id.clone());
        let open = self
            .workspaces
            .iter()
            .flat_map(|w| &w.sessions)
            .find(|s| s.cli_conversation().as_ref() == Some(&wanted))
            .map(|s| s.id);
        if let Some(sid) = open.filter(|sid| self.agent_alive(*sid)) {
            return Ok(sid);
        }
        if !self.available(kind) {
            return Err(errors::AGENT);
        }
        // The agent of that session exited: the new one takes its place.
        if let Some(sid) = open {
            self.forget_session(sid);
            self.proto.remove_session(&sid.to_string());
        }
        self.check_session_limit().map_err(|_| errors::LIMIT)?;
        let workspace = self
            .workspaces
            .iter()
            .filter(|w| agent_conversations::is_within(&cwd, &w.path))
            .max_by_key(|w| w.path.as_os_str().len())
            .map_or(requested, |w| w.id);
        // In Claude Code the session uses the conversation id, if it is free: that is how it comes
        // back after the server restarts.
        let own = (kind == AgentKind::Claude)
            .then(|| conversation.id.parse::<SessionId>().ok())
            .flatten()
            .filter(|id| !self.workspaces.iter().any(|w| w.has_session(*id)));
        let (session_id, stored) = match own {
            Some(id) => (id, None),
            None => (SessionId::new_v4(), Some(conversation.id.clone())),
        };
        for ws in &mut self.workspaces {
            // One that did not open at start and was kept would come back twice on the next one.
            ws.unrestored.retain(|s| s.id != session_id);
        }
        self.session_counter += 1;
        self.spawn_agent_session(
            workspace,
            session_id,
            title_of(conversation),
            kind,
            LaunchMode::Restore,
            stored,
            StartOptions {
                skip_permissions: resume.skip_permissions,
                model: None,
            },
            cwd,
            (GridSize::DEFAULT.cols, GridSize::DEFAULT.rows),
            None,
        )
        .map_err(|err| {
            warn!(%err, "conversation not resumed");
            errors::START
        })?;
        self.access_log.record(
            "resume_conversation",
            &format!(
                "ws={workspace} session={session_id} kind={} skip_permissions={}",
                kind.id(),
                resume.skip_permissions
            ),
        );
        Ok(session_id)
    }

    fn available(&self, kind: AgentKind) -> bool {
        self.detected_agents
            .iter()
            .any(|a| a.kind == kind && a.is_available())
    }
}

impl ServerWorkspace {
    fn has_session(&self, id: SessionId) -> bool {
        self.sessions.iter().any(|s| s.id == id)
    }
}

/// Tab name: here it does not follow the conversation, and several identical "claude" tabs say
/// nothing.
fn title_of(conversation: &Conversation) -> String {
    let mut chars = conversation.title.chars();
    let title: String = chars.by_ref().take(TITLE_CHARS).collect();
    if chars.next().is_some() {
        format!("{}…", title.trim_end())
    } else {
        title
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::tests::{boot, drain_until, fake_agent, temp_dir};
    use super::*;

    const ID: &str = "11111111-2222-4333-8444-555555555555";

    fn talk(agent: AgentKind, cwd: &Path) -> Conversation {
        Conversation {
            agent,
            id: ID.to_string(),
            cwd: cwd.to_path_buf(),
            title: "Arrume o checkout ".repeat(6),
            last_prompt: None,
            branch: None,
            updated: Utc::now(),
            file: None,
        }
    }

    fn asked(core: &mut RuntimeCore, conversation: Option<Conversation>) -> Vec<RemoteMessage> {
        core.conversations.found.lock().unwrap().push(Resume {
            device_id: "phone".to_string(),
            workspace_id: core.workspaces[0].id.to_string(),
            id: "x".to_string(),
            skip_permissions: false,
            conversation,
        });
        core.drain_resumes().into_iter().map(|(_, m)| m).collect()
    }

    fn started(replies: &[RemoteMessage]) -> SessionId {
        let [RemoteMessage::Workspaces { workspaces }, RemoteMessage::SessionStarted { session_id }] =
            replies
        else {
            panic!("did not open: {replies:?}");
        };
        let mut sessions = workspaces.iter().flat_map(|w| &w.sessions);
        assert!(sessions.any(|s| s.id == *session_id));
        session_id.parse().unwrap()
    }

    fn code(replies: &[RemoteMessage]) -> &str {
        let [RemoteMessage::ConversationRefused { code, .. }] = replies else {
            panic!("expected a refusal: {replies:?}");
        };
        code
    }

    #[test]
    fn the_conversation_follows_what_claude_says_is_in_the_session() {
        let base = temp_dir("follow");
        let project = base.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let (script, _) = fake_agent(&base);
        let mut core = boot(&base, &project);
        core.detected_agents = vec![DetectedAgent::new(AgentKind::Claude, Some(script))];
        core.proto.device_connected("phone".to_string());
        let sid = started(&asked(&mut core, Some(talk(AgentKind::Claude, &project))));
        let known = |core: &RuntimeCore| {
            let mut sessions = core.workspaces.iter().flat_map(|w| &w.sessions);
            sessions.find(|s| s.id == sid).unwrap().cli_conversation()
        };
        // `/clear` opened another conversation in the same session, and `/resume` went back to its
        // own.
        for id in ["99999999-2222-4333-8444-555555555555", &sid.to_string()] {
            core.dirty = false;
            core.apply_hook_event(HookEvent::Conversation {
                session: sid,
                id: id.to_string(),
            });
            assert_eq!(known(&core), Some((AgentKind::Claude, id.to_string())));
            assert!(core.dirty);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_conversation_opens_once_and_comes_back_after_a_restart() {
        let base = temp_dir("resume");
        let project = base.join("project");
        std::fs::create_dir_all(project.join("api")).unwrap();
        let (script, _) = fake_agent(&base);
        let mut core = boot(&base, &project);
        core.detected_agents = [AgentKind::Claude, AgentKind::Codex]
            .map(|kind| DetectedAgent::new(kind, Some(script.clone())))
            .to_vec();
        let claude = talk(AgentKind::Claude, &project.join("api"));

        // Whoever asked is already gone: nothing opens.
        assert!(asked(&mut core, Some(claude.clone())).is_empty());
        assert_eq!(core.total_sessions(), 0);
        core.proto.device_connected("phone".to_string());

        // Claude keeps the conversation id; a second request finds the same session.
        let sid = started(&asked(&mut core, Some(claude.clone())));
        assert_eq!(sid.to_string(), ID);
        assert_eq!(started(&asked(&mut core, Some(claude.clone()))), sid);
        assert_eq!(core.total_sessions(), 1);
        let session = &core.workspaces[0].sessions[0];
        assert_eq!(session.cwd, project.join("api"));
        assert_eq!(session.title.chars().count(), TITLE_CHARS + 1);
        assert!(session.title.ends_with('…'));

        // Codex picks its own ids, so the session remembers which one it resumed.
        let other = started(&asked(&mut core, Some(talk(AgentKind::Codex, &project))));
        assert_ne!(other, sid);
        core.persist_all();
        let saved = load_sessions(&core.state_dir);
        let stored: Vec<_> = saved.workspaces[0]
            .sessions
            .iter()
            .map(|s| s.conversation.as_deref())
            .collect();
        assert_eq!(stored, [None, Some(ID)]);

        // The agent exited: asking again opens it once more, in place of that one.
        core.trackers.get_mut(&sid).unwrap().on_exit();
        assert_eq!(started(&asked(&mut core, Some(claude))), sid);
        assert_eq!(core.total_sessions(), 2);
        drain_until(&mut core, "agent back", |core| {
            core.agent_alive(sid) && core.emulators[&sid].screen_snapshot(5).contains("ready>")
        });
        core.host.close_all();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn says_why_a_conversation_does_not_continue() {
        let base = temp_dir("refuse");
        let project = base.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let mut core = boot(&base, &project);
        core.proto.device_connected("phone".to_string());
        let claude = talk(AgentKind::Claude, &project);
        assert_eq!(code(&asked(&mut core, None)), errors::GONE);
        let moved = talk(AgentKind::Claude, &base.join("deleted"));
        assert_eq!(code(&asked(&mut core, Some(moved))), errors::FOLDER);
        assert_eq!(code(&asked(&mut core, Some(claude.clone()))), errors::AGENT);
        let (script, _) = fake_agent(&base);
        core.detected_agents = vec![DetectedAgent::new(AgentKind::Claude, Some(script))];
        core.config.max_sessions = Some(1);
        let ws = core.workspaces[0].id;
        ServerBackend { core: &mut core }
            .open_shell(ws, None, None)
            .expect("open the shell");
        assert_eq!(code(&asked(&mut core, Some(claude))), errors::LIMIT);

        // Only the project folders and those in `allowed_roots`.
        let access = core.conversation_access(&ws.to_string()).unwrap();
        assert_eq!(access.roots, Some(vec![project.clone(), base.clone()]));
        core.host.close_all();
        let _ = std::fs::remove_dir_all(&base);
    }
}
