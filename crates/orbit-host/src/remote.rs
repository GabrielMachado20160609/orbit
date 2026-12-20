//! Logica pura do protocolo remoto do Orbit (sem Iced e sem tokio).
//!
//! Compartilhada entre o app desktop (`apps/orbit`) e o servidor headless (`apps/orbit-server`):
//! janelas de credito de saida de terminal, isolamento de convidados somente leitura,
//! validacoes de payload e despacho de [`RemoteMessage`] atras do trait [`HostBackend`].

use std::collections::{BTreeSet, HashMap};

use base64::Engine as _;
use chrono::DateTime;
use orbit_core::orchestrator_history::OrchestratorRunRecord;
use orbit_core::remote::{
    capabilities, error_codes, validate_remote_size, CreditWindow, RemoteAgentStatus,
    RemoteMessage, RemoteOrchestratorRun, RemoteSessionKind, RemoteSessionSummary,
    RemoteWorkspaceSummary, SequencedChunk, PROTOCOL_VERSION,
};
use orbit_core::{AgentKind, AgentStatus, SessionId, Workspace, WorkspaceId};

/// Tamanho maximo de entrada de teclado enviada por um aparelho remoto (64 KiB).
pub const MAX_REMOTE_INPUT_BYTES: usize = 64 * 1024;
/// Tamanho maximo do prompt de um agente iniciado remotamente.
pub const MAX_REMOTE_PROMPT_BYTES: usize = 8192;
/// Maximo de bytes brutos por trecho `TerminalOutput`.
pub const MAX_TERMINAL_CHUNK: usize = 8 * 1024;
/// Maximo de trechos enfileirados por assinatura antes de descartar os mais antigos.
pub const MAX_TERMINAL_QUEUE: usize = 256;
/// Quantidade padrao de rodadas do Orquestrador retornadas em `ListOrchestratorRuns`.
pub const DEFAULT_ORCHESTRATOR_RUNS: usize = 20;
/// Teto de rodadas do Orquestrador retornadas em `ListOrchestratorRuns`.
pub const MAX_ORCHESTRATOR_RUNS: usize = 50;

/// O que fazer com um pedido de convidado (aparelho que entrou por link).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestDecision {
    /// Responder como para qualquer aparelho (`Hello`, `Ping`, a aba compartilhada).
    Allow,
    /// Responder com a lista filtrada so com a aba compartilhada.
    FilteredWorkspaces,
    /// Recusar: o convidado so le uma aba.
    Deny,
}

/// Convidados leem a aba compartilhada e nada mais: nao digitam, nao abrem agentes, nao
/// aprovam, nao veem outras abas, arquivos, Git, notas nem o Orquestrador.
pub fn guest_decision(message: &RemoteMessage, shared_session: &str) -> GuestDecision {
    match message {
        RemoteMessage::Hello { .. } | RemoteMessage::Ping { .. } => GuestDecision::Allow,
        RemoteMessage::ListWorkspaces => GuestDecision::FilteredWorkspaces,
        RemoteMessage::Subscribe { session_id, .. } | RemoteMessage::Ack { session_id, .. }
            if session_id == shared_session =>
        {
            GuestDecision::Allow
        }
        _ => GuestDecision::Deny,
    }
}

/// Limite efetivo de execucoes para `ListOrchestratorRuns { limit }`.
pub fn orchestrator_runs_limit(limit: Option<u32>) -> usize {
    limit
        .map(|n| usize::try_from(n).unwrap_or(MAX_ORCHESTRATOR_RUNS))
        .unwrap_or(DEFAULT_ORCHESTRATOR_RUNS)
        .min(MAX_ORCHESTRATOR_RUNS)
}

/// Resposta `OrchestratorRuns` ordenada da mais recente para a mais antiga, limitada a `limit`.
pub fn orchestrator_runs_message(records: &[OrchestratorRunRecord], limit: usize) -> RemoteMessage {
    let mut sorted: Vec<&OrchestratorRunRecord> = records.iter().collect();
    sorted.sort_by(|a, b| {
        let parse = |s: &str| DateTime::parse_from_rfc3339(s).ok();
        parse(&b.started_at)
            .cmp(&parse(&a.started_at))
            .then_with(|| b.id.cmp(&a.id))
    });
    RemoteMessage::OrchestratorRuns {
        runs: sorted
            .into_iter()
            .take(limit)
            .map(RemoteOrchestratorRun::from)
            .collect(),
    }
}

/// Retrato dos workspaces e sessoes para `ListWorkspaces`.
pub fn workspace_summaries(
    workspaces: &[Workspace],
    status_of: impl Fn(SessionId) -> Option<AgentStatus>,
) -> Vec<RemoteWorkspaceSummary> {
    workspaces
        .iter()
        .map(|ws| RemoteWorkspaceSummary {
            id: ws.id.to_string(),
            name: ws.name.clone(),
            path: ws.cwd.display().to_string(),
            sessions: ws
                .sessions
                .iter()
                .map(|s| RemoteSessionSummary {
                    id: s.id.to_string(),
                    title: s.title.clone(),
                    kind: RemoteSessionKind::from(s.kind),
                    status: status_of(s.id)
                        .map(RemoteAgentStatus::from)
                        .unwrap_or(RemoteAgentStatus::Idle),
                })
                .collect(),
        })
        .collect()
}

/// Lista que um convidado ve: so a aba compartilhada, sem o caminho da pasta.
pub fn guest_workspace_summaries(
    workspaces: &[Workspace],
    session_id: &str,
    status_of: impl Fn(SessionId) -> Option<AgentStatus>,
) -> Vec<RemoteWorkspaceSummary> {
    filter_guest_workspaces(workspace_summaries(workspaces, status_of), session_id)
}

