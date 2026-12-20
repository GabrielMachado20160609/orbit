//! Motor headless do `orbit-server`:
//! - `SessionHost` (PTYs) + `TerminalEmulator` + `AgentStateMachine` por sessao;
//! - conexao de saida ao `orbit-relay` via `DesktopHandle` com reconexao exponencial (1s..30s);
//! - protocolo v2 via `orbit_host::remote::dispatch_or_passthrough` + extensoes Fase 4 (arquivos, Git, notas);
//! - persistencia de `sessions.json` e `scrollback/` a cada 30s, ao mudar e em SIGTERM.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::Utc;
use orbit_core::agent::{detect_agents, DetectedAgent};
use orbit_core::agent_options::{AgentRunOptions, ClaudeDefaults};
use orbit_core::agent_resume::LaunchMode;
use orbit_core::remote::{
    capabilities, error_codes, validate_allowed_path, RemoteAgentStatus, RemoteMessage,
    RemoteSessionKind, RemoteSessionSummary, RemoteWorkspaceSummary,
};
use orbit_core::{AgentKind, SessionId, SessionKind, WorkspaceId};
use orbit_host::remote::{
    dispatch_or_passthrough, DispatchOutcome, HostBackend, RemoteProtocolState,
};
use orbit_host::spec::{builtin_agent_spec, shell_spec, BuiltinAgentLaunch};
use orbit_host::SessionHost;
use orbit_pty::PtyEvent;
use orbit_remote_client::{DesktopEvent, DesktopHandle, DesktopIdentity, PairedDevice, PushReason};
use orbit_term::{GridSize, TermEvent, TerminalEmulator};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};
use tracing::{info, warn};

use crate::config::ServerConfig;
use crate::control::{ControlRequest, ControlResponse};
use crate::security::AccessLog;
use crate::state::{
    load_devices, load_or_create_identity, load_scrollback, load_sessions, save_devices,
    save_scrollbacks, save_sessions, PersistedServerState, PersistedSession, PersistedWorkspace,
};

const DEFAULT_SCROLLBACK: usize = 10_000;
const SNAPSHOT_HISTORY: usize = 200;
const MAX_BACKOFF_SECS: u64 = 30;
const DRAIN_INTERVAL_MS: u64 = 25;
const PERSIST_INTERVAL_SECS: u64 = 30;

#[derive(Debug, Clone)]
struct ServerSession {
    id: SessionId,
    title: String,
    kind: SessionKind,
    agent_kind: Option<AgentKind>,
    skip_permissions: bool,
    cwd: PathBuf,
    cols: u16,
    rows: u16,
}

#[derive(Debug, Clone)]
struct ServerWorkspace {
    id: WorkspaceId,
    name: String,
    path: PathBuf,
    linked_vaults: Vec<PathBuf>,
    sessions: Vec<ServerSession>,
}

struct RuntimeCore {
    config: ServerConfig,
    state_dir: PathBuf,
    identity: DesktopIdentity,
    devices: Vec<PairedDevice>,
    access_log: AccessLog,
    host: SessionHost,
    emulators: HashMap<SessionId, TerminalEmulator>,
    trackers: HashMap<SessionId, orbit_core::AgentStateMachine>,
    workspaces: Vec<ServerWorkspace>,
    proto: RemoteProtocolState,
    detected_agents: Vec<DetectedAgent>,
    pushed_status: HashMap<String, RemoteAgentStatus>,
    session_counter: usize,
    dirty: bool,
    started_at: Instant,
}

impl RuntimeCore {
    fn boot(config: ServerConfig, state_dir: PathBuf) -> Result<Self, String> {
        let identity = load_or_create_identity(&state_dir)?;
        let devices = load_devices(&state_dir)?;
        let access_log = AccessLog::new(&state_dir);
        let detected_agents = detect_agents();

        let mut core = Self {
            config,
            state_dir,
            identity,
            devices,
            access_log,
            host: SessionHost::new(),
            emulators: HashMap::new(),
            trackers: HashMap::new(),
            workspaces: Vec::new(),
            proto: RemoteProtocolState::new(),
            detected_agents,
            pushed_status: HashMap::new(),
            session_counter: 0,
            dirty: false,
            started_at: Instant::now(),
        };
        core.restore_workspaces_and_sessions();
        Ok(core)
    }

