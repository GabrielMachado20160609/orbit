//! Motor headless do `orbit-server`:
//! - `SessionHost` (PTYs) + `TerminalEmulator` + `AgentStateMachine` por sessao;
//! - conexao de saida ao `orbit-relay` via `DesktopHandle` com reconexao exponencial (1s..30s);
//! - protocolo v2 via `orbit_host::remote::dispatch_or_passthrough` + extensoes Fase 4 (arquivos, Git, notas);
//! - fila de pedidos para os agentes (`server/queue.rs`);
//! - persistencia de `sessions.json` e `scrollback/` a cada 30s, ao mudar e em SIGTERM.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use orbit_api::hooks::{Answered, HookEvent, HookServer};
use orbit_core::agent::{detect_agents, is_meaningful_agent_output, DetectedAgent};
use orbit_core::agent_hooks::{self, Decision};
use orbit_core::agent_library::Homes;
use orbit_core::agent_options::{AgentRunOptions, ClaudeDefaults};
use orbit_core::agent_resume::{self, LaunchMode};
use orbit_core::remote::{
    capabilities, error_codes, validate_allowed_path, RemoteAgentStatus, RemoteMessage,
    RemotePushTarget, RemoteSessionKind, RemoteSessionSummary, RemoteWorkspaceSummary,
};
use orbit_core::{copilot_hooks, opencode_hooks};
use orbit_core::{remote_library, AgentKind, SessionId, SessionKind, WorkspaceId};
use orbit_host::approvals::{self, Approvals, PendingAsk};
use orbit_host::notices::{Notice, NoticeKind, NoticeLimiter};
use orbit_host::queue::screen_asks_choice;
use orbit_host::remote::{
    dispatch_or_passthrough, AgentReport, DispatchOutcome, HostBackend, RemoteProtocolState,
    StartOptions,
};
use orbit_host::remote_input::{Plan, RemoteInputPacer};
use orbit_host::spec::{builtin_agent_spec, shell_spec, BuiltinAgentLaunch};
use orbit_host::uploads::{keep_line_feeds, typed_text, UPLOADS_DIR};
use orbit_host::SessionHost;
use orbit_pty::PtyEvent;
use orbit_remote_client::{
    ClientError, DesktopEvent, DesktopHandle, DesktopIdentity, PairedDevice, PushReason,
};
use orbit_term::{GridSize, TermEvent, TerminalEmulator};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tracing::{info, warn};

mod conversations;
mod flow;
mod queue;

pub(crate) use queue::StoredQueue;

use crate::config::ServerConfig;
use crate::control::{ControlRequest, ControlResponse};
use crate::security::AccessLog;
use crate::state::{
    load_devices, load_or_create_identity, load_push_targets, load_scrollback, load_sessions,
    save_devices, save_push_targets, save_scrollbacks, save_sessions, PersistedServerState,
    PersistedSession, PersistedWorkspace,
};

const DEFAULT_SCROLLBACK: usize = 10_000;
const SNAPSHOT_HISTORY: usize = 200;
const MAX_BACKOFF_SECS: u64 = 30;
const DRAIN_INTERVAL_MS: u64 = 25;
const PERSIST_INTERVAL_SECS: u64 = 30;
/// Um agente recem aberto recebe o pedido quando ja desenhou a tela e ficou quieto; depois do
/// limite recebe de qualquer jeito, para o pedido nao se perder.
const PROMPT_MIN_WAIT: Duration = Duration::from_secs(2);
const PROMPT_MAX_WAIT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
struct ServerSession {
    id: SessionId,
    title: String,
    kind: SessionKind,
    agent_kind: Option<AgentKind>,
    /// Conversa da CLI retomada nesta sessao, quando nao e a de id igual ao dela.
    conversation: Option<String>,
    /// Modelo escolhido no celular; `None` deixa o da CLI.
    model: Option<String>,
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
    /// Sessoes que nao abriram neste boot (agente fora do PATH, por exemplo). Continuam em
    /// `sessions.json` para o proximo.
    unrestored: Vec<PersistedSession>,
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
    /// Workspaces cuja pasta nao estava la no boot (disco ainda nao montado, por exemplo).
    unavailable: Vec<PersistedWorkspace>,
    proto: RemoteProtocolState,
    /// Separa o Enter do texto: os agentes tratam os dois juntos como texto colado.
    pacer: RemoteInputPacer<SessionId>,
    enter_due: HashMap<SessionId, Instant>,
    pending_prompts: HashMap<SessionId, (String, Instant)>,
    detected_agents: Vec<DetectedAgent>,
    pushed_status: HashMap<String, RemoteAgentStatus>,
    session_counter: usize,
    dirty: bool,
    started_at: Instant,
    /// Pedidos do Claude Code: quem escuta, o que chegou e o que ainda espera resposta.
    hooks: Option<HookServer>,
    hook_events: Arc<Mutex<Vec<HookEvent>>>,
    approvals: Approvals,
    /// Para onde mandar os avisos de cada celular (id do aparelho).
    push_targets: BTreeMap<String, RemotePushTarget>,
    /// Inscricoes que o servico de push recusou, com o endereco recusado.
    gone_targets: Arc<Mutex<Vec<(String, String)>>>,
    notice_limiter: NoticeLimiter,
    queue: queue::ServerQueue,
    flow: flow::FlowPublisher,
    conversations: conversations::PhoneConversations,
}