/// Filtra qualquer lista de `RemoteWorkspaceSummary` para expor apenas `session_id` sem paths.
pub fn filter_guest_workspaces(
    workspaces: Vec<RemoteWorkspaceSummary>,
    session_id: &str,
) -> Vec<RemoteWorkspaceSummary> {
    workspaces
        .into_iter()
        .filter_map(|mut ws| {
            ws.sessions.retain(|s| s.id == session_id);
            if ws.sessions.is_empty() {
                return None;
            }
            ws.path = String::new();
            ws.id = String::new();
            Some(ws)
        })
        .collect()
}

/// Aviso de tamanho em caracteres (`CSI 8 ; rows ; cols t`) lido pelo emulador remoto.
pub fn size_report((cols, rows): (u16, u16)) -> String {
    format!("\x1b[8;{rows};{cols}t")
}

/// Quebra `data` em trechos base64 na janela de credito, devolvendo os prontos para envio.
pub fn push_bytes(window: &mut CreditWindow, data: &[u8]) -> Vec<SequencedChunk> {
    data.chunks(MAX_TERMINAL_CHUNK)
        .filter_map(|bytes| {
            let part = base64::engine::general_purpose::STANDARD.encode(bytes);
            window.push_chunk_bounded(part, true, MAX_TERMINAL_QUEUE).0
        })
        .collect()
}

/// Constroi uma mensagem `TerminalOutput` a partir dos campos sequenciados.
pub fn terminal_output(session_id: &str, seq: u64, data: String, is_base64: bool) -> RemoteMessage {
    RemoteMessage::TerminalOutput {
        session_id: session_id.to_string(),
        seq,
        data,
        is_base64,
    }
}

/// Estado puro do protocolo remoto: janelas de credito, tamanhos reportados, conexoes e
/// ultimos status de agentes transmitidos. Sem dependencia de UI ou runtime async.
#[derive(Debug, Default)]
pub struct RemoteProtocolState {
    output_windows: HashMap<(String, String), CreditWindow>,
    output_sizes: HashMap<(String, String), (u16, u16)>,
    reported_agent_status: HashMap<String, RemoteAgentStatus>,
    connected: BTreeSet<String>,
}