    fn restore_workspaces_and_sessions(&mut self) {
        let persisted = load_sessions(&self.state_dir);
        for pws in persisted.workspaces {
            if !pws.path.is_dir() {
                continue;
            }
            let ws = ServerWorkspace {
                id: pws.id,
                name: pws.name,
                path: pws.path,
                linked_vaults: pws.linked_vaults,
                sessions: Vec::new(),
            };
            self.workspaces.push(ws);
            for ps in pws.sessions {
                let cwd = if ps.cwd.is_dir() {
                    ps.cwd
                } else {
                    self.workspaces
                        .iter()
                        .find(|w| w.id == pws.id)
                        .map(|w| w.path.clone())
                        .unwrap_or_else(|| PathBuf::from("."))
                };
                let size = (ps.cols.clamp(20, 500), ps.rows.clamp(5, 200));
                let restored_ansi = load_scrollback(&self.state_dir, ps.id);
                let ok = match (ps.kind, ps.agent_kind) {
                    (SessionKind::Agent, Some(kind)) => self
                        .spawn_agent_session(
                            pws.id,
                            ps.id,
                            ps.title.clone(),
                            kind,
                            LaunchMode::Restore,
                            ps.skip_permissions,
                            cwd,
                            size,
                            restored_ansi.as_deref(),
                        )
                        .is_ok(),
                    _ => self
                        .spawn_shell_session(
                            pws.id,
                            ps.id,
                            ps.title.clone(),
                            cwd,
                            size,
                            restored_ansi.as_deref(),
                        )
                        .is_ok(),
                };
                if ok {
                    self.session_counter += 1;
                }
            }
        }

        // Garante que todos os [[workspace]] declarados em config.toml existam.
        let configured = self.config.workspaces.clone();
        for wcfg in configured {
            if !wcfg.path.is_dir() {
                warn!(path = %wcfg.path.display(), "workspace configurado nao existe");
                continue;
            }
            let canon = std::fs::canonicalize(&wcfg.path).unwrap_or_else(|_| wcfg.path.clone());
            let exists = self.workspaces.iter().any(|w| {
                std::fs::canonicalize(&w.path).unwrap_or_else(|_| w.path.clone()) == canon
            });
            if !exists {
                self.workspaces.push(ServerWorkspace {
                    id: WorkspaceId::new_v4(),
                    name: wcfg.name,
                    path: wcfg.path,
                    linked_vaults: wcfg.linked_vaults,
                    sessions: Vec::new(),
                });
                self.dirty = true;
            }
        }
    }

    fn total_sessions(&self) -> usize {
        self.workspaces.iter().map(|w| w.sessions.len()).sum()
    }

    fn check_session_limit(&self) -> Result<(), String> {
        if let Some(max) = self.config.effective_max_sessions() {
            if self.total_sessions() >= max {
                return Err(format!("Limite de {max} sessoes simultaneas atingido."));
            }
        }
        Ok(())
    }