impl RuntimeCore {
    fn boot(config: ServerConfig, state_dir: PathBuf) -> Result<Self, String> {
        let identity = load_or_create_identity(&state_dir)?;
        let devices = load_devices(&state_dir)?;
        let mut push_targets = load_push_targets(&state_dir)?;
        push_targets.retain(|id, _| devices.iter().any(|d| &d.device_id == id));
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
            unavailable: Vec::new(),
            proto: RemoteProtocolState::new(),
            pacer: RemoteInputPacer::default(),
            enter_due: HashMap::new(),
            pending_prompts: HashMap::new(),
            detected_agents,
            pushed_status: HashMap::new(),
            session_counter: 0,
            dirty: false,
            started_at: Instant::now(),
            hooks: None,
            hook_events: Arc::default(),
            approvals: Approvals::default(),
            push_targets,
            gone_targets: Arc::default(),
            notice_limiter: NoticeLimiter::default(),
            queue: queue::ServerQueue::default(),
            flow: flow::FlowPublisher::default(),
            conversations: conversations::PhoneConversations::default(),
        };
        core.restore_workspaces_and_sessions();
        core.restore_queue();
        Ok(core)
    }

    fn restore_workspaces_and_sessions(&mut self) {
        let persisted = load_sessions(&self.state_dir);
        for pws in persisted.workspaces {
            if !pws.path.is_dir() {
                warn!(path = %pws.path.display(), "pasta do workspace indisponivel; mantido para o proximo inicio");
                self.unavailable.push(pws);
                continue;
            }
            let ws = ServerWorkspace {
                id: pws.id,
                name: pws.name,
                path: pws.path,
                linked_vaults: pws.linked_vaults,
                sessions: Vec::new(),
                unrestored: Vec::new(),
            };
            self.workspaces.push(ws);
            for ps in pws.sessions {
                let cwd = if ps.cwd.is_dir() {
                    ps.cwd.clone()
                } else {
                    self.workspaces
                        .iter()
                        .find(|w| w.id == pws.id)
                        .map(|w| w.path.clone())
                        .unwrap_or_else(|| PathBuf::from("."))
                };
                let size = (ps.cols.clamp(20, 500), ps.rows.clamp(5, 200));
                let restored_ansi = load_scrollback(&self.state_dir, ps.id);
                let opened = match (ps.kind, ps.agent_kind) {
                    (SessionKind::Agent, Some(kind)) => self.spawn_agent_session(
                        pws.id,
                        ps.id,
                        ps.title.clone(),
                        kind,
                        LaunchMode::Restore,
                        ps.conversation.clone(),
                        StartOptions {
                            skip_permissions: ps.skip_permissions,
                            model: ps.model.clone(),
                        },
                        cwd,
                        size,
                        restored_ansi.as_deref(),
                    ),
                    _ => self.spawn_shell_session(
                        pws.id,
                        ps.id,
                        ps.title.clone(),
                        cwd,
                        size,
                        restored_ansi.as_deref(),
                    ),
                };
                match opened {
                    Ok(()) => self.session_counter += 1,
                    Err(err) => {
                        warn!(session = %ps.id, %err, "sessao nao restaurada; mantida para o proximo inicio");
                        if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == pws.id) {
                            ws.unrestored.push(ps);
                        }
                    }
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
                    unrestored: Vec::new(),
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
                conversation: None,
                model: None,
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
        conversation: Option<String>,
        options: StartOptions,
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
        let StartOptions {
            skip_permissions,
            model,
        } = options;
        let claude_defaults = ClaudeDefaults {
            skip_permissions,
            ..Default::default()
        };
        let opts = AgentRunOptions {
            model: model.clone(),
            effort: None,
        };
        let current_path = std::env::var("PATH").ok();
        let vaults = self.vaults_for_workspace(workspace_id);
        let (hook_args, hook_env) = match kind {
            AgentKind::Claude => self.hook_launch(session_id, &binary_path),
            AgentKind::Copilot => self.copilot_hook_launch(session_id, &binary_path),
            AgentKind::OpenCode => self.opencode_hook_launch(session_id, &binary_path),
            _ => Default::default(),
        };
        let conversation = conversation.filter(|id| {
            kind != AgentKind::OpenCode
                || opencode_hooks::can_resume(&self.state_dir, &binary_path, id, &[])
        });
        let mut spec = builtin_agent_spec(BuiltinAgentLaunch {
            session_id,
            kind,
            mode,
            // Codex e Antigravity: só a que alguém retomou, o servidor não os acompanha.
            conversation: conversation.as_deref(),
            binary_path,
            cwd: cwd.clone(),
            options: Some(&opts),
            claude_defaults: &claude_defaults,
            status_line_args: hook_args,
            vaults: &vaults,
            vault_context: None,
            session_env: hook_env,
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
            // Sobe o que e de antes para o historico: uma pergunta que ficou na tela pareceria
            // aberta, e a fila esperaria uma resposta que ninguem tem como dar.
            emu.feed("\r\n".repeat(usize::from(size.1)).as_bytes());
            emu.feed(b"\x1b[0m\x1b[H");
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
                conversation,
                model,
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
                                conversation: s.conversation.clone(),
                                model: s.model.clone(),
                                skip_permissions: s.skip_permissions,
                                cwd: s.cwd.clone(),
                                cols,
                                rows,
                            }
                        })
                        .chain(w.unrestored.iter().cloned())
                        .collect(),
                })
                .chain(self.unavailable.iter().cloned())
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
        let keep: Vec<SessionId> = persisted
            .workspaces
            .iter()
            .flat_map(|w| w.sessions.iter().map(|s| s.id))
            .collect();
        save_scrollbacks(&self.state_dir, &scrollbacks, &keep);
        self.dirty = false;
    }

    fn workspace_summaries(&self) -> Vec<RemoteWorkspaceSummary> {
        self.workspaces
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
                            .trackers
                            .get(&s.id)
                            .map(|t| RemoteAgentStatus::from(t.status()))
                            .unwrap_or_else(|| {
                                if self.host.contains(s.id) {
                                    RemoteAgentStatus::Idle
                                } else {
                                    RemoteAgentStatus::Done
                                }
                            }),
                        finished: self.trackers.get(&s.id).is_some_and(|t| t.is_finished()),
                    })
                    .collect(),
            })
            .collect()
    }

    /// Escreve agora o que o pacer liberou e agenda o Enter que ficou para depois.
    fn run_input_plan(&mut self, sid: SessionId, plan: Plan) {
        if !plan.write.is_empty() {
            let _ = self.host.write(sid, &plan.write);
            // Conta o que ficou digitado sem Enter: a fila nao pode misturar um pedido a ele.
            if let Some(tracker) = self.trackers.get_mut(&sid) {
                tracker.on_pty_write(&plan.write, Utc::now());
            }
        }
        match plan.enter_after {
            Some(wait) => {
                self.enter_due.insert(sid, Instant::now() + wait);
            }
            None => {
                self.enter_due.remove(&sid);
            }
        }
    }

    /// Entrada de texto numa sessao. Num agente, o Enter final vai sozinho, logo depois.
    fn write_input(&mut self, sid: SessionId, data: &str) {
        let Some(tracker) = self.trackers.get_mut(&sid) else {
            let _ = self.host.write(sid, data.as_bytes());
            return;
        };
        tracker.on_user_input();
        let plan = self.pacer.input(sid, data, Instant::now());
        // Com um Enter ainda na espera o pacer guarda o texto e nao pede outro prazo.
        if plan != Plan::default() {
            self.run_input_plan(sid, plan);
        }
    }

    fn flush_due_input(&mut self, now: Instant) {
        let due: Vec<SessionId> = self
            .enter_due
            .iter()
            .filter(|(_, at)| **at <= now)
            .map(|(sid, _)| *sid)
            .collect();
        for sid in due {
            let plan = self.pacer.enter_due(sid, now);
            self.run_input_plan(sid, plan);
        }
        let ready: Vec<SessionId> = self
            .pending_prompts
            .iter()
            .filter(|(sid, (_, queued_at))| {
                let waited = now.saturating_duration_since(*queued_at);
                let quiet = self
                    .trackers
                    .get(sid)
                    .is_none_or(|t| t.status() != orbit_core::AgentStatus::Running);
                (waited >= PROMPT_MIN_WAIT && quiet) || waited >= PROMPT_MAX_WAIT
            })
            .map(|(sid, _)| *sid)
            .collect();
        for sid in ready {
            if let Some((prompt, _)) = self.pending_prompts.remove(&sid) {
                // Colado de uma vez: as quebras de linha do pedido nao enviam antes da hora.
                self.write_input(sid, &format!("\x1b[200~{prompt}\x1b[201~\r"));
            }
        }
    }

    /// Esquece uma sessao encerrada, com o PTY e a tela.
    fn forget_session(&mut self, sid: SessionId) {
        self.host.close(sid);
        self.emulators.remove(&sid);
        self.trackers.remove(&sid);
        self.pacer.forget(sid);
        self.enter_due.remove(&sid);
        self.pending_prompts.remove(&sid);
        self.pushed_status.remove(&sid.to_string());
        self.queue_forget(sid);
        for ws in &mut self.workspaces {
            ws.sessions.retain(|s| s.id != sid);
        }
        self.dirty = true;
    }

    /// Um aparelho saiu: a sessao volta ao tamanho do que ainda a mostra. Sem nenhum, fica como
    /// esta, porque aqui nao ha tela propria.
    fn apply_released_sizes(&mut self, outbound: &mut Vec<(String, RemoteMessage)>) {
        for (session_id, size) in self.proto.sizes.take_changed() {
            let id = session_id.parse().ok().filter(|id| self.host.contains(*id));
            let (Some(id), Some((cols, rows))) = (id, size) else {
                continue;
            };
            match (ServerBackend { core: self }).resize(id, cols, rows) {
                Ok(()) => outbound.extend(self.proto.notify_resize("", &session_id, (cols, rows))),
                Err(err) => warn!(%err, "falha ao devolver o tamanho da sessao"),
            }
        }
    }

    fn drain_ptys(&mut self) -> (Vec<(String, RemoteMessage)>, Vec<PushReason>) {
        let now = Utc::now();
        self.flush_due_input(Instant::now());
        let mut ended_shells = Vec::new();
        let mut outbound = Vec::new();
        let mut pushes = Vec::new();
        self.apply_released_sizes(&mut outbound);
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
                            if is_meaningful_agent_output(&bytes) {
                                self.queue_drawn(sid);
                            }
                        }
                        outbound.extend(self.proto.publish_terminal_output(&sid_str, &bytes, size));
                    }
                    PtyEvent::Exited => {
                        if let Some(tracker) = self.trackers.get_mut(&sid) {
                            tracker.on_exit();
                        } else {
                            ended_shells.push(sid);
                        }
                    }
                    _ => {}
                }
            }
        }
        // O shell saiu (`exit`): sem isto a sessao ficava na lista como ativa, contava no
        // limite e voltava aberta no proximo inicio.
        if !ended_shells.is_empty() {
            for sid in ended_shells {
                self.forget_session(sid);
                self.proto.remove_session(&sid.to_string());
                self.access_log
                    .record("shell_exit", &format!("session={sid}"));
            }
            let workspaces = self.workspace_summaries();
            outbound.extend(self.proto.connected_devices().iter().map(|device| {
                (
                    device.clone(),
                    RemoteMessage::Workspaces {
                        workspaces: workspaces.clone(),
                    },
                )
            }));
        }
        // Tick dos trackers de agentes para detectar WaitingInput e enviar push/AgentStatus.
        let sids: Vec<SessionId> = self.trackers.keys().copied().collect();
        for sid in sids {
            self.settle_terminal_ask(sid, now);
            if let Some(tracker) = self.trackers.get_mut(&sid) {
                let _ = tracker.tick(now);
                let report = AgentReport::from(&*tracker);
                let status = report.status;
                let sid_str = sid.to_string();
                outbound.extend(
                    self.proto
                        .status_notifications(&sid_str, report, |_, _| true),
                );
                let prev = self.pushed_status.insert(sid_str, status);
                if let Some(prev) = prev {
                    if prev != status {
                        self.send_notice(sid, status);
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
        outbound.extend(self.drain_hooks());
        outbound.extend(self.drain_resumes());
        outbound.extend(self.tick_queue(Instant::now()));
        outbound.extend(self.tick_flow(Instant::now()));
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
            capabilities::PUSH.to_string(),
            capabilities::RESIZE.to_string(),
            capabilities::RELEASE_SIZE.to_string(),
            capabilities::OPEN_SHELL.to_string(),
            capabilities::CLOSE_SESSION.to_string(),
            capabilities::CREATE_WORKSPACE.to_string(),
            capabilities::AGENT_PERMISSIONS.to_string(),
            capabilities::ACCESS_LOG.to_string(),
            capabilities::FILES.to_string(),
            capabilities::GIT.to_string(),
            capabilities::NOTES.to_string(),
            capabilities::UPLOADS.to_string(),
            capabilities::QUEUE.to_string(),
            capabilities::LIBRARY.to_string(),
            capabilities::CONVERSATIONS.to_string(),
            capabilities::AGENT_OPTIONS.to_string(),
            capabilities::CHAT.to_string(),
            capabilities::FLOW.to_string(),
        ]
    }

    fn workspaces(&self) -> Vec<RemoteWorkspaceSummary> {
        self.core.workspace_summaries()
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
        self.core.write_input(id, &String::from_utf8_lossy(bytes));
    }

    fn set_push(&mut self, device_id: &str, target: Option<RemotePushTarget>) -> bool {
        if !self.core.devices.iter().any(|d| d.device_id == device_id) {
            return false;
        }
        match target {
            Some(target) => {
                if let Err(err) = orbit_remote_client::webpush::validate(&target) {
                    warn!(%err, "inscricao de push recusada");
                    return false;
                }
                self.core.push_targets.insert(device_id.to_string(), target);
            }
            None => {
                self.core.push_targets.remove(device_id);
            }
        }
        self.core.store_push_targets();
        true
    }

    fn uploads_dir(&self) -> Option<PathBuf> {
        Some(self.core.state_dir.join(UPLOADS_DIR))
    }

    fn paste_files(&mut self, id: SessionId, text: &str, files: &[PathBuf]) {
        // O nome so tem letras, numeros, `.`, `-` e `_`; a pasta vem da configuracao.
        let paths: Vec<String> = files
            .iter()
            .map(|file| format!("'{}'", file.display().to_string().replace('\'', "'\\''")))
            .collect();
        let mode = self
            .core
            .emulators
            .get(&id)
            .map(TerminalEmulator::mode)
            .unwrap_or_default();
        let own_lines = mode.contains(orbit_term::TermMode::BRACKETED_PASTE)
            && self.core.trackers.contains_key(&id);
        let typed = typed_text(text, &paths, own_lines);
        let mut bytes = orbit_term::encode_paste(&typed, mode);
        if own_lines {
            keep_line_feeds(&mut bytes);
        }
        self.write(id, &bytes);
        self.core.access_log.record(
            "input_files",
            &format!("session={id} files={}", files.len()),
        );
    }

    fn start_agent(
        &mut self,
        workspace: WorkspaceId,
        kind: AgentKind,
        prompt: &str,
    ) -> Result<SessionId, String> {
        self.start_agent_with_options(workspace, kind, prompt, &StartOptions::default())
    }

    /// Os que alguem ja usou em outra sessao entram na lista, como no computador.
    fn agent_models(&self, kind: AgentKind) -> Vec<String> {
        let sessions = self.core.workspaces.iter().flat_map(|w| &w.sessions);
        let used = sessions
            .filter(|s| s.agent_kind == Some(kind))
            .filter_map(|s| s.model.as_deref());
        orbit_core::agent_options::offered_models(kind, used)
    }

    fn start_agent_with_options(
        &mut self,
        workspace: WorkspaceId,
        kind: AgentKind,
        prompt: &str,
        options: &StartOptions,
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
            None,
            options.clone(),
            cwd,
            (GridSize::DEFAULT.cols, GridSize::DEFAULT.rows),
            None,
        )?;
        // Sem caracteres de controle: um ESC terminaria a colagem no meio.
        let prompt: String = prompt
            .trim()
            .chars()
            .filter(|c| matches!(c, '\n' | '\t') || !c.is_control())
            .collect();
        if !prompt.is_empty() {
            self.core
                .pending_prompts
                .insert(session_id, (prompt, Instant::now()));
        }
        self.core.access_log.record(
            "start_agent",
            &format!(
                "ws={workspace} session={session_id} kind={} skip_permissions={} model={}",
                kind.id(),
                options.skip_permissions,
                options.model.as_deref().unwrap_or("-")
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
        self.core.forget_session(id);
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
            unrestored: Vec::new(),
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

    fn pending_approvals(&self) -> Vec<RemoteMessage> {
        self.core
            .approvals
            .iter()
            .map(|p| approvals::request_message(p, &self.core.session_title(p.session)))
            .collect()
    }

    fn decide_approval(&mut self, id: &str, decision: &Decision) -> bool {
        self.core.decide_ask(id, decision)
    }

    fn queue_state(&self) -> Option<RemoteMessage> {
        Some(self.core.queue_state())
    }

    fn flow_view(&self) -> Option<orbit_core::flow::FlowView> {
        Some(self.core.flow_view())
    }

    fn queue_add(
        &mut self,
        workspace: WorkspaceId,
        text: &str,
        target: Option<SessionId>,
    ) -> Result<(), &'static str> {
        self.core.queue_add(workspace, text, target)
    }

    fn queue_remove(&mut self, id: u64) {
        self.core.queue_remove(id);
    }

    fn queue_pause(&mut self, paused: bool) {
        self.core.queue_pause(paused);
    }

    fn access_log(&self, limit: usize) -> Vec<String> {
        self.core.access_log.tail(limit)
    }
}

/// Pedidos do Claude Code (permissoes, perguntas e planos) respondidos pelos aparelhos.
impl RuntimeCore {
    /// Argumentos e ambiente que fazem uma sessao do Claude avisar o servidor. Vazios quando a
    /// versao instalada nao serve.
    fn hook_launch(
        &mut self,
        session_id: SessionId,
        binary: &Path,
    ) -> (Vec<String>, Vec<(String, String)>) {
        if !agent_hooks::claude_supports_hooks(&self.state_dir, binary) {
            return Default::default();
        }
        match self.hook_server() {
            Some(server) => (
                agent_hooks::with_hooks(Vec::new(), server.port(), session_id),
                vec![(
                    agent_hooks::TOKEN_ENV.to_string(),
                    server.token().to_string(),
                )],
            ),
            None => Default::default(),
        }
    }

    /// O mesmo para o Copilot, que so avisa o estado: os pedidos dele se respondem no terminal.
    fn copilot_hook_launch(
        &mut self,
        session_id: SessionId,
        binary: &Path,
    ) -> (Vec<String>, Vec<(String, String)>) {
        let state_dir = self.state_dir.clone();
        if !copilot_hooks::supported(&state_dir, binary) {
            return Default::default();
        }
        let Some(server) = self.hook_server() else {
            return Default::default();
        };
        match copilot_hooks::launch_args(&state_dir, server.port(), session_id) {
            Ok(args) => (args, copilot_hooks::launch_env(server.token())),
            Err(err) => {
                warn!(%err, "sem os avisos do Copilot");
                Default::default()
            }
        }
    }

    /// O mesmo para o OpenCode, por um plugin.
    fn opencode_hook_launch(
        &mut self,
        session_id: SessionId,
        binary: &Path,
    ) -> (Vec<String>, Vec<(String, String)>) {
        let state_dir = self.state_dir.clone();
        let Some(line) = opencode_hooks::supported(&state_dir, binary) else {
            return Default::default();
        };
        let Some(server) = self.hook_server() else {
            return Default::default();
        };
        let user = std::env::var(opencode_hooks::CONFIG_ENV).ok();
        let (port, token) = (server.port(), server.token());
        match opencode_hooks::launch(&state_dir, line, port, token, session_id, user.as_deref()) {
            Ok(launch) => launch,
            Err(err) => {
                warn!(%err, "sem os avisos do OpenCode");
                Default::default()
            }
        }
    }

    fn hook_server(&mut self) -> Option<&HookServer> {
        if self.hooks.is_none() {
            let events = Arc::clone(&self.hook_events);
            match HookServer::start(Arc::new(move |event| {
                if let Ok(mut events) = events.lock() {
                    events.push(event);
                }
            })) {
                Ok(server) => self.hooks = Some(server),
                Err(err) => warn!(%err, "sem ouvinte para os avisos dos agentes"),
            }
        }
        self.hooks.as_ref()
    }

    /// Um dialogo que so o terminal responde: ninguem avisa que foi respondido, entao vale a
    /// tecla seguida de uma tela que nao pergunta mais nada.
    fn settle_terminal_ask(&mut self, session: SessionId, now: DateTime<Utc>) {
        let answered = self
            .trackers
            .get(&session)
            .is_some_and(|t| t.typed_after_ask(now))
            && self.approvals.first_of(session).is_none()
            && !screen_asks_choice(&self.agent_screen(session));
        if answered {
            if let Some(tracker) = self.trackers.get_mut(&session) {
                tracker.on_ask_resolved(now);
            }
        }
    }

    fn drain_hooks(&mut self) -> Vec<(String, RemoteMessage)> {
        let events = match self.hook_events.lock() {
            Ok(mut events) => std::mem::take(&mut *events),
            Err(_) => return Vec::new(),
        };
        let messages: Vec<RemoteMessage> = events
            .into_iter()
            .filter_map(|event| self.apply_hook_event(event))
            .collect();
        self.proto
            .approval_devices()
            .flat_map(|device| messages.iter().map(|m| (device.clone(), m.clone())))
            .collect()
    }

    /// O agente comecou outro turno ou fez outro pedido: a proxima parada e novidade, mesmo que
    /// venha antes da proxima olhada nos estados.
    fn expect_notice(&mut self, session: SessionId) {
        self.pushed_status
            .insert(session.to_string(), RemoteAgentStatus::Running);
    }

    /// O que dizer ao celular quando o agente passa a precisar da pessoa.
    fn notice(&self, session: SessionId, status: RemoteAgentStatus) -> Option<Notice> {
        let kind = NoticeKind::of(status, self.trackers.get(&session)?.wait_reason())?;
        let ws = self
            .workspaces
            .iter()
            .find(|ws| ws.sessions.iter().any(|s| s.id == session))?;
        let tab = ws.sessions.iter().find(|s| s.id == session)?;
        Some(Notice::new(
            kind,
            self.identity.id(),
            session,
            &tab.title,
            &ws.name,
            self.approvals.detail_of(session, kind),
        ))
    }

    /// Manda o aviso cifrado direto a quem entregou a inscricao de push.
    fn send_notice(&mut self, session: SessionId, status: RemoteAgentStatus) {
        use orbit_remote_client::webpush::{self, PushSent};

        let Some(notice) = self.notice(session, status) else {
            return;
        };
        if self.push_targets.is_empty() || !self.notice_limiter.allow(&notice, Instant::now()) {
            return;
        }
        for (device, target) in &self.push_targets {
            let request = match webpush::prepare(
                target,
                &notice.payload(),
                &notice.session,
                notice.kind.is_urgent(),
                Utc::now().timestamp(),
            ) {
                Ok(request) => request,
                Err(err) => {
                    warn!(%err, "aviso nao enviado ao celular");
                    continue;
                }
            };
            let gone = self.gone_targets.clone();
            let (device, endpoint) = (device.clone(), target.endpoint.clone());
            tokio::spawn(async move {
                match webpush::send(request).await {
                    PushSent::Delivered => {}
                    PushSent::Gone => {
                        if let Ok(mut gone) = gone.lock() {
                            gone.push((device, endpoint));
                        }
                    }
                    PushSent::Failed(err) => warn!(%err, "aviso nao enviado ao celular"),
                }
            });
        }
    }

    /// Aparelhos com o app antigo, que so o relay consegue acordar.
    fn phones_on_relay_push(&self) -> Vec<String> {
        self.devices
            .iter()
            .map(|device| &device.device_id)
            .filter(|id| !self.push_targets.contains_key(*id))
            .cloned()
            .collect()
    }

    fn store_push_targets(&self) {
        if let Err(err) = save_push_targets(&self.state_dir, &self.push_targets) {
            warn!(%err, "falha ao salvar push.json");
        }
    }

    /// Esquece as inscricoes que o servico de push disse que nao existem mais.
    fn drop_gone_targets(&mut self) {
        let gone = match self.gone_targets.lock() {
            Ok(mut gone) => std::mem::take(&mut *gone),
            Err(_) => return,
        };
        let before = self.push_targets.len();
        for (device, endpoint) in gone {
            // O celular pode ter mandado uma inscricao nova enquanto isso.
            if self
                .push_targets
                .get(&device)
                .is_some_and(|t| t.endpoint == endpoint)
            {
                self.push_targets.remove(&device);
            }
        }
        if self.push_targets.len() != before {
            self.store_push_targets();
        }
    }

    fn apply_hook_event(&mut self, event: HookEvent) -> Option<RemoteMessage> {
        let now = Utc::now();
        match event {
            HookEvent::Conversation { session, id } => {
                self.note_conversation(session, id);
                None
            }
            HookEvent::Prompt { session, .. } => {
                self.trackers.get_mut(&session)?.on_prompt(now);
                self.queue_resumed(session);
                self.expect_notice(session);
                None
            }
            HookEvent::Finished { session, message } => {
                self.trackers.get_mut(&session)?.on_finished(now);
                self.queue_finished(session);
                self.approvals.finished(session, message);
                None
            }
            HookEvent::Failed { session, message } => {
                self.trackers.get_mut(&session)?.on_failed(now);
                self.queue_failed(session, message.as_deref());
                None
            }
            HookEvent::Waiting {
                session, reason, ..
            } => {
                self.trackers.get_mut(&session)?.on_ask(reason, now);
                self.expect_notice(session);
                None
            }
            HookEvent::Answered { session } => {
                self.trackers.get_mut(&session)?.on_ask_resolved(now);
                None
            }
            HookEvent::Asked { id, session, ask } => {
                let Some(tracker) = self.trackers.get_mut(&session) else {
                    if let Some(server) = &self.hooks {
                        server.skip(id);
                    }
                    return None;
                };
                tracker.on_ask(approvals::wait_reason(&ask), now);
                self.expect_notice(session);
                let pending = PendingAsk {
                    id,
                    session,
                    ask,
                    since: now,
                };
                let message = approvals::request_message(&pending, &self.session_title(session));
                self.approvals.add(pending);
                Some(message)
            }
            HookEvent::Settled { id } => {
                let session = self.approvals.remove(id)?.session;
                if self.approvals.first_of(session).is_none() {
                    if let Some(tracker) = self.trackers.get_mut(&session) {
                        tracker.on_ask_resolved(now);
                    }
                }
                Some(RemoteMessage::ApprovalResolved { id: id.to_string() })
            }
        }
    }

    fn session_title(&self, id: SessionId) -> String {
        self.workspaces
            .iter()
            .flat_map(|w| &w.sessions)
            .find(|s| s.id == id)
            .map(|s| s.title.clone())
            .unwrap_or_default()
    }

    fn decide_ask(&self, id: &str, decision: &Decision) -> bool {
        let Ok(id) = id.parse() else { return false };
        let sent = self
            .hooks
            .as_ref()
            .is_some_and(|server| server.answer(id, decision) == Answered::Sent);
        if let (true, Some(pending)) = (sent, self.approvals.get(id)) {
            let answer = match decision {
                Decision::Allow => "allow",
                Decision::Deny(_) => "deny",
                Decision::Answer(_) => "answer",
            };
            self.access_log.record(
                "approval",
                &format!(
                    "session={} tool={} decision={answer}",
                    pending.session, pending.ask.tool
                ),
            );
        }
        sent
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
    // Encerra os `log --follow` abertos no desligamento (as tarefas de
    // conexao sao destacadas; abortar o ouvinte nao as alcanca).
    #[cfg(unix)]
    let (ctrl_stop_tx, ctrl_stop_rx) = tokio::sync::watch::channel(false);
    #[cfg(unix)]
    let access_log_path = core.access_log.path().to_path_buf();

    #[cfg(unix)]
    let control_task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = control_listener.accept().await else {
                break;
            };
            let tx = ctrl_tx.clone();
            let stop_rx = ctrl_stop_rx.clone();
            let log_path = access_log_path.clone();
            tokio::spawn(async move {
                let (reader, mut writer) = stream.into_split();
                let mut line = String::new();
                let mut br = BufReader::new(reader);
                if br.read_line(&mut line).await.is_err() || line.trim().is_empty() {
                    return;
                }
                // `log --follow` nao passa pelo laco principal: a tarefa da
                // conexao segue o access.log e transmite as linhas novas,
                // sem bloquear os demais comandos de controle.
                if let Ok(ControlRequest::Log {
                    lines,
                    follow: true,
                }) = serde_json::from_str::<ControlRequest>(&line)
                {
                    crate::control::serve_log_follow(
                        br.into_inner(),
                        writer,
                        &log_path,
                        lines,
                        crate::control::LOG_FOLLOW_POLL,
                        stop_rx,
                    )
                    .await;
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
        version = env!("CARGO_PKG_VERSION"),
        server_name = %core.config.server_name,
        relay_url = %core.config.relay_url,
        desktop_id = %core.identity.id(),
        socket = %opts.socket_path.display(),
        "orbit-server iniciado"
    );
    core.access_log.record(
        "start",
        &format!(
            "version={} server={} desktop_id={}",
            env!("CARGO_PKG_VERSION"),
            core.config.server_name,
            core.identity.id()
        ),
    );

    let mut relay_handle: Option<DesktopHandle> = None;
    let mut relay_events: Option<mpsc::UnboundedReceiver<DesktopEvent>> = None;
    // Conectar roda a parte: com a rede fora, os terminais e o encerramento nao esperam por ela.
    let mut connecting: Option<JoinHandle<Connection>> = None;
    let mut reconnect_attempt: u32 = 0;
    let mut next_connect_at = Instant::now();

    let mut drain_tick = tokio::time::interval(Duration::from_millis(DRAIN_INTERVAL_MS));
    let mut persist_tick = tokio::time::interval(Duration::from_secs(PERSIST_INTERVAL_SECS));

    loop {
        if relay_handle.is_none() && connecting.is_none() && Instant::now() >= next_connect_at {
            let (relay_url, identity, devices) = (
                core.config.relay_url.clone(),
                core.identity.clone(),
                core.devices.clone(),
            );
            connecting = Some(tokio::spawn(async move {
                let offered = devices.iter().map(|d| d.device_id.clone()).collect();
                let (handle, events) =
                    DesktopHandle::connect(&relay_url, identity, devices).await?;
                Ok((handle, events, offered))
            }));
        }

        tokio::select! {
            _ = &mut shutdown => {
                info!("sinal de encerramento recebido; salvando sessoes e scrollbacks");
                break;
            }
            _ = drain_tick.tick() => {
                let (outbound, pushes) = core.drain_ptys();
                core.drop_gone_targets();
                if let Some(handle) = relay_handle.as_ref() {
                    for (dev, msg) in outbound {
                        let _ = handle.send(&dev, msg).await;
                    }
                    let ids = core.phones_on_relay_push();
                    if !pushes.is_empty() && !ids.is_empty() {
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
            result = connected(&mut connecting) => {
                connecting = None;
                match result {
                    Ok((handle, rx, offered)) => {
                        info!(relay = %core.config.relay_url, "conectado ao orbit-relay");
                        // Um aparelho revogado enquanto a conexao abria nao pode entrar por ela.
                        for id in offered {
                            if !core.devices.iter().any(|d| d.device_id == id) {
                                let _ = handle.revoke_device(&id).await;
                            }
                        }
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
    core.store_queue();
    core.host.close_all();
    if let Some(task) = connecting.take() {
        task.abort();
    }
    if let Some(handle) = relay_handle.take() {
        let _ = handle.close().await;
    }
    core.access_log.record("stop", "graceful_shutdown");
    #[cfg(unix)]
    {
        let _ = ctrl_stop_tx.send(true);
        control_task.abort();
        let _ = control_task.await;
        // Espera os `log --follow` entregarem o ultimo lote (com a linha
        // `stop`) antes de o processo sair; o limite evita que um cliente
        // travado segure o desligamento.
        let _ = tokio::time::timeout(Duration::from_secs(1), ctrl_stop_tx.closed()).await;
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

/// Conexao pronta com o relay e os aparelhos autorizados com que ela foi aberta.
type Connection = Result<
    (
        DesktopHandle,
        mpsc::UnboundedReceiver<DesktopEvent>,
        Vec<String>,
    ),
    ClientError,
>;

async fn connected(task: &mut Option<JoinHandle<Connection>>) -> Connection {
    match task.as_mut() {
        Some(task) => task.await.unwrap_or(Err(ClientError::Closed)),
        None => std::future::pending().await,
    }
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
            if core.push_targets.remove(&device_id).is_some() {
                core.store_push_targets();
            }
            if let Some(handle) = relay_handle {
                let _ = handle.revoke_device(&device_id).await;
            }
            core.access_log
                .record("revoke", &format!("device={device_id}"));
            let mut message = format!("Dispositivo {device_id} revogado.");
            if core.queue_hold_for_review() {
                message.push_str(
                    " A fila de pedidos foi pausada: confira o que espera nela antes de retomar.",
                );
            }
            ControlResponse::Ok { message }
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
            queue_waiting: core.queue.list.waiting_count(),
            queue_pause: core.queue.list.pause().map(|p| p.code().to_string()),
        },
        // `follow: true` e atendido na tarefa da conexao (serve_log_follow);
        // aqui so chega a resposta unica.
        ControlRequest::Log { lines, follow: _ } => ControlResponse::Log {
            lines: core
                .access_log
                .tail(lines.min(crate::control::LOG_MAX_LINES)),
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
            core.store_queue();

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
    if let Some(workspace_id) = remote_library::workspace_of(&message) {
        let cwd = core.workspace_cwd(workspace_id);
        let access_log = core.access_log.clone();
        run_bg_many(cwd, handle, device_id, move |cwd| {
            library_replies(message, &cwd, &access_log)
        });
        return;
    }
    match message {
        RemoteMessage::ListConversations {
            workspace_id,
            query,
            everywhere,
        } => core.list_conversations(handle, device_id, workspace_id, query, everywhere),
        RemoteMessage::ReadChat {
            session_id,
            revision,
        } => core.read_chat(handle, device_id, session_id, revision),
        RemoteMessage::ResumeConversation {
            workspace_id,
            id,
            skip_permissions,
        } => core.find_conversation(device_id, workspace_id, id, skip_permissions),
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
            revision,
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
                            revision.as_deref(),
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

/// O que um aparelho pediu da tela "Skills e agentes" do projeto em `cwd`.
fn library_replies(
    message: RemoteMessage,
    cwd: &Path,
    access_log: &AccessLog,
) -> Vec<RemoteMessage> {
    let Some(homes) = Homes::from_env() else {
        return vec![remote_library::no_home()];
    };
    let access = remote_library::Access {
        cwd,
        homes: &homes,
        unsaved: &[],
        trash: &|path| trash::delete(path).map_err(|err| err.to_string()),
    };
    let change = remote_library::change_of(&message, &access);
    let replies = remote_library::answer(message, &access);
    if let Some(change) = change.filter(|_| remote_library::worked(&replies)) {
        access_log.record("library", &change);
    }
    replies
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::config::WorkspaceConfig;

    pub(super) fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orbit-srv-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::canonicalize(&dir).unwrap()
    }

    pub(super) fn boot(base: &Path, project: &Path) -> RuntimeCore {
        let config = ServerConfig {
            relay_url: "http://127.0.0.1:9".to_string(),
            server_name: "Teste".to_string(),
            allowed_roots: vec![base.to_path_buf()],
            max_sessions: None,
            default_shell: Some("/bin/sh".to_string()),
            vaults: Vec::new(),
            resume_queue_after_restart: false,
            workspaces: vec![WorkspaceConfig {
                name: "demo".to_string(),
                path: project.to_path_buf(),
                linked_vaults: Vec::new(),
            }],
        };
        let mut core = RuntimeCore::boot(config, base.join("state")).expect("boot");
        core.detected_agents.clear();
        core
    }

    pub(super) fn drain_until(
        core: &mut RuntimeCore,
        what: &str,
        mut done: impl FnMut(&RuntimeCore) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done(core) {
            assert!(Instant::now() < deadline, "tempo esgotado: {what}");
            core.drain_ptys();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Um agente de mentira: terminal em modo cru, como os de verdade, com uma linha no
    /// registro para cada leitura. Responde a `--version`, que o servidor pergunta antes de
    /// abrir o Claude, sem ler nada.
    pub(super) fn fake_agent(base: &Path) -> (PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let (script, log) = (base.join("agent.sh"), base.join("agent.log"));
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n[ \"$1\" = --version ] && exit 0\nsleep 0.5\nstty raw -echo\nprintf 'pronto> '\nwhile :; do\n  \
                 dd bs=4096 count=1 2>/dev/null | od -An -v -tx1 | tr -d ' \\n' >> '{log}'\n  \
                 echo >> '{log}'\ndone\n",
                log = log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        (script, log)
    }

    pub(super) fn hex(text: &str) -> String {
        text.bytes().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn a_copilot_dialog_waits_for_the_terminal_and_settles_there() {
        use std::os::unix::fs::PermissionsExt;
        let base = temp_dir("copilot");
        let project = base.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let (script, log) = (base.join("copilot"), base.join("copilot.log"));
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n[ \"$1\" = --version ] && echo 'GitHub Copilot CLI 1.0.121.' && exit 0\n\
                 stty raw -echo\nprintf 'Permitir?\\r\\n\\342\\235\\257 1. Yes'\n\
                 echo \"$COPILOT_HOOK_ALLOW_LOCALHOST ${{#ORBIT_HOOK_TOKEN}} $*\" > '{}'\n\
                 dd bs=1 count=1 >/dev/null 2>&1\nprintf '\\033[2J\\033[Hfeito'\nsleep 30\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut core = boot(&base, &project);
        core.detected_agents = vec![DetectedAgent::new(AgentKind::Copilot, Some(script))];
        let ws = core.workspaces[0].id;
        let sid = ServerBackend { core: &mut core }
            .start_agent(ws, AgentKind::Copilot, "")
            .expect("abre o agente");
        let launched = || std::fs::read_to_string(&log).unwrap_or_default();
        drain_until(&mut core, "abrir", |core| {
            launched().ends_with('\n') && screen_asks_choice(&core.agent_screen(sid))
        });
        let plugin = base.join("state/copilot-hooks").join(sid.to_string());
        assert!(launched().starts_with("1 "));
        assert!(!launched().starts_with("1 0 "), "sem o codigo do ouvinte");
        assert!(launched().contains(&format!("--plugin-dir {}", plugin.display())));
        assert!(plugin.join("hooks.json").is_file());

        core.apply_hook_event(HookEvent::Waiting {
            session: sid,
            reason: orbit_core::WaitReason::Permission,
            message: None,
        });
        let asking = |core: &RuntimeCore| {
            core.trackers[&sid].wait_reason() == orbit_core::WaitReason::Permission
        };
        core.drain_ptys();
        assert!(asking(&core));
        core.write_input(sid, "1");
        drain_until(&mut core, "responder no terminal", |core| !asking(core));
        assert_eq!(
            core.trackers[&sid].status(),
            orbit_core::AgentStatus::Running
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn an_opencode_tab_tells_its_state_and_comes_back_to_its_conversation() {
        use std::os::unix::fs::PermissionsExt;
        let base = temp_dir("opencode");
        let project = base.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let (script, log) = (base.join("opencode"), base.join("opencode.log"));
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\n[ \"$1\" = --version ] && echo 'opencode v2.6.7' && exit 0\n\
                 echo \"$ORBIT_HOOK_URL ${{#ORBIT_HOOK_TOKEN}} $OPENCODE_CONFIG_CONTENT $*\" >> '{}'\n\
                 sleep 30\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let detected = vec![DetectedAgent::new(AgentKind::OpenCode, Some(script))];
        let mut core = boot(&base, &project);
        core.detected_agents = detected;
        let ws = core.workspaces[0].id;
        let sid = ServerBackend { core: &mut core }
            .start_agent(ws, AgentKind::OpenCode, "")
            .expect("abre o agente");
        let launched = || std::fs::read_to_string(&log).unwrap_or_default();
        drain_until(&mut core, "abrir", |_| launched().ends_with('\n'));
        assert!(launched().contains(&format!("/hook/{sid} ")));
        assert!(!launched().contains(" 0 {"), "sem o codigo do ouvinte");
        assert!(launched().contains("/opencode-plugin\""));
        assert!(launched().trim_end().ends_with("} --standalone"));

        let id = "ses_d5183de6cffe2d6NfX2mKWZQ2p";
        core.apply_hook_event(HookEvent::Conversation {
            session: sid,
            id: id.to_string(),
        });
        core.apply_hook_event(HookEvent::Waiting {
            session: sid,
            reason: orbit_core::WaitReason::Permission,
            message: None,
        });
        let reason = |core: &RuntimeCore| core.trackers[&sid].wait_reason();
        assert_eq!(reason(&core), orbit_core::WaitReason::Permission);
        core.apply_hook_event(HookEvent::Answered { session: sid });
        assert_eq!(
            core.trackers[&sid].status(),
            orbit_core::AgentStatus::Running
        );

        let kept = &core.workspaces[0].sessions[0];
        assert_eq!(kept.conversation.as_deref(), Some(id));
        let (title, cwd) = (kept.title.clone(), kept.cwd.clone());
        core.spawn_agent_session(
            ws,
            SessionId::new_v4(),
            title,
            AgentKind::OpenCode,
            LaunchMode::Restore,
            Some(id.to_string()),
            StartOptions::default(),
            cwd,
            (80, 24),
            None,
        )
        .expect("reabre");
        drain_until(&mut core, "reabrir", |_| launched().lines().count() == 2);
        assert!(launched()
            .trim_end()
            .ends_with(&format!("--session {id} --standalone")));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_enter_reaches_an_agent_on_its_own() {
        let base = temp_dir("enter");
        let project = base.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let (script, log) = fake_agent(&base);
        let mut core = boot(&base, &project);
        core.detected_agents = vec![DetectedAgent::new(AgentKind::Claude, Some(script))];
        let ws = core.workspaces[0].id;
        let reads = || std::fs::read_to_string(&log).unwrap_or_default();

        // O pedido inicial so vai depois que o agente desenhou a tela, e e enviado.
        let sid = ServerBackend { core: &mut core }
            .start_agent(ws, AgentKind::Claude, "linha 1\nlinha 2")
            .expect("abre o agente");
        drain_until(&mut core, "pedido inicial", |_| {
            reads().lines().any(|l| l == "0d")
        });
        assert_eq!(
            reads().lines().collect::<Vec<_>>(),
            [hex("\x1b[200~linha 1\nlinha 2\x1b[201~").as_str(), "0d"]
        );

        // Texto e Enter que chegam juntos do celular tambem saem separados.
        let mut backend = ServerBackend { core: &mut core };
        backend.write(sid, b"oi");
        backend.write(sid, b"\r");
        drain_until(&mut core, "segundo envio", |_| reads().lines().count() >= 4);
        assert_eq!(
            reads().lines().skip(2).collect::<Vec<_>>(),
            [hex("oi").as_str(), "0d"]
        );
        core.host.close_all();
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_shell_that_exits_leaves_the_list() {
        let base = temp_dir("exit");
        let project = base.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let mut core = boot(&base, &project);
        core.proto.device_connected("celular".to_string());
        let ws = core.workspaces[0].id;
        let mut backend = ServerBackend { core: &mut core };
        let sid = backend.open_shell(ws, None, None).expect("abre o shell");
        backend.write(sid, b"exit\n");

        let deadline = Instant::now() + Duration::from_secs(20);
        let list = loop {
            assert!(Instant::now() < deadline, "o shell nao saiu da lista");
            let (outbound, _) = core.drain_ptys();
            let list = outbound.into_iter().find_map(|(device, m)| match m {
                RemoteMessage::Workspaces { workspaces } => Some((device, workspaces)),
                _ => None,
            });
            if let Some(list) = list {
                break list;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(list.0, "celular");
        assert!(list.1[0].sessions.is_empty());
        assert_eq!(core.total_sessions(), 0);
        assert!(!core.host.contains(sid));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn what_did_not_come_back_at_boot_is_kept_for_the_next_one() {
        let base = temp_dir("restore");
        let (project, disk) = (base.join("project"), base.join("disk"));
        std::fs::create_dir_all(&project).unwrap();
        let state_dir = base.join("state");
        let session = |kind, agent_kind| PersistedSession {
            id: SessionId::new_v4(),
            title: "Sessao".to_string(),
            kind,
            agent_kind,
            conversation: None,
            model: None,
            skip_permissions: false,
            cwd: project.clone(),
            cols: 80,
            rows: 24,
        };
        let agent = session(SessionKind::Agent, Some(AgentKind::Codex));
        let away = PersistedWorkspace {
            id: WorkspaceId::new_v4(),
            name: "disco".to_string(),
            path: disk.clone(),
            linked_vaults: Vec::new(),
            sessions: vec![session(SessionKind::Shell, None)],
        };
        let saved = PersistedServerState {
            version: 1,
            workspaces: vec![away.clone()],
        };
        std::fs::create_dir_all(&state_dir).unwrap();
        save_sessions(&state_dir, &saved).unwrap();
        save_scrollbacks(
            &state_dir,
            &[(away.sessions[0].id, "tela".to_string())],
            &[away.sessions[0].id],
        );

        // Boot com o disco desmontado: a gravacao periodica nao pode apagar o que havia.
        let mut core = boot(&base, &project);
        core.workspaces[0].unrestored.push(agent.clone());
        core.persist_all();
        let kept = load_sessions(&state_dir);
        assert!(kept.workspaces.contains(&away));
        assert!(kept
            .workspaces
            .iter()
            .any(|w| w.sessions == [agent.clone()]));
        assert!(load_scrollback(&state_dir, away.sessions[0].id).is_some());

        // De volta: a sessao reabre.
        std::fs::create_dir_all(&disk).unwrap();
        let core = boot(&base, &project);
        let back = core.workspaces.iter().find(|w| w.id == away.id).unwrap();
        assert_eq!(back.sessions.len(), 1);
        core.host.close_all();
        let _ = std::fs::remove_dir_all(&base);
    }
}