impl RemoteProtocolState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn device_connected(&mut self, device_id: String) {
        self.connected.insert(device_id);
    }

    pub fn device_disconnected(&mut self, device_id: &str) {
        self.connected.remove(device_id);
        self.output_windows
            .retain(|(subscribed_device, _), _| subscribed_device != device_id);
        self.output_sizes
            .retain(|(subscribed_device, _), _| subscribed_device != device_id);
    }

    pub fn clear_all(&mut self) {
        self.connected.clear();
        self.output_windows.clear();
        self.output_sizes.clear();
    }

    pub fn is_connected(&self, device_id: &str) -> bool {
        self.connected.contains(device_id)
    }

    pub fn connected_devices(&self) -> &BTreeSet<String> {
        &self.connected
    }

    pub fn connected_count(&self) -> usize {
        self.connected.len()
    }

    /// Inicia transmissao de uma sessao para `device_id`, enviando primeiro o retrato `snapshot`.
    pub fn subscribe_terminal(
        &mut self,
        device_id: &str,
        session_id: &str,
        window: u32,
        snapshot: &[u8],
        size: (u16, u16),
    ) -> Vec<RemoteMessage> {
        let window = window.clamp(1, 128);
        let key = (device_id.to_string(), session_id.to_string());
        let mut credit = CreditWindow::new(window);
        let ready = push_bytes(&mut credit, snapshot)
            .into_iter()
            .map(|chunk| terminal_output(session_id, chunk.seq, chunk.data, chunk.is_base64))
            .collect();
        self.output_windows.insert(key.clone(), credit);
        self.output_sizes.insert(key, size);
        ready
    }

    /// Libera creditos apos `Ack` e devolve trechos enfileirados prontos para envio.
    pub fn acknowledge_terminal(
        &mut self,
        device_id: &str,
        session_id: &str,
        seq: u64,
    ) -> Vec<RemoteMessage> {
        let key = (device_id.to_string(), session_id.to_string());
        self.output_windows
            .get_mut(&key)
            .map(|window| {
                window
                    .on_ack(seq)
                    .into_iter()
                    .map(|chunk| {
                        terminal_output(session_id, chunk.seq, chunk.data, chunk.is_base64)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Enfileira saida do PTY para todos os aparelhos assinando `session_id`, precedida pelo
    /// aviso de tamanho (`CSI 8 ; rows ; cols t`) quando o grid mudou.
    pub fn publish_terminal_output(
        &mut self,
        session_id: &str,
        data: &[u8],
        size: (u16, u16),
    ) -> Vec<(String, RemoteMessage)> {
        let mut ready = Vec::new();
        for (key, window) in &mut self.output_windows {
            if key.1 != session_id {
                continue;
            }
            let mut bytes = Vec::new();
            if self.output_sizes.insert(key.clone(), size) != Some(size) {
                bytes.extend_from_slice(size_report(size).as_bytes());
            }
            bytes.extend_from_slice(data);
            for chunk in push_bytes(window, &bytes) {
                ready.push((
                    key.0.clone(),
                    terminal_output(session_id, chunk.seq, chunk.data, chunk.is_base64),
                ));
            }
        }
        ready
    }

    /// Notifica outros assinantes de `session_id` sobre mudanca de tamanho (CSI 8 ; rows ; cols t).
    pub fn notify_resize(
        &mut self,
        origin_device: &str,
        session_id: &str,
        size: (u16, u16),
    ) -> Vec<(String, RemoteMessage)> {
        let report = size_report(size);
        let mut ready = Vec::new();
        for (key, window) in &mut self.output_windows {
            if key.1 != session_id {
                continue;
            }
            let changed = self.output_sizes.insert(key.clone(), size) != Some(size);
            if key.0 == origin_device || !changed {
                continue;
            }
            for chunk in push_bytes(window, report.as_bytes()) {
                ready.push((
                    key.0.clone(),
                    terminal_output(session_id, chunk.seq, chunk.data, chunk.is_base64),
                ));
            }
        }
        ready
    }

    /// Remove assinaturas de uma sessao encerrada.
    pub fn remove_session(&mut self, session_id: &str) {
        self.output_windows.retain(|(_, sid), _| sid != session_id);
        self.output_sizes.retain(|(_, sid), _| sid != session_id);
        self.reported_agent_status.remove(session_id);
    }

    /// Gera mensagens `AgentStatus` apenas quando o status muda, filtrando aparelhos por `may_see`.
    pub fn status_notifications(
        &mut self,
        session_id: &str,
        status: RemoteAgentStatus,
        may_see: impl Fn(&str, &str) -> bool,
    ) -> Vec<(String, RemoteMessage)> {
        if self.reported_agent_status.get(session_id) == Some(&status) {
            return Vec::new();
        }
        self.reported_agent_status
            .insert(session_id.to_string(), status);
        self.connected
            .iter()
            .filter(|device_id| may_see(device_id, session_id))
            .map(|device_id| {
                (
                    device_id.clone(),
                    RemoteMessage::AgentStatus {
                        session_id: session_id.to_string(),
                        status,
                        detail: None,
                    },
                )
            })
            .collect()
    }
}

/// Contrato que o app desktop e o `orbit-server` implementam para o despachante remoto.
pub trait HostBackend {
    /// Nome anunciado no `Hello` de resposta (ex.: `"Orbit Desktop"` ou `server_name`).
    fn device_name(&self) -> String;
    /// Capacidades opcionais anunciadas no `Hello` (v2). Desktop deixa vazio; `orbit-server`
    /// anuncia `server`, `resize`, `open_shell`, `close_session`, `create_workspace`, etc.
    fn capabilities(&self) -> Vec<String> {
        Vec::new()
    }
    /// Lista atual de workspaces e sessoes.
    fn workspaces(&self) -> Vec<RemoteWorkspaceSummary>;
    /// `true` se a sessao existir e tiver um PTY vivo.
    fn session_running(&self, id: SessionId) -> bool;
    /// Retrato atual da tela (`screen_snapshot`) e tamanho `(cols, rows)`.
    fn snapshot(&self, id: SessionId) -> (String, (u16, u16));
    /// Escreve entrada de teclado vinda do cliente remoto no PTY da sessao.
    fn write(&mut self, id: SessionId, bytes: &[u8]);
    /// Inicia um agente no workspace com o prompt inicial (pode ser vazio).
    fn start_agent(
        &mut self,
        workspace: WorkspaceId,
        kind: AgentKind,
        prompt: &str,
    ) -> Result<SessionId, String>;
    /// Inicia um agente com escolha explicita de pular permissoes (quando o host suporta).
    fn start_agent_with_options(
        &mut self,
        workspace: WorkspaceId,
        kind: AgentKind,
        prompt: &str,
        _skip_permissions: bool,
    ) -> Result<SessionId, String> {
        self.start_agent(workspace, kind, prompt)
    }
    /// Inicia um novo shell no workspace.
    fn start_terminal(&mut self, workspace: WorkspaceId) -> Result<SessionId, String>;
    /// Abre shell com dimensoes iniciais opcionais (`OpenShell`, v2).
    fn open_shell(
        &mut self,
        workspace: WorkspaceId,
        _cols: Option<u16>,
        _rows: Option<u16>,
    ) -> Result<SessionId, String> {
        self.start_terminal(workspace)
    }
    /// Redimensiona o PTY e emulador da sessao (`Resize`, v2).
    fn resize(&mut self, _id: SessionId, _cols: u16, _rows: u16) -> Result<(), String> {
        Err("Resize is not supported by this host.".to_string())
    }
    /// Encerra uma sessao no servidor (`CloseSession`, v2).
    fn close_session(&mut self, _id: SessionId) -> Result<(), String> {
        Err("Closing sessions is not supported by this host.".to_string())
    }
    /// Registra novo workspace em `allowed_roots` (`CreateWorkspace`, v2).
    fn create_workspace(&mut self, _name: &str, _path: &str) -> Result<(), String> {
        Err("Creating workspaces is not supported by this host.".to_string())
    }
    /// Agentes instalados e disponiveis neste host (na ordem de preferencia).
    fn available_agents(&self) -> Vec<AgentKind>;
    /// Rodadas recentes do Orquestrador, ja ordenadas e limitadas a `limit`.
    fn orchestrator_runs(&self, _limit: usize) -> RemoteMessage {
        RemoteMessage::OrchestratorRuns { runs: Vec::new() }
    }
    /// Registros recentes de acesso (`AccessLog`, v2).
    fn access_log(&self, _limit: usize) -> Vec<String> {
        Vec::new()
    }
}

/// Resultado de [`dispatch_or_passthrough`]: mensagens prontas para enviar ou a mensagem
/// original para extensoes especificas do host (arquivos, Git, notas, uso, etc.).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchOutcome {
    /// Mensagem tratada pelo nucleo do protocolo; envie cada `(device_id, msg)`.
    Handled(Vec<(String, RemoteMessage)>),
    /// Mensagem de extensao nao tratada pelo nucleo (somente para donos; convidados ja sao
    /// barrados antes com `READ_ONLY`).
    Unhandled(RemoteMessage),
}

/// Resolve o `AgentKind` pedido pelo cliente (`provider`) contra os agentes disponiveis.
pub fn resolve_agent_kind(
    available: &[AgentKind],
    provider: Option<&str>,
) -> Result<AgentKind, (&'static str, &'static str)> {
    let provider = provider.map(str::trim).filter(|s| !s.is_empty());
    match provider {
        Some(wanted) => available
            .iter()
            .copied()
            .find(|kind| {
                kind.binary().eq_ignore_ascii_case(wanted)
                    || kind.tab_title().eq_ignore_ascii_case(wanted)
                    || kind.display_name().eq_ignore_ascii_case(wanted)
            })
            .ok_or((
                error_codes::INVALID_PAYLOAD,
                "The requested agent provider is unavailable.",
            )),
        None => available.first().copied().ok_or((
            error_codes::INTERNAL_ERROR,
            "No agent provider is available.",
        )),
    }
}

/// Despacha uma [`RemoteMessage`] aplicando isolamento de convidados (`guest_session`),
/// validacoes de payload e controle de janela de credito.
///
/// Devolve [`DispatchOutcome::Handled`] para mensagens do protocolo base (e para qualquer
/// mensagem bloqueada a convidados) ou [`DispatchOutcome::Unhandled`] para extensoes.
pub fn dispatch_or_passthrough<B: HostBackend>(
    backend: &mut B,
    proto: &mut RemoteProtocolState,
    device_id: &str,
    guest_session: Option<&str>,
    message: RemoteMessage,
) -> DispatchOutcome {
    if let Some(shared_session) = guest_session {
        match guest_decision(&message, shared_session) {
            GuestDecision::Allow => {}
            GuestDecision::FilteredWorkspaces => {
                let workspaces = filter_guest_workspaces(backend.workspaces(), shared_session);
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Workspaces { workspaces },
                )]);
            }
            GuestDecision::Deny => {
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::READ_ONLY.to_string(),
                        message: "This link only shows one tab, read-only.".to_string(),
                    },
                )]);
            }
        }
    }

    match message {
        RemoteMessage::Hello { .. } => DispatchOutcome::Handled(vec![(
            device_id.to_string(),
            RemoteMessage::Hello {
                version: PROTOCOL_VERSION,
                device_name: backend.device_name(),
                capabilities: backend.capabilities(),
            },
        )]),
        RemoteMessage::Ping { nonce } => {
            DispatchOutcome::Handled(vec![(device_id.to_string(), RemoteMessage::Pong { nonce })])
        }
        RemoteMessage::ListWorkspaces => DispatchOutcome::Handled(vec![(
            device_id.to_string(),
            RemoteMessage::Workspaces {
                workspaces: backend.workspaces(),
            },
        )]),
        RemoteMessage::ListOrchestratorRuns { limit } => {
            let reply = backend.orchestrator_runs(orchestrator_runs_limit(limit));
            DispatchOutcome::Handled(vec![(device_id.to_string(), reply)])
        }
        RemoteMessage::Subscribe { session_id, window } => {
            let parsed = session_id.parse::<SessionId>().ok();
            if let Some(id) = parsed.filter(|id| backend.session_running(*id)) {
                let (snapshot, size) = backend.snapshot(id);
                let out = proto
                    .subscribe_terminal(device_id, &session_id, window, snapshot.as_bytes(), size)
                    .into_iter()
                    .map(|m| (device_id.to_string(), m))
                    .collect();
                DispatchOutcome::Handled(out)
            } else {
                DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::SESSION_NOT_FOUND.to_string(),
                        message: "The requested session is not running.".to_string(),
                    },
                )])
            }
        }
        RemoteMessage::Ack { session_id, seq } => {
            let out = proto
                .acknowledge_terminal(device_id, &session_id, seq)
                .into_iter()
                .map(|m| (device_id.to_string(), m))
                .collect();
            DispatchOutcome::Handled(out)
        }
        RemoteMessage::Input { session_id, data } => {
            if data.len() > MAX_REMOTE_INPUT_BYTES {
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::INVALID_PAYLOAD.to_string(),
                        message: "Terminal input exceeds 64 KiB.".to_string(),
                    },
                )]);
            }
            let parsed = session_id.parse::<SessionId>().ok();
            if let Some(id) = parsed.filter(|id| backend.session_running(*id)) {
                backend.write(id, data.as_bytes());
                DispatchOutcome::Handled(Vec::new())
            } else {
                DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::SESSION_NOT_FOUND.to_string(),
                        message: "The requested session is not running.".to_string(),
                    },
                )])
            }
        }
        RemoteMessage::StartAgent {
            workspace_id,
            prompt,
            provider,
            skip_permissions,
        } => {
            if prompt.len() > MAX_REMOTE_PROMPT_BYTES {
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::INVALID_PAYLOAD.to_string(),
                        message: "Agent prompt must be at most 8192 bytes.".to_string(),
                    },
                )]);
            }
            let Some(workspace_id) = workspace_id.parse::<WorkspaceId>().ok() else {
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::WORKSPACE_NOT_FOUND.to_string(),
                        message: "The requested workspace does not exist.".to_string(),
                    },
                )]);
            };
            let available = backend.available_agents();
            let kind = match resolve_agent_kind(&available, provider.as_deref()) {
                Ok(kind) => kind,
                Err((code, message)) => {
                    return DispatchOutcome::Handled(vec![(
                        device_id.to_string(),
                        RemoteMessage::Error {
                            code: code.to_string(),
                            message: message.to_string(),
                        },
                    )]);
                }
            };
            match backend.start_agent_with_options(workspace_id, kind, &prompt, skip_permissions) {
                Ok(session_id) => {
                    let workspaces = backend.workspaces();
                    DispatchOutcome::Handled(vec![
                        (
                            device_id.to_string(),
                            RemoteMessage::AgentStatus {
                                session_id: session_id.to_string(),
                                status: RemoteAgentStatus::Running,
                                detail: Some("Sessão do agente iniciada".to_string()),
                            },
                        ),
                        (
                            device_id.to_string(),
                            RemoteMessage::Workspaces { workspaces },
                        ),
                        (
                            device_id.to_string(),
                            RemoteMessage::SessionStarted {
                                session_id: session_id.to_string(),
                            },
                        ),
                    ])
                }
                Err(message) => DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::INTERNAL_ERROR.to_string(),
                        message,
                    },
                )]),
            }
        }
        RemoteMessage::StartTerminal { workspace_id } => {
            let Some(workspace_id) = workspace_id.parse::<WorkspaceId>().ok() else {
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::WORKSPACE_NOT_FOUND.to_string(),
                        message: "The requested workspace does not exist.".to_string(),
                    },
                )]);
            };
            match backend.start_terminal(workspace_id) {
                Ok(session_id) => {
                    let workspaces = backend.workspaces();
                    DispatchOutcome::Handled(vec![
                        (
                            device_id.to_string(),
                            RemoteMessage::Workspaces { workspaces },
                        ),
                        (
                            device_id.to_string(),
                            RemoteMessage::SessionStarted {
                                session_id: session_id.to_string(),
                            },
                        ),
                    ])
                }
                Err(message) => DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::INTERNAL_ERROR.to_string(),
                        message,
                    },
                )]),
            }
        }
        RemoteMessage::Resize {
            session_id,
            cols,
            rows,
        } => {
            if !backend
                .capabilities()
                .iter()
                .any(|c| c == capabilities::RESIZE)
            {
                return DispatchOutcome::Handled(Vec::new());
            }
            if let Err(message) = validate_remote_size(cols, rows) {
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::INVALID_PAYLOAD.to_string(),
                        message,
                    },
                )]);
            }
            let parsed = session_id.parse::<SessionId>().ok();
            let Some(id) = parsed.filter(|id| backend.session_running(*id)) else {
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::SESSION_NOT_FOUND.to_string(),
                        message: "The requested session is not running.".to_string(),
                    },
                )]);
            };
            match backend.resize(id, cols, rows) {
                Ok(()) => DispatchOutcome::Handled(proto.notify_resize(
                    device_id,
                    &session_id,
                    (cols, rows),
                )),
                Err(message) => DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::INTERNAL_ERROR.to_string(),
                        message,
                    },
                )]),
            }
        }
        RemoteMessage::OpenShell {
            workspace_id,
            cols,
            rows,
        } => {
            if !backend
                .capabilities()
                .iter()
                .any(|c| c == capabilities::OPEN_SHELL)
            {
                return DispatchOutcome::Handled(Vec::new());
            }
            if let (Some(c), Some(r)) = (cols, rows) {
                if let Err(message) = validate_remote_size(c, r) {
                    return DispatchOutcome::Handled(vec![(
                        device_id.to_string(),
                        RemoteMessage::Error {
                            code: error_codes::INVALID_PAYLOAD.to_string(),
                            message,
                        },
                    )]);
                }
            }
            let Some(workspace_id) = workspace_id.parse::<WorkspaceId>().ok() else {
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::WORKSPACE_NOT_FOUND.to_string(),
                        message: "The requested workspace does not exist.".to_string(),
                    },
                )]);
            };
            match backend.open_shell(workspace_id, cols, rows) {
                Ok(session_id) => {
                    let workspaces = backend.workspaces();
                    DispatchOutcome::Handled(vec![
                        (
                            device_id.to_string(),
                            RemoteMessage::Workspaces { workspaces },
                        ),
                        (
                            device_id.to_string(),
                            RemoteMessage::SessionOpened {
                                session_id: session_id.to_string(),
                            },
                        ),
                    ])
                }
                Err(message) => DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::INTERNAL_ERROR.to_string(),
                        message,
                    },
                )]),
            }
        }
        RemoteMessage::CloseSession { session_id } => {
            if !backend
                .capabilities()
                .iter()
                .any(|c| c == capabilities::CLOSE_SESSION)
            {
                return DispatchOutcome::Handled(Vec::new());
            }
            let Some(id) = session_id
                .parse::<SessionId>()
                .ok()
                .filter(|id| backend.session_running(*id))
            else {
                return DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::SESSION_NOT_FOUND.to_string(),
                        message: "The requested session is not running.".to_string(),
                    },
                )]);
            };
            match backend.close_session(id) {
                Ok(()) => {
                    proto.remove_session(&session_id);
                    let workspaces = backend.workspaces();
                    let out = proto
                        .connected_devices()
                        .iter()
                        .map(|dev| {
                            (
                                dev.clone(),
                                RemoteMessage::Workspaces {
                                    workspaces: workspaces.clone(),
                                },
                            )
                        })
                        .collect();
                    DispatchOutcome::Handled(out)
                }
                Err(message) => DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::INTERNAL_ERROR.to_string(),
                        message,
                    },
                )]),
            }
        }
        RemoteMessage::CreateWorkspace { name, path } => {
            if !backend
                .capabilities()
                .iter()
                .any(|c| c == capabilities::CREATE_WORKSPACE)
            {
                return DispatchOutcome::Handled(Vec::new());
            }
            match backend.create_workspace(&name, &path) {
                Ok(()) => {
                    let workspaces = backend.workspaces();
                    DispatchOutcome::Handled(vec![(
                        device_id.to_string(),
                        RemoteMessage::Workspaces { workspaces },
                    )])
                }
                Err(message) => DispatchOutcome::Handled(vec![(
                    device_id.to_string(),
                    RemoteMessage::Error {
                        code: error_codes::INVALID_PAYLOAD.to_string(),
                        message,
                    },
                )]),
            }
        }
        RemoteMessage::AccessLog { limit } => {
            if !backend
                .capabilities()
                .iter()
                .any(|c| c == capabilities::ACCESS_LOG)
            {
                return DispatchOutcome::Handled(Vec::new());
            }
            let cap = limit.unwrap_or(50).clamp(1, 500) as usize;
            let entries = backend.access_log(cap);
            DispatchOutcome::Handled(vec![(
                device_id.to_string(),
                RemoteMessage::AccessLogResult { entries },
            )])
        }
        RemoteMessage::ApprovalDecision { id, .. } => DispatchOutcome::Handled(vec![(
            device_id.to_string(),
            RemoteMessage::Error {
                code: error_codes::APPROVAL_NOT_FOUND.to_string(),
                message: format!("No pending approval exists for {id}."),
            },
        )]),
        other => DispatchOutcome::Unhandled(other),
    }
}