    fn spawn_shell_session(
        &mut self,
        workspace_id: WorkspaceId,
        session_id: SessionId,
        title: String,
        cwd: PathBuf,
        size: (u16, u16),
        initial_scrollback: Option<&str>,
    ) -> Result<(), String> {
        let spec = shell_spec(
            cwd.clone(),
            self.config.default_shell.as_deref(),
            Vec::new(),
            size,
        )
        .with_shell_integration(false);
        self.host
            .spawn_shell(session_id, spec)
            .map_err(|e| format!("Falha ao abrir shell: {e}"))?;
        let mut emu = TerminalEmulator::new(size.0, size.1, DEFAULT_SCROLLBACK);
        if let Some(ansi) = initial_scrollback {
            emu.feed(ansi.as_bytes());
        }
        self.emulators.insert(session_id, emu);
        if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == workspace_id) {
            ws.sessions.push(ServerSession {
                id: session_id,
                title,
                kind: SessionKind::Shell,
                agent_kind: None,
                skip_permissions: false,
                cwd,
                cols: size.0,
                rows: size.1,
            });
        }
        self.dirty = true;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_agent_session(
        &mut self,
        workspace_id: WorkspaceId,
        session_id: SessionId,
        title: String,
        kind: AgentKind,
        mode: LaunchMode,
        skip_permissions: bool,
        cwd: PathBuf,
        size: (u16, u16),
        initial_scrollback: Option<&str>,
    ) -> Result<(), String> {
        let binary_path = self
            .detected_agents
            .iter()
            .find(|a| a.kind == kind && a.is_available())
            .and_then(|a| a.resolved_path.clone())
            .ok_or_else(|| {
                format!(
                    "Agente {} nao instalado neste servidor.",
                    kind.display_name()
                )
            })?;
        let claude_defaults = ClaudeDefaults {
            skip_permissions,
            ..Default::default()
        };
        let opts = AgentRunOptions::default();
        let current_path = std::env::var("PATH").ok();
        let vaults = self.vaults_for_workspace(workspace_id);
        let mut spec = builtin_agent_spec(BuiltinAgentLaunch {
            session_id,
            kind,
            mode,
            binary_path,
            cwd: cwd.clone(),
            options: Some(&opts),
            claude_defaults: &claude_defaults,
            status_line_args: Vec::new(),
            vaults: &vaults,
            vault_context: None,
            session_env: Vec::new(),
            current_path: current_path.as_deref(),
            size,
        });
        // Para Codex, respeita tambem a escolha de pular permissoes quando solicitado.
        if skip_permissions && kind == AgentKind::Codex {
            spec.args.push("--full-auto".to_string());
        }
        self.host
            .spawn_agent(session_id, spec)
            .map_err(|e| format!("Falha ao abrir agente {}: {e}", kind.display_name()))?;
        let mut emu = TerminalEmulator::new(size.0, size.1, DEFAULT_SCROLLBACK);
        if let Some(ansi) = initial_scrollback {
            emu.feed(ansi.as_bytes());
        }
        self.emulators.insert(session_id, emu);
        self.trackers.insert(
            session_id,
            orbit_core::AgentStateMachine::new(kind, Utc::now()),
        );
        if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == workspace_id) {
            ws.sessions.push(ServerSession {
                id: session_id,
                title,
                kind: SessionKind::Agent,
                agent_kind: Some(kind),
                skip_permissions,
                cwd,
                cols: size.0,
                rows: size.1,
            });
        }
        self.dirty = true;
        Ok(())
    }

    fn vaults_for_workspace(&self, workspace_id: WorkspaceId) -> Vec<PathBuf> {
        self.workspaces
            .iter()
            .find(|w| w.id == workspace_id)
            .filter(|w| !w.linked_vaults.is_empty())
            .map(|w| w.linked_vaults.clone())
            .unwrap_or_else(|| self.config.vaults.clone())
    }

    fn workspace_cwd(&self, workspace_id: &str) -> Option<PathBuf> {
        let id = workspace_id.parse::<WorkspaceId>().ok()?;
        self.workspaces
            .iter()
            .find(|w| w.id == id)
            .map(|w| w.path.clone())
    }

    fn persist_all(&mut self) {
        let persisted = PersistedServerState {
            version: 1,
            workspaces: self
                .workspaces
                .iter()
                .map(|w| PersistedWorkspace {
                    id: w.id,
                    name: w.name.clone(),
                    path: w.path.clone(),
                    linked_vaults: w.linked_vaults.clone(),
                    sessions: w
                        .sessions
                        .iter()
                        .map(|s| {
                            let (cols, rows) = self
                                .emulators
                                .get(&s.id)
                                .map(|e| {
                                    let sz = e.size();
                                    (sz.cols, sz.rows)
                                })
                                .unwrap_or((s.cols, s.rows));
                            PersistedSession {
                                id: s.id,
                                title: s.title.clone(),
                                kind: s.kind,
                                agent_kind: s.agent_kind,
                                skip_permissions: s.skip_permissions,
                                cwd: s.cwd.clone(),
                                cols,
                                rows,
                            }
                        })
                        .collect(),
                })
                .collect(),
        };
        if let Err(err) = save_sessions(&self.state_dir, &persisted) {
            warn!(%err, "falha ao persistir sessions.json");
        }
        let scrollbacks: Vec<(SessionId, String)> = self
            .emulators
            .iter()
            .filter_map(|(&id, emu)| emu.scrollback_ansi(DEFAULT_SCROLLBACK).map(|s| (id, s)))
            .collect();
        let keep: Vec<SessionId> = self.emulators.keys().copied().collect();
        save_scrollbacks(&self.state_dir, &scrollbacks, &keep);
        self.dirty = false;
    }

    fn drain_ptys(&mut self) -> (Vec<(String, RemoteMessage)>, Vec<PushReason>) {
        let now = Utc::now();
        let mut outbound = Vec::new();
        let mut pushes = Vec::new();
        for (sid, events) in self.host.drain() {
            let sid_str = sid.to_string();
            for event in events {
                match event {
                    PtyEvent::Output(bytes, _) => {
                        let size = if let Some(emu) = self.emulators.get_mut(&sid) {
                            emu.feed(&bytes);
                            for term_ev in emu.drain_events() {
                                if let TermEvent::PtyWrite(reply) = term_ev {
                                    let _ = self.host.write(sid, &reply);
                                    if let Some(tracker) = self.trackers.get_mut(&sid) {
                                        tracker.on_pty_write(&reply, now);
                                    }
                                }
                            }
                            let sz = emu.size();
                            (sz.cols, sz.rows)
                        } else {
                            (GridSize::DEFAULT.cols, GridSize::DEFAULT.rows)
                        };
                        if let Some(tracker) = self.trackers.get_mut(&sid) {
                            tracker.on_output(&bytes, now);
                        }
                        outbound.extend(self.proto.publish_terminal_output(&sid_str, &bytes, size));
                    }
                    PtyEvent::Exited => {
                        if let Some(tracker) = self.trackers.get_mut(&sid) {
                            tracker.on_exit();
                        }
                    }
                    _ => {}
                }
            }
        }
        // Tick dos trackers de agentes para detectar WaitingInput e enviar push/AgentStatus.
        let sids: Vec<SessionId> = self.trackers.keys().copied().collect();
        for sid in sids {
            if let Some(tracker) = self.trackers.get_mut(&sid) {
                let _ = tracker.tick(now);
                let status = RemoteAgentStatus::from(tracker.status());
                let sid_str = sid.to_string();
                outbound.extend(
                    self.proto
                        .status_notifications(&sid_str, status, |_, _| true),
                );
                let prev = self.pushed_status.insert(sid_str, status);
                if let Some(prev) = prev {
                    if prev != status {
                        match status {
                            RemoteAgentStatus::AwaitingInput
                            | RemoteAgentStatus::AwaitingApproval => {
                                pushes.push(PushReason::AwaitingInput);
                            }
                            RemoteAgentStatus::Done | RemoteAgentStatus::Error => {
                                pushes.push(PushReason::Done);
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        (outbound, pushes)
    }
}

struct ServerBackend<'a> {
    core: &'a mut RuntimeCore,
}

impl HostBackend for ServerBackend<'_> {
    fn device_name(&self) -> String {
        self.core.config.server_name.clone()
    }

    fn capabilities(&self) -> Vec<String> {
        vec![
            capabilities::SERVER.to_string(),
            capabilities::RESIZE.to_string(),
            capabilities::OPEN_SHELL.to_string(),
            capabilities::CLOSE_SESSION.to_string(),
            capabilities::CREATE_WORKSPACE.to_string(),
            capabilities::AGENT_PERMISSIONS.to_string(),
            capabilities::ACCESS_LOG.to_string(),
            capabilities::FILES.to_string(),
            capabilities::GIT.to_string(),
            capabilities::NOTES.to_string(),
        ]
    }

    fn workspaces(&self) -> Vec<RemoteWorkspaceSummary> {
        self.core
            .workspaces
            .iter()
            .map(|w| RemoteWorkspaceSummary {
                id: w.id.to_string(),
                name: w.name.clone(),
                path: w.path.display().to_string(),
                sessions: w
                    .sessions
                    .iter()
                    .map(|s| RemoteSessionSummary {
                        id: s.id.to_string(),
                        title: s.title.clone(),
                        kind: RemoteSessionKind::from(s.kind),
                        status: self
                            .core
                            .trackers
                            .get(&s.id)
                            .map(|t| RemoteAgentStatus::from(t.status()))
                            .unwrap_or_else(|| {
                                if self.core.host.contains(s.id) {
                                    RemoteAgentStatus::Idle
                                } else {
                                    RemoteAgentStatus::Done
                                }
                            }),
                    })
                    .collect(),
            })
            .collect()
    }

    fn session_running(&self, id: SessionId) -> bool {
        self.core.host.contains(id)
    }

    fn snapshot(&self, id: SessionId) -> (String, (u16, u16)) {
        self.core
            .emulators
            .get(&id)
            .map(|emu| {
                let sz = emu.size();
                (emu.screen_snapshot(SNAPSHOT_HISTORY), (sz.cols, sz.rows))
            })
            .unwrap_or_else(|| {
                (
                    String::new(),
                    (GridSize::DEFAULT.cols, GridSize::DEFAULT.rows),
                )
            })
    }

    fn write(&mut self, id: SessionId, bytes: &[u8]) {
        if let Some(tracker) = self.core.trackers.get_mut(&id) {
            tracker.on_user_input();
        }
        let _ = self.core.host.write(id, bytes);
    }

    fn start_agent(
        &mut self,
        workspace: WorkspaceId,
        kind: AgentKind,
        prompt: &str,
    ) -> Result<SessionId, String> {
        self.start_agent_with_options(workspace, kind, prompt, false)
    }

    fn start_agent_with_options(
        &mut self,
        workspace: WorkspaceId,
        kind: AgentKind,
        prompt: &str,
        skip_permissions: bool,
    ) -> Result<SessionId, String> {
        self.core.check_session_limit()?;
        let cwd = self
            .core
            .workspaces
            .iter()
            .find(|w| w.id == workspace)
            .map(|w| w.path.clone())
            .ok_or_else(|| "The requested workspace does not exist.".to_string())?;
        self.core.session_counter += 1;
        let session_id = SessionId::new_v4();
        let title = kind.tab_title().to_string();
        self.core.spawn_agent_session(
            workspace,
            session_id,
            title,
            kind,
            LaunchMode::New,
            skip_permissions,
            cwd,
            (GridSize::DEFAULT.cols, GridSize::DEFAULT.rows),
            None,
        )?;
        let prompt = prompt.trim();
        if !prompt.is_empty() {
            let _ = self
                .core
                .host
                .write(session_id, format!("{prompt}\r").as_bytes());
        }
        self.core.access_log.record(
            "start_agent",
            &format!(
                "ws={workspace} session={session_id} kind={} skip_permissions={skip_permissions}",
                kind.id()
            ),
        );
        Ok(session_id)
    }

    fn start_terminal(&mut self, workspace: WorkspaceId) -> Result<SessionId, String> {
        self.open_shell(workspace, None, None)
    }

    fn open_shell(
        &mut self,
        workspace: WorkspaceId,
        cols: Option<u16>,
        rows: Option<u16>,
    ) -> Result<SessionId, String> {
        self.core.check_session_limit()?;
        let cwd = self
            .core
            .workspaces
            .iter()
            .find(|w| w.id == workspace)
            .map(|w| w.path.clone())
            .ok_or_else(|| "The requested workspace does not exist.".to_string())?;
        self.core.session_counter += 1;
        let session_id = SessionId::new_v4();
        let title = format!("Shell {}", self.core.session_counter);
        let size = (
            cols.unwrap_or(GridSize::DEFAULT.cols).clamp(20, 500),
            rows.unwrap_or(GridSize::DEFAULT.rows).clamp(5, 200),
        );
        self.core
            .spawn_shell_session(workspace, session_id, title, cwd, size, None)?;
        self.core.access_log.record(
            "open_shell",
            &format!(
                "ws={workspace} session={session_id} size={}x{}",
                size.0, size.1
            ),
        );
        Ok(session_id)
    }

    fn resize(&mut self, id: SessionId, cols: u16, rows: u16) -> Result<(), String> {
        if let Some(res) = self.core.host.resize(id, cols, rows) {
            res.map_err(|e| format!("Falha ao redimensionar PTY: {e}"))?;
        }
        if let Some(emu) = self.core.emulators.get_mut(&id) {
            emu.resize(cols, rows);
        }
        if let Some(tracker) = self.core.trackers.get_mut(&id) {
            tracker.on_resize(Utc::now());
        }
        for ws in &mut self.core.workspaces {
            if let Some(s) = ws.sessions.iter_mut().find(|s| s.id == id) {
                s.cols = cols;
                s.rows = rows;
            }
        }
        Ok(())
    }

    fn close_session(&mut self, id: SessionId) -> Result<(), String> {
        self.core.host.close(id);
        self.core.emulators.remove(&id);
        self.core.trackers.remove(&id);
        for ws in &mut self.core.workspaces {
            ws.sessions.retain(|s| s.id != id);
        }
        self.core.dirty = true;
        self.core
            .access_log
            .record("close_session", &format!("session={id}"));
        Ok(())
    }

    fn create_workspace(&mut self, name: &str, path: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() || name.len() > 80 {
            return Err("Nome de workspace invalido.".to_string());
        }
        let canon = validate_allowed_path(path, &self.core.config.allowed_roots)?;
        if self
            .core
            .workspaces
            .iter()
            .any(|w| std::fs::canonicalize(&w.path).unwrap_or_else(|_| w.path.clone()) == canon)
        {
            return Err("Este workspace ja existe no servidor.".to_string());
        }
        let id = WorkspaceId::new_v4();
        self.core.workspaces.push(ServerWorkspace {
            id,
            name: name.to_string(),
            path: canon.clone(),
            linked_vaults: Vec::new(),
            sessions: Vec::new(),
        });
        self.core.dirty = true;
        self.core.access_log.record(
            "create_workspace",
            &format!("ws={id} name={name} path={}", canon.display()),
        );
        Ok(())
    }

    fn available_agents(&self) -> Vec<AgentKind> {
        self.core
            .detected_agents
            .iter()
            .filter(|a| a.is_available())
            .map(|a| a.kind)
            .collect()
    }

    fn access_log(&self, limit: usize) -> Vec<String> {
        self.core.access_log.tail(limit)
    }
}

/// Opcoes de execucao do servidor (usado pelo `main.rs` e por testes de integracao).
#[derive(Debug, Clone)]
pub struct RunOptions {
    pub config: ServerConfig,
    pub state_dir: PathBuf,
    pub socket_path: PathBuf,
    /// Testes podem rodar em containers/ambientes especiais; o CLI sempre exige `false`.
    pub skip_root_check: bool,
}

/// Roda o loop principal do `orbit-server` ate `shutdown` sinalizar encerramento.
pub async fn run_server(
    opts: RunOptions,
    mut shutdown: oneshot::Receiver<()>,
) -> Result<(), String> {
    if !opts.skip_root_check {
        crate::security::ensure_not_root()?;
    }
    opts.config.validate()?;
    let mut core = RuntimeCore::boot(opts.config.clone(), opts.state_dir.clone())?;

    #[cfg(unix)]
    let control_listener = crate::control::bind_control_socket(&opts.socket_path)?;
    #[cfg(unix)]
    let (ctrl_tx, mut ctrl_rx) =
        mpsc::unbounded_channel::<(ControlRequest, oneshot::Sender<ControlResponse>)>();

    #[cfg(unix)]
    let control_task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = control_listener.accept().await else {
                break;
            };
            let tx = ctrl_tx.clone();
            tokio::spawn(async move {
                let (reader, mut writer) = stream.into_split();
                let mut line = String::new();
                let mut br = BufReader::new(reader);
                if br.read_line(&mut line).await.is_err() || line.trim().is_empty() {
                    return;
                }
                let resp = match serde_json::from_str::<ControlRequest>(&line) {
                    Ok(req) => {
                        let (reply_tx, reply_rx) = oneshot::channel();
                        if tx.send((req, reply_tx)).is_ok() {
                            reply_rx.await.unwrap_or_else(|_| ControlResponse::Error {
                                message: "Servidor encerrado.".to_string(),
                            })
                        } else {
                            ControlResponse::Error {
                                message: "Servidor encerrado.".to_string(),
                            }
                        }
                    }
                    Err(e) => ControlResponse::Error {
                        message: format!("Requisicao invalida: {e}"),
                    },
                };
                if let Ok(mut out) = serde_json::to_string(&resp) {
                    out.push('\n');
                    let _ = writer.write_all(out.as_bytes()).await;
                }
            });
        }
    });

    info!(
        server_name = %core.config.server_name,
        relay_url = %core.config.relay_url,
        desktop_id = %core.identity.id(),
        socket = %opts.socket_path.display(),
        "orbit-server iniciado"
    );
    core.access_log.record(
        "start",
        &format!(
            "server={} desktop_id={}",
            core.config.server_name,
            core.identity.id()
        ),
    );

    let mut relay_handle: Option<DesktopHandle> = None;
    let mut relay_events: Option<mpsc::UnboundedReceiver<DesktopEvent>> = None;
    let mut reconnect_attempt: u32 = 0;
    let mut next_connect_at = Instant::now();

    let mut drain_tick = tokio::time::interval(Duration::from_millis(DRAIN_INTERVAL_MS));
    let mut persist_tick = tokio::time::interval(Duration::from_secs(PERSIST_INTERVAL_SECS));

    loop {
        if relay_handle.is_none() && Instant::now() >= next_connect_at {
            match DesktopHandle::connect(
                &core.config.relay_url,
                core.identity.clone(),
                core.devices.clone(),
            )
            .await
            {
                Ok((handle, rx)) => {
                    info!(relay = %core.config.relay_url, "conectado ao orbit-relay");
                    relay_handle = Some(handle);
                    relay_events = Some(rx);
                    reconnect_attempt = 0;
                }
                Err(err) => {
                    let wait = (1u64 << reconnect_attempt.min(5)).min(MAX_BACKOFF_SECS);
                    warn!(%err, wait_secs = wait, "falha ao conectar no relay; tentando novamente");
                    reconnect_attempt = reconnect_attempt.saturating_add(1);
                    next_connect_at = Instant::now() + Duration::from_secs(wait);
                }
            }
        }

        tokio::select! {
            _ = &mut shutdown => {
                info!("sinal de encerramento recebido; salvando sessoes e scrollbacks");
                break;
            }
            _ = drain_tick.tick() => {
                let (outbound, pushes) = core.drain_ptys();
                if let Some(handle) = relay_handle.as_ref() {
                    for (dev, msg) in outbound {
                        let _ = handle.send(&dev, msg).await;
                    }
                    if !pushes.is_empty() && !core.devices.is_empty() {
                        let ids: Vec<String> = core.devices.iter().map(|d| d.device_id.clone()).collect();
                        for reason in pushes {
                            let _ = handle.notify_push(ids.clone(), reason).await;
                        }
                    }
                }
                if core.dirty {
                    core.persist_all();
                }
            }
            _ = persist_tick.tick() => {
                core.persist_all();
            }
            Some((req, reply_tx)) = recv_ctrl(&mut ctrl_rx) => {
                let resp = handle_control_request(&mut core, relay_handle.as_ref(), req).await;
                let _ = reply_tx.send(resp);
            }
            Some(ev) = recv_relay_event(&mut relay_events) => {
                handle_relay_event(&mut core, &mut relay_handle, &mut relay_events, &mut next_connect_at, ev).await;
            }
        }
    }

    // Desligamento gracioso: salva sessoes e telas ANTES de fechar os PTYs.
    core.persist_all();
    core.host.close_all();
    if let Some(handle) = relay_handle.take() {
        let _ = handle.close().await;
    }
    core.access_log.record("stop", "graceful_shutdown");
    #[cfg(unix)]
    {
        control_task.abort();
        let _ = std::fs::remove_file(&opts.socket_path);
    }
    Ok(())
}

#[cfg(unix)]
async fn recv_ctrl(
    rx: &mut mpsc::UnboundedReceiver<(ControlRequest, oneshot::Sender<ControlResponse>)>,
) -> Option<(ControlRequest, oneshot::Sender<ControlResponse>)> {
    rx.recv().await
}

async fn recv_relay_event(
    rx: &mut Option<mpsc::UnboundedReceiver<DesktopEvent>>,
) -> Option<DesktopEvent> {
    match rx.as_mut() {
        Some(r) => r.recv().await,
        None => std::future::pending().await,
    }
}

async fn handle_control_request(
    core: &mut RuntimeCore,
    relay_handle: Option<&DesktopHandle>,
    req: ControlRequest,
) -> ControlResponse {
    match req {
        ControlRequest::Pair => {
            let Some(handle) = relay_handle else {
                return ControlResponse::Error {
                    message: "Servidor ainda nao esta conectado ao relay.".to_string(),
                };
            };
            match handle.request_pairing().await {
                Ok(offer) => {
                    core.access_log
                        .record("pair_offer", &format!("code={}", offer.code));
                    ControlResponse::Pair {
                        code: offer.code,
                        pairing_url: offer.pairing_url,
                        expires_at: offer.expires_at,
                    }
                }
                Err(e) => ControlResponse::Error {
                    message: format!("Falha ao gerar pareamento: {e}"),
                },
            }
        }
        ControlRequest::Devices => ControlResponse::Devices {
            devices: core.devices.clone(),
            connected: core.proto.connected_devices().iter().cloned().collect(),
        },
        ControlRequest::Revoke { device_id } => {
            let before = core.devices.len();
            core.devices.retain(|d| d.device_id != device_id);
            if core.devices.len() == before {
                return ControlResponse::Error {
                    message: format!("Dispositivo nao encontrado: {device_id}"),
                };
            }
            core.proto.device_disconnected(&device_id);
            let _ = save_devices(&core.state_dir, &core.devices);
            if let Some(handle) = relay_handle {
                let _ = handle.revoke_device(&device_id).await;
            }
            core.access_log
                .record("revoke", &format!("device={device_id}"));
            ControlResponse::Ok {
                message: format!("Dispositivo {device_id} revogado."),
            }
        }
        ControlRequest::Status => ControlResponse::Status {
            server_name: core.config.server_name.clone(),
            relay_url: core.config.relay_url.clone(),
            desktop_id: core.identity.id().to_string(),
            connected_to_relay: relay_handle.is_some(),
            workspaces: core.workspaces.len(),
            sessions: core.total_sessions(),
            connected_devices: core.proto.connected_count(),
            uptime_secs: core.started_at.elapsed().as_secs(),
        },
        ControlRequest::Log { lines } => ControlResponse::Log {
            lines: core.access_log.tail(lines.clamp(1, 500)),
        },
    }
}