/// Forma simplificada de [`dispatch_or_passthrough`]: devolve as mensagens geradas e ignora
/// mensagens nao tratadas.
pub fn dispatch<B: HostBackend>(
    backend: &mut B,
    proto: &mut RemoteProtocolState,
    device_id: &str,
    guest_session: Option<&str>,
    message: RemoteMessage,
) -> Vec<(String, RemoteMessage)> {
    match dispatch_or_passthrough(backend, proto, device_id, guest_session, message) {
        DispatchOutcome::Handled(messages) => messages,
        DispatchOutcome::Unhandled(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeBackend {
        ws_id: WorkspaceId,
        sess_id: SessionId,
        written: Vec<(SessionId, Vec<u8>)>,
        started_agents: Vec<(WorkspaceId, AgentKind, String)>,
        started_shells: Vec<WorkspaceId>,
        agents: Vec<AgentKind>,
    }

    impl FakeBackend {
        fn new() -> Self {
            Self {
                ws_id: WorkspaceId::new_v4(),
                sess_id: SessionId::new_v4(),
                written: Vec::new(),
                started_agents: Vec::new(),
                started_shells: Vec::new(),
                agents: vec![AgentKind::Claude, AgentKind::Codex],
            }
        }
    }

    impl HostBackend for FakeBackend {
        fn device_name(&self) -> String {
            "Orbit Test".to_string()
        }

        fn workspaces(&self) -> Vec<RemoteWorkspaceSummary> {
            vec![RemoteWorkspaceSummary {
                id: self.ws_id.to_string(),
                name: "orbit".to_string(),
                path: "/tmp/orbit".to_string(),
                sessions: vec![RemoteSessionSummary {
                    id: self.sess_id.to_string(),
                    title: "Shell 1".to_string(),
                    kind: RemoteSessionKind::Shell,
                    status: RemoteAgentStatus::Idle,
                }],
            }]
        }

        fn session_running(&self, id: SessionId) -> bool {
            id == self.sess_id
        }

        fn snapshot(&self, _id: SessionId) -> (String, (u16, u16)) {
            ("\x1b[8;24;80t$ ".to_string(), (80, 24))
        }

        fn write(&mut self, id: SessionId, bytes: &[u8]) {
            self.written.push((id, bytes.to_vec()));
        }

        fn start_agent(
            &mut self,
            workspace: WorkspaceId,
            kind: AgentKind,
            prompt: &str,
        ) -> Result<SessionId, String> {
            self.started_agents
                .push((workspace, kind, prompt.to_string()));
            Ok(SessionId::new_v4())
        }

        fn start_terminal(&mut self, workspace: WorkspaceId) -> Result<SessionId, String> {
            self.started_shells.push(workspace);
            Ok(SessionId::new_v4())
        }

        fn available_agents(&self) -> Vec<AgentKind> {
            self.agents.clone()
        }
    }

    #[test]
    fn dispatch_handles_input_limits_and_session_lookup() {
        let mut backend = FakeBackend::new();
        let mut proto = RemoteProtocolState::new();
        let sess_id = backend.sess_id.to_string();

        // Input over 64 KiB is rejected.
        let big = "x".repeat(MAX_REMOTE_INPUT_BYTES + 1);
        let out = dispatch(
            &mut backend,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::Input {
                session_id: sess_id.clone(),
                data: big,
            },
        );
        assert!(matches!(
            out.as_slice(),
            [(_, RemoteMessage::Error { code, .. })] if code == error_codes::INVALID_PAYLOAD
        ));
        assert!(backend.written.is_empty());

        // Valid input writes to backend.
        let out = dispatch(
            &mut backend,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::Input {
                session_id: sess_id,
                data: "echo ok\n".to_string(),
            },
        );
        assert!(out.is_empty());
        assert_eq!(backend.written.len(), 1);
        assert_eq!(backend.written[0].1, b"echo ok\n");

        // Unknown session returns SESSION_NOT_FOUND.
        let out = dispatch(
            &mut backend,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::Input {
                session_id: SessionId::new_v4().to_string(),
                data: "ls\n".to_string(),
            },
        );
        assert!(matches!(
            out.as_slice(),
            [(_, RemoteMessage::Error { code, .. })] if code == error_codes::SESSION_NOT_FOUND
        ));
    }

    #[test]
    fn dispatch_enforces_guest_read_only_isolation() {
        let mut backend = FakeBackend::new();
        let mut proto = RemoteProtocolState::new();
        let shared = backend.sess_id.to_string();

        // Guest ListWorkspaces strips path and id.
        let out = dispatch(
            &mut backend,
            &mut proto,
            "guest-1",
            Some(&shared),
            RemoteMessage::ListWorkspaces,
        );
        let [(_, RemoteMessage::Workspaces { workspaces })] = out.as_slice() else {
            panic!("expected filtered Workspaces");
        };
        assert_eq!(workspaces.len(), 1);
        assert!(workspaces[0].path.is_empty());
        assert!(workspaces[0].id.is_empty());

        // Guest Input, StartAgent, ListDir, GitStatus are all denied with READ_ONLY.
        for msg in [
            RemoteMessage::Input {
                session_id: shared.clone(),
                data: "rm -rf /\n".into(),
            },
            RemoteMessage::StartAgent {
                workspace_id: backend.ws_id.to_string(),
                prompt: "oi".into(),
                provider: None,
                skip_permissions: false,
            },
            RemoteMessage::Resize {
                session_id: shared.clone(),
                cols: 120,
                rows: 40,
            },
            RemoteMessage::OpenShell {
                workspace_id: backend.ws_id.to_string(),
                cols: Some(80),
                rows: Some(24),
            },
            RemoteMessage::CloseSession {
                session_id: shared.clone(),
            },
            RemoteMessage::CreateWorkspace {
                name: "x".into(),
                path: "/tmp".into(),
            },
            RemoteMessage::ListDir {
                workspace_id: backend.ws_id.to_string(),
                path: String::new(),
            },
            RemoteMessage::GitStatus {
                workspace_id: backend.ws_id.to_string(),
            },
            RemoteMessage::Subscribe {
                session_id: SessionId::new_v4().to_string(),
                window: 16,
            },
        ] {
            let out = dispatch(&mut backend, &mut proto, "guest-1", Some(&shared), msg);
            assert!(matches!(
                out.as_slice(),
                [(_, RemoteMessage::Error { code, .. })] if code == error_codes::READ_ONLY
            ));
        }
        assert!(backend.written.is_empty());

        // Guest Subscribe to the shared session succeeds and sends snapshot.
        let out = dispatch(
            &mut backend,
            &mut proto,
            "guest-1",
            Some(&shared),
            RemoteMessage::Subscribe {
                session_id: shared.clone(),
                window: 16,
            },
        );
        assert!(matches!(
            out.as_slice(),
            [(_, RemoteMessage::TerminalOutput { seq: 1, .. })]
        ));
    }

    #[test]
    fn dispatch_validates_start_agent_prompt_and_provider() {
        let mut backend = FakeBackend::new();
        let mut proto = RemoteProtocolState::new();
        let ws_id = backend.ws_id.to_string();

        // Prompt > 8192 bytes fails.
        let out = dispatch(
            &mut backend,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::StartAgent {
                workspace_id: ws_id.clone(),
                prompt: "a".repeat(MAX_REMOTE_PROMPT_BYTES + 1),
                provider: None,
                skip_permissions: false,
            },
        );
        assert!(matches!(
            out.as_slice(),
            [(_, RemoteMessage::Error { code, .. })] if code == error_codes::INVALID_PAYLOAD
        ));

        // Unavailable provider fails.
        let out = dispatch(
            &mut backend,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::StartAgent {
                workspace_id: ws_id.clone(),
                prompt: "oi".into(),
                provider: Some("gemini".into()),
                skip_permissions: false,
            },
        );
        assert!(matches!(
            out.as_slice(),
            [(_, RemoteMessage::Error { code, .. })] if code == error_codes::INVALID_PAYLOAD
        ));

        // Valid StartAgent emits AgentStatus + Workspaces + SessionStarted.
        let out = dispatch(
            &mut backend,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::StartAgent {
                workspace_id: ws_id,
                prompt: "rodar testes".into(),
                provider: Some("codex".into()),
                skip_permissions: true,
            },
        );
        assert_eq!(out.len(), 3);
        assert!(matches!(out[0].1, RemoteMessage::AgentStatus { .. }));
        assert!(matches!(out[1].1, RemoteMessage::Workspaces { .. }));
        assert!(matches!(out[2].1, RemoteMessage::SessionStarted { .. }));
        assert_eq!(backend.started_agents[0].1, AgentKind::Codex);
    }

    #[test]
    fn dispatch_passes_through_extension_messages_for_owners() {
        let mut backend = FakeBackend::new();
        let mut proto = RemoteProtocolState::new();
        let ws_id = backend.ws_id.to_string();
        let res = dispatch_or_passthrough(
            &mut backend,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::ListDir {
                workspace_id: ws_id,
                path: "src".into(),
            },
        );
        assert!(matches!(
            res,
            DispatchOutcome::Unhandled(RemoteMessage::ListDir { .. })
        ));
    }

    #[test]
    fn dispatch_v2_capabilities_gate_resize_open_close_and_create() {
        struct ServerBackend {
            ws_id: WorkspaceId,
            sess_id: SessionId,
            resized: Vec<(SessionId, u16, u16)>,
            closed: Vec<SessionId>,
            created: Vec<(String, String)>,
            caps: Vec<String>,
        }
        impl HostBackend for ServerBackend {
            fn device_name(&self) -> String {
                "Oracle Server".into()
            }
            fn capabilities(&self) -> Vec<String> {
                self.caps.clone()
            }
            fn workspaces(&self) -> Vec<RemoteWorkspaceSummary> {
                vec![RemoteWorkspaceSummary {
                    id: self.ws_id.to_string(),
                    name: "orbit".into(),
                    path: "/srv/orbit".into(),
                    sessions: vec![],
                }]
            }
            fn session_running(&self, id: SessionId) -> bool {
                id == self.sess_id
            }
            fn snapshot(&self, _id: SessionId) -> (String, (u16, u16)) {
                (String::new(), (80, 24))
            }
            fn write(&mut self, _id: SessionId, _bytes: &[u8]) {}
            fn start_agent(
                &mut self,
                _w: WorkspaceId,
                _k: AgentKind,
                _p: &str,
            ) -> Result<SessionId, String> {
                Ok(SessionId::new_v4())
            }
            fn start_terminal(&mut self, _w: WorkspaceId) -> Result<SessionId, String> {
                Ok(SessionId::new_v4())
            }
            fn open_shell(
                &mut self,
                _w: WorkspaceId,
                _c: Option<u16>,
                _r: Option<u16>,
            ) -> Result<SessionId, String> {
                Ok(SessionId::new_v4())
            }
            fn resize(&mut self, id: SessionId, cols: u16, rows: u16) -> Result<(), String> {
                self.resized.push((id, cols, rows));
                Ok(())
            }
            fn close_session(&mut self, id: SessionId) -> Result<(), String> {
                self.closed.push(id);
                Ok(())
            }
            fn create_workspace(&mut self, name: &str, path: &str) -> Result<(), String> {
                self.created.push((name.into(), path.into()));
                Ok(())
            }
            fn available_agents(&self) -> Vec<AgentKind> {
                vec![AgentKind::Claude]
            }
        }

        // Desktop-like host without v2 capabilities silently ignores v2 messages.
        let mut desktop = ServerBackend {
            ws_id: WorkspaceId::new_v4(),
            sess_id: SessionId::new_v4(),
            resized: Vec::new(),
            closed: Vec::new(),
            created: Vec::new(),
            caps: Vec::new(),
        };
        let mut proto = RemoteProtocolState::new();
        let sid = desktop.sess_id.to_string();
        assert!(dispatch(
            &mut desktop,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::Resize {
                session_id: sid.clone(),
                cols: 120,
                rows: 40,
            }
        )
        .is_empty());
        assert!(desktop.resized.is_empty());

        // Server host advertises capabilities and handles Resize/OpenShell/CloseSession/CreateWorkspace.
        let mut srv = ServerBackend {
            ws_id: WorkspaceId::new_v4(),
            sess_id: SessionId::new_v4(),
            resized: Vec::new(),
            closed: Vec::new(),
            created: Vec::new(),
            caps: vec![
                capabilities::SERVER.into(),
                capabilities::RESIZE.into(),
                capabilities::OPEN_SHELL.into(),
                capabilities::CLOSE_SESSION.into(),
                capabilities::CREATE_WORKSPACE.into(),
            ],
        };
        let mut proto = RemoteProtocolState::new();
        proto.device_connected("dev-1".into());
        proto.device_connected("dev-2".into());
        let sid = srv.sess_id.to_string();
        let wid = srv.ws_id.to_string();
        let _ = proto.subscribe_terminal("dev-1", &sid, 16, b"", (80, 24));
        let _ = proto.subscribe_terminal("dev-2", &sid, 16, b"", (80, 24));

        // Resize notifies dev-2 (the other subscriber) with CSI 8 ; rows ; cols t.
        let out = dispatch(
            &mut srv,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::Resize {
                session_id: sid.clone(),
                cols: 132,
                rows: 42,
            },
        );
        assert_eq!(srv.resized, vec![(srv.sess_id, 132, 42)]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, "dev-2");

        // Out-of-range resize fails.
        let out = dispatch(
            &mut srv,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::Resize {
                session_id: sid.clone(),
                cols: 10,
                rows: 40,
            },
        );
        assert!(matches!(
            out.as_slice(),
            [(_, RemoteMessage::Error { code, .. })] if code == error_codes::INVALID_PAYLOAD
        ));

        // OpenShell replies with Workspaces + SessionOpened.
        let out = dispatch(
            &mut srv,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::OpenShell {
                workspace_id: wid,
                cols: Some(100),
                rows: Some(30),
            },
        );
        assert_eq!(out.len(), 2);
        assert!(matches!(out[1].1, RemoteMessage::SessionOpened { .. }));

        // CreateWorkspace + CloseSession.
        let out = dispatch(
            &mut srv,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::CreateWorkspace {
                name: "demo".into(),
                path: "/srv/demo".into(),
            },
        );
        assert!(matches!(
            out.as_slice(),
            [(_, RemoteMessage::Workspaces { .. })]
        ));
        assert_eq!(srv.created.len(), 1);

        let out = dispatch(
            &mut srv,
            &mut proto,
            "dev-1",
            None,
            RemoteMessage::CloseSession { session_id: sid },
        );
        assert_eq!(srv.closed, vec![srv.sess_id]);
        assert_eq!(out.len(), 2);
    }
}