async fn handle_relay_event(
    core: &mut RuntimeCore,
    relay_handle: &mut Option<DesktopHandle>,
    relay_events: &mut Option<mpsc::UnboundedReceiver<DesktopEvent>>,
    next_connect_at: &mut Instant,
    ev: DesktopEvent,
) {
    match ev {
        DesktopEvent::DevicePaired(device) => {
            core.devices.retain(|d| d.device_id != device.device_id);
            core.access_log.record(
                "pair",
                &format!("device={} name={}", device.device_id, device.name),
            );
            core.devices.push(device);
            if let Err(err) = save_devices(&core.state_dir, &core.devices) {
                warn!(%err, "falha ao salvar devices.json");
            }
        }
        DesktopEvent::DeviceConnected { device_id } => {
            core.proto.device_connected(device_id.clone());
            core.access_log
                .record("connect", &format!("device={device_id}"));
        }
        DesktopEvent::DeviceDisconnected { device_id } => {
            core.proto.device_disconnected(&device_id);
            core.access_log
                .record("disconnect", &format!("device={device_id}"));
        }
        DesktopEvent::MessageReceived { device_id, message } => {
            let mut proto = std::mem::take(&mut core.proto);
            let outcome = {
                let mut backend = ServerBackend { core };
                dispatch_or_passthrough(&mut backend, &mut proto, &device_id, None, message)
            };
            core.proto = proto;

            let Some(handle) = relay_handle.as_ref().cloned() else {
                return;
            };
            match outcome {
                DispatchOutcome::Handled(messages) => {
                    for (target, msg) in messages {
                        let _ = handle.send(&target, msg).await;
                    }
                }
                DispatchOutcome::Unhandled(ext) => {
                    dispatch_extension_async(core, handle, device_id, ext);
                }
            }
        }
        DesktopEvent::Error(err) => {
            warn!(%err, "erro do cliente relay");
        }
        DesktopEvent::Disconnected => {
            warn!("conexao com relay encerrada; agendando reconexao");
            *relay_handle = None;
            *relay_events = None;
            core.proto.clear_all();
            *next_connect_at = Instant::now() + Duration::from_secs(1);
        }
    }
}

/// Extensoes Fase 4 (Arquivos, Git, Notas) executadas em `spawn_blocking` sem bloquear PTYs.
fn dispatch_extension_async(
    core: &RuntimeCore,
    handle: DesktopHandle,
    device_id: String,
    message: RemoteMessage,
) {
    match message {
        RemoteMessage::ListDir { workspace_id, path } => {
            let cwd = core.workspace_cwd(&workspace_id);
            tokio::spawn(async move {
                let reply = match cwd {
                    Some(cwd) => tokio::task::spawn_blocking(move || {
                        match orbit_core::remote::list_workspace_dir(&cwd, &path) {
                            Ok((clean, entries, truncated)) => RemoteMessage::DirListing {
                                workspace_id,
                                path: clean,
                                entries,
                                truncated,
                            },
                            Err(message) => RemoteMessage::Error {
                                code: error_codes::INVALID_PAYLOAD.to_string(),
                                message,
                            },
                        }
                    })
                    .await
                    .unwrap_or_else(|_| RemoteMessage::Error {
                        code: error_codes::INTERNAL_ERROR.to_string(),
                        message: "Task failed.".to_string(),
                    }),
                    None => ws_not_found(),
                };
                let _ = handle.send(&device_id, reply).await;
            });
        }
        RemoteMessage::ReadFile { workspace_id, path } => {
            let cwd = core.workspace_cwd(&workspace_id);
            tokio::spawn(async move {
                let reply = match cwd {
                    Some(cwd) => tokio::task::spawn_blocking(move || {
                        match orbit_core::remote::read_workspace_file(&cwd, &path) {
                            Ok((clean, content, size, truncated, binary)) => {
                                RemoteMessage::FileContent {
                                    workspace_id,
                                    path: clean,
                                    content,
                                    size,
                                    truncated,
                                    binary,
                                }
                            }
                            Err(message) => RemoteMessage::Error {
                                code: error_codes::INVALID_PAYLOAD.to_string(),
                                message,
                            },
                        }
                    })
                    .await
                    .unwrap_or_else(|_| RemoteMessage::Error {
                        code: error_codes::INTERNAL_ERROR.to_string(),
                        message: "Task failed.".to_string(),
                    }),
                    None => ws_not_found(),
                };
                let _ = handle.send(&device_id, reply).await;
            });
        }
        RemoteMessage::GitStatus { workspace_id } => {
            run_bg_one(
                core.workspace_cwd(&workspace_id),
                handle,
                device_id,
                move |cwd| orbit_core::remote::git_workspace_status(&cwd, workspace_id),
            );
        }
        RemoteMessage::GitDiff {
            workspace_id,
            path,
            side,
            orig_path,
            commit_oid,
        } => {
            run_bg_one(
                core.workspace_cwd(&workspace_id),
                handle,
                device_id,
                move |cwd| {
                    orbit_core::remote::git_workspace_diff(
                        &cwd,
                        workspace_id,
                        &path,
                        &side,
                        orig_path.as_deref(),
                        commit_oid.as_deref(),
                    )
                },
            );
        }
        RemoteMessage::GitLog {
            workspace_id,
            limit,
        } => {
            run_bg_one(
                core.workspace_cwd(&workspace_id),
                handle,
                device_id,
                move |cwd| orbit_core::remote::git_workspace_log(&cwd, workspace_id, limit),
            );
        }
        RemoteMessage::GitCommitFiles { workspace_id, oid } => {
            run_bg_one(
                core.workspace_cwd(&workspace_id),
                handle,
                device_id,
                move |cwd| orbit_core::remote::git_workspace_commit_files(&cwd, workspace_id, &oid),
            );
        }
        RemoteMessage::GitStage {
            workspace_id,
            path,
            stage,
        } => {
            run_bg_many(
                core.workspace_cwd(&workspace_id),
                handle,
                device_id,
                move |cwd| {
                    orbit_core::remote::git_workspace_stage(
                        &cwd,
                        workspace_id,
                        path.as_deref(),
                        stage,
                    )
                },
            );
        }
        RemoteMessage::GitCommit {
            workspace_id,
            message,
            force_with_secrets,
        } => {
            run_bg_many(
                core.workspace_cwd(&workspace_id),
                handle,
                device_id,
                move |cwd| {
                    orbit_core::remote::git_workspace_commit(
                        &cwd,
                        workspace_id,
                        &message,
                        force_with_secrets,
                    )
                },
            );
        }
        RemoteMessage::GitSync { workspace_id, op } => {
            run_bg_many(
                core.workspace_cwd(&workspace_id),
                handle,
                device_id,
                move |cwd| orbit_core::remote::git_workspace_sync(&cwd, workspace_id, &op),
            );
        }
        RemoteMessage::GitRefs { workspace_id } => {
            run_bg_one(
                core.workspace_cwd(&workspace_id),
                handle,
                device_id,
                move |cwd| orbit_core::remote::git_workspace_refs(&cwd, workspace_id),
            );
        }
        RemoteMessage::GitCheckout {
            workspace_id,
            branch,
            is_remote,
        } => {
            run_bg_many(
                core.workspace_cwd(&workspace_id),
                handle,
                device_id,
                move |cwd| {
                    orbit_core::remote::git_workspace_checkout(
                        &cwd,
                        workspace_id,
                        &branch,
                        is_remote,
                    )
                },
            );
        }
        RemoteMessage::ListNotes { workspace_id } => {
            let vaults = workspace_id
                .parse::<WorkspaceId>()
                .ok()
                .map(|id| core.vaults_for_workspace(id));
            tokio::spawn(async move {
                let reply = match vaults {
                    Some(v) => tokio::task::spawn_blocking(move || {
                        orbit_core::remote::list_vault_notes(&v, workspace_id)
                    })
                    .await
                    .unwrap_or_else(|_| ws_not_found()),
                    None => ws_not_found(),
                };
                let _ = handle.send(&device_id, reply).await;
            });
        }
        RemoteMessage::ReadNote {
            workspace_id,
            path,
            vault_index,
        } => {
            let vaults = workspace_id
                .parse::<WorkspaceId>()
                .ok()
                .map(|id| core.vaults_for_workspace(id));
            tokio::spawn(async move {
                let reply = match vaults {
                    Some(v) => tokio::task::spawn_blocking(move || {
                        orbit_core::remote::read_vault_note(&v, workspace_id, vault_index, &path)
                    })
                    .await
                    .unwrap_or_else(|_| ws_not_found()),
                    None => ws_not_found(),
                };
                let _ = handle.send(&device_id, reply).await;
            });
        }
        RemoteMessage::SaveNote {
            workspace_id,
            path,
            content,
            vault_index,
            create,
        } => {
            let vaults = workspace_id
                .parse::<WorkspaceId>()
                .ok()
                .map(|id| core.vaults_for_workspace(id));
            tokio::spawn(async move {
                let replies = match vaults {
                    Some(v) => tokio::task::spawn_blocking(move || {
                        orbit_core::remote::save_vault_note(
                            &v,
                            workspace_id,
                            vault_index,
                            &path,
                            &content,
                            create,
                        )
                    })
                    .await
                    .unwrap_or_else(|_| vec![ws_not_found()]),
                    None => vec![ws_not_found()],
                };
                for msg in replies {
                    let _ = handle.send(&device_id, msg).await;
                }
            });
        }
        _ => {}
    }
}

fn ws_not_found() -> RemoteMessage {
    RemoteMessage::Error {
        code: error_codes::WORKSPACE_NOT_FOUND.to_string(),
        message: "The requested workspace does not exist.".to_string(),
    }
}

fn run_bg_one<F>(cwd: Option<PathBuf>, handle: DesktopHandle, device_id: String, f: F)
where
    F: FnOnce(PathBuf) -> RemoteMessage + Send + 'static,
{
    tokio::spawn(async move {
        let reply = match cwd {
            Some(cwd) => tokio::task::spawn_blocking(move || f(cwd))
                .await
                .unwrap_or_else(|_| ws_not_found()),
            None => ws_not_found(),
        };
        let _ = handle.send(&device_id, reply).await;
    });
}

fn run_bg_many<F>(cwd: Option<PathBuf>, handle: DesktopHandle, device_id: String, f: F)
where
    F: FnOnce(PathBuf) -> Vec<RemoteMessage> + Send + 'static,
{
    tokio::spawn(async move {
        let replies = match cwd {
            Some(cwd) => tokio::task::spawn_blocking(move || f(cwd))
                .await
                .unwrap_or_else(|_| vec![ws_not_found()]),
            None => vec![ws_not_found()],
        };
        for msg in replies {
            let _ = handle.send(&device_id, msg).await;
        }
    });
}

/// Espera SIGTERM ou SIGINT (Ctrl+C) para encerramento limpo.
pub async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        let ctrl_c = tokio::signal::ctrl_c();
        tokio::select! {
            _ = ctrl_c => {}
            _ = async {
                if let Some(ref mut s) = sigterm {
                    let _ = s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// Caminho padrao de socket quando passado por `--socket` ou detectado do ambiente.
pub fn resolve_socket_arg(explicit: Option<&Path>) -> PathBuf {
    explicit
        .map(Path::to_path_buf)
        .unwrap_or_else(crate::config::default_socket_path)
}
