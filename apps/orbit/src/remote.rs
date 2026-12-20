//! Orbit Remote (desktop side): persisted settings, connection state machine,
//! reconnecting relay subscription and minimal message handling.
//!
//! The view lives in [`crate::remote_settings`]; `app.rs` only owns a
//! [`RemoteState`] field and forwards [`RemoteMsg`] values.
//!
//! TODO(Fase B): stream terminals (Subscribe/Ack/TerminalOutput/Input), agent
//! status, approvals and StartAgent. For now only Hello, Ping and
//! ListWorkspaces are answered; every other message is logged and ignored.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::i18n::{tr, trf};
use base64::Engine;
use chrono::{DateTime, Utc};
use iced::futures::{SinkExt, Stream};
use iced::{Subscription, Task};
use orbit_core::orchestrator_history::OrchestratorRunRecord;
#[cfg(test)]
use orbit_core::remote::PROTOCOL_VERSION;
use orbit_core::remote::{
    CreditWindow, RemoteAgentStatus, RemoteMessage, RemoteOrchestratorRun, RemoteSessionKind,
    RemoteSessionSummary, RemoteWorkspaceSummary,
};
use orbit_core::{AgentStatus, RemoteConfig, SessionId, Workspace};
use orbit_remote_client::{
    decode_key_b64, safety_number, to_ws_endpoint, ClientError, DesktopEvent, DesktopHandle,
    DesktopIdentity, PairedDevice, PairingOffer, PushReason,
};
use qrcode::{Color as QrColor, EcLevel, QrCode};
use serde::{Deserialize, Serialize};

/// File (inside the Orbit config dir) holding relay URL, identity and devices.
pub const REMOTE_FILE_NAME: &str = "remote.json";
/// Name the desktop announces in `Hello` replies.
#[cfg(test)]
const DESKTOP_HELLO_NAME: &str = "Orbit Desktop";
const MAX_BACKOFF_SECS: u64 = 30;
const MAX_ERROR_CHARS: usize = 90;
/// Longest label accepted when renaming a paired device.
pub const MAX_DEVICE_NAME_CHARS: usize = 40;
const MAX_TERMINAL_QUEUE: usize = 256;
const MAX_TERMINAL_CHUNK: usize = 8 * 1024;
/// Runs returned by `ListOrchestratorRuns` when the phone sends no limit.
pub const DEFAULT_ORCHESTRATOR_RUNS: usize = 20;
/// Upper bound for `ListOrchestratorRuns.limit`.
pub const MAX_ORCHESTRATOR_RUNS: usize = 50;

/// Persisted Orbit Remote settings (`remote.json`, mode 0600 on Unix because
/// it contains the desktop's static private key).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteSettings {
    /// Legacy-only field, read for migration from earlier Orbit Remote builds.
    /// The relay URL now belongs in `config.toml` (`AppConfig.remote`).
    #[serde(default, skip_serializing)]
    pub relay_url: String,
    /// Desktop static identity, generated the first time a relay is set.
    #[serde(default)]
    pub identity: Option<DesktopIdentity>,
    /// Devices authorized to reconnect.
    #[serde(default)]
    pub devices: Vec<PairedDevice>,
    /// Send a content-free Web Push wake-up to paired phones when an agent
    /// awaits input or finishes (default on).
    #[serde(default = "default_push_notifications")]
    pub push_notifications: bool,
    /// Convidados que entraram por um link de compartilhamento: veem uma aba só, sem digitar.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shares: Vec<ShareGrant>,
}

/// Quanto tempo um convidado pode acompanhar a aba depois de abrir o link.
pub const SHARE_DURATION_HOURS: i64 = 8;

/// Acesso de um convidado (aparelho pareado por link) a uma aba, só para ler.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareGrant {
    pub device_id: String,
    pub session_id: String,
    pub title: String,
    pub expires_at: DateTime<Utc>,
}

/// Link de compartilhamento ainda não aberto (oferta de pareamento de uso único).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareOffer {
    pub offer: PairingOffer,
    pub session_id: String,
    pub title: String,
}

impl ShareOffer {
    /// Endereço para mandar ao convidado: o de pareamento com `ro=1` no fragmento, para o
    /// app do celular abrir só a aba, sem teclado.
    pub fn link(&self) -> String {
        share_link(&self.offer.pairing_url)
    }
}

fn share_link(pairing_url: &str) -> String {
    if pairing_url.contains('#') {
        format!("{pairing_url}&ro=1")
    } else {
        format!("{pairing_url}#ro=1")
    }
}

fn default_push_notifications() -> bool {
    true
}

impl Default for RemoteSettings {
    fn default() -> Self {
        Self {
            relay_url: String::new(),
            identity: None,
            devices: Vec::new(),
            push_notifications: default_push_notifications(),
            shares: Vec::new(),
        }
    }
}

impl RemoteSettings {
    pub fn path_in(config_dir: &Path) -> PathBuf {
        config_dir.join(REMOTE_FILE_NAME)
    }

    /// Loads settings, defaulting only when the file does not exist.
    pub fn load(path: &Path) -> io::Result<Self> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        let storage = orbit_core::OrbitStorage::new(parent);
        match storage.load_remote::<Self>()? {
            Some(settings) => Ok(settings.sanitized()),
            None => Ok(Self::default()),
        }
    }

    /// Atomically writes settings and restricts permissions to the owner.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        orbit_core::OrbitStorage::new(parent).save_remote(self)
    }

    fn sanitized(mut self) -> Self {
        self.relay_url = normalize_relay_url(&self.relay_url);
        let mut seen = BTreeSet::new();
        self.devices.retain(|d| seen.insert(d.device_id.clone()));
        self
    }

    pub fn is_enabled(&self) -> bool {
        !self.relay_url.is_empty()
    }
}

/// Trims whitespace and trailing slashes from a relay URL.
pub fn normalize_relay_url(raw: &str) -> String {
    raw.trim().trim_end_matches('/').to_string()
}

/// Validates a (normalized) relay URL; empty is valid and means "off".
pub fn validate_relay_url(url: &str) -> Result<(), String> {
    if url.is_empty() {
        return Ok(());
    }
    to_ws_endpoint(url, "/ws/desktop")
        .map(|_| ())
        .map_err(|_| tr("Use uma URL http://, https://, ws:// ou wss://").to_string())
}

/// Exponential reconnect delay: 1, 2, 4, 8, 16, 30, 30... seconds.
pub fn backoff_delay(attempt: u32) -> Duration {
    let exp = attempt.saturating_sub(1).min(16);
    Duration::from_secs((1u64 << exp).min(MAX_BACKOFF_SECS))
}

/// Connection status shown in Settings and in the status bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionStatus {
    Off,
    Connecting { attempt: u32 },
    Connected,
    Reconnecting { attempt: u32 },
    Error { message: String },
}

impl ConnectionStatus {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Off => tr("Desligado"),
            Self::Connecting { .. } => tr("Conectando"),
            Self::Connected => tr("Conectado"),
            Self::Reconnecting { .. } => tr("Reconectando"),
            Self::Error { .. } => tr("Erro"),
        }
    }
}

/// QR matrix ready to be drawn (`dark[y * width + x]`), without quiet zone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrMatrix {
    pub width: usize,
    pub dark: Vec<bool>,
}

impl QrMatrix {
    pub fn encode(data: &str) -> Option<Self> {
        let code = QrCode::with_error_correction_level(data.as_bytes(), EcLevel::M).ok()?;
        let width = code.width();
        let dark = code
            .to_colors()
            .into_iter()
            .map(|c| c == QrColor::Dark)
            .collect();
        Some(Self { width, dark })
    }

    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        self.dark.get(y * self.width + x).copied().unwrap_or(false)
    }
}

/// Pairing panel state.
#[derive(Debug, Clone, PartialEq)]
pub enum PairingUi {
    Idle,
    Requesting,
    Showing { offer: PairingOffer, qr: QrMatrix },
    Done { device_name: String },
    Failed(String),
}

/// `DesktopHandle` wrapper so it can travel inside `Message` (Debug + Clone).
#[derive(Clone)]
pub struct RemoteHandle(pub DesktopHandle);

impl fmt::Debug for RemoteHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RemoteHandle({})", self.0.desktop_id())
    }
}

/// Events produced by the reconnecting relay worker subscription.
#[derive(Debug, Clone)]
pub enum WorkerEvent {
    Connecting { attempt: u32 },
    Connected(RemoteHandle),
    Event(DesktopEvent),
    Lost { message: String },
}

#[derive(Debug, Clone)]
pub enum RemoteMsg {
    UrlInputChanged(String),
    ApplyUrl,
    ClearUrl,
    CopyPairingLink,
    OpenSettings,
    Worker(u64, WorkerEvent),
    RequestPairing,
    PairingReady(u64, Result<PairingOffer, String>),
    CancelPairing,
    Tick,
    Revoke(String),
    RenameStart(String),
    RenameInput(String),
    RenameSave,
    RenameCancel,
    SetPushNotifications(bool),
    RevokeDone(String, Result<(), String>),
    Sent(Result<(), String>),
    /// Pede um link de uso único para um convidado acompanhar a aba `session_id`.
    RequestShare {
        session_id: String,
        title: String,
    },
    ShareReady(u64, String, String, Result<PairingOffer, String>),
    /// Encerra o compartilhamento da aba: cancela o link e revoga os convidados dela.
    StopShare(String),
}

pub struct RemoteState {
    path: PathBuf,
    pub(crate) settings: RemoteSettings,
    shared_devices: Arc<Mutex<Vec<PairedDevice>>>,
    pub(crate) url_input: String,
    pub(crate) url_error: Option<String>,
    pub(crate) save_error: Option<String>,
    pub(crate) status: ConnectionStatus,
    handle: Option<RemoteHandle>,
    generation: u64,
    pub(crate) connected: BTreeSet<String>,
    pub(crate) pairing: PairingUi,
    /// Device being renamed: (device id, text typed so far).
    pub(crate) renaming: Option<(String, String)>,
    pub(crate) now: DateTime<Utc>,
    output_windows: HashMap<(String, String), CreditWindow>,
    /// Terminal size (cols, rows) each subscriber last heard about, so the phone can lay the
    /// stream out on a grid of the same width as the desktop.
    output_sizes: HashMap<(String, String), (u16, u16)>,
    reported_agent_status: HashMap<String, RemoteAgentStatus>,
    pushed_agent_status: HashMap<String, RemoteAgentStatus>,
    /// Link de compartilhamento esperando o convidado abrir.
    pub(crate) share_offer: Option<ShareOffer>,
    /// Link recém-criado, para o app copiar e avisar (lido uma vez).
    share_ready: Option<Result<ShareOffer, String>>,
}

impl RemoteState {
    pub fn load(config_dir: &Path) -> Self {
        let path = RemoteSettings::path_in(config_dir);
        let (settings, load_error) = match RemoteSettings::load(&path) {
            Ok(settings) => (settings, None),
            Err(err) => (
                RemoteSettings::default(),
                Some(trf(
                    "Não foi possível carregar {file}: {err}",
                    &[("file", &REMOTE_FILE_NAME), ("err", &err)],
                )),
            ),
        };
        let needs_identity = settings.is_enabled() && settings.identity.is_none();
        let migrate_legacy_url = !settings.relay_url.is_empty();
        let mut state = Self::with_settings(path, settings);
        state.save_error = load_error;
        if needs_identity {
            // Hand-edited remote.json with only a relay URL: create the identity now.
            state.settings.identity = Some(DesktopIdentity::generate());
        }
        if needs_identity || migrate_legacy_url {
            state.persist();
        }
        state
    }

    fn with_settings(path: PathBuf, settings: RemoteSettings) -> Self {
        let status = if settings.is_enabled() {
            ConnectionStatus::Connecting { attempt: 0 }
        } else {
            ConnectionStatus::Off
        };
        Self {
            path,
            url_input: settings.relay_url.clone(),
            shared_devices: Arc::new(Mutex::new(settings.devices.clone())),
            settings,
            url_error: None,
            save_error: None,
            status,
            handle: None,
            generation: 0,
            connected: BTreeSet::new(),
            pairing: PairingUi::Idle,
            renaming: None,
            now: Utc::now(),
            output_windows: HashMap::new(),
            output_sizes: HashMap::new(),
            reported_agent_status: HashMap::new(),
            pushed_agent_status: HashMap::new(),
            share_offer: None,
            share_ready: None,
        }
    }

    pub fn configure(&mut self, config: &RemoteConfig) {
        self.settings.relay_url = config.relay_url.clone();
        self.url_input = self.settings.relay_url.clone();
        if self.settings.is_enabled() && self.settings.identity.is_none() {
            self.settings.identity = Some(DesktopIdentity::generate());
            self.persist();
        }
        self.status = if self.settings.is_enabled() {
            ConnectionStatus::Connecting { attempt: 0 }
        } else {
            ConnectionStatus::Off
        };
    }

    pub fn is_enabled(&self) -> bool {
        self.settings.is_enabled()
    }

    /// Safety number shared with `device`, for comparing with the number the
    /// phone shows (None while there is no identity or the stored key is bad).
    pub fn safety_number(&self, device: &PairedDevice) -> Option<String> {
        let identity = self.settings.identity.as_ref()?;
        let device_pub = decode_key_b64(&device.public_key_b64).ok()?;
        Some(safety_number(&identity.public_key_bytes(), &device_pub))
    }

    pub fn devices(&self) -> &[PairedDevice] {
        &self.settings.devices
    }

    pub fn connected_count(&self) -> usize {
        self.connected.len()
    }

    pub fn accepts_generation(&self, generation: u64) -> bool {
        generation == self.generation
    }

    /// Acesso de convidado do aparelho, se ele entrou por link e ainda está no prazo.
    pub fn guest_grant(&self, device_id: &str) -> Option<&ShareGrant> {
        self.settings
            .shares
            .iter()
            .find(|g| g.device_id == device_id)
    }

    /// Se o aparelho pode receber notícias da aba: aparelhos pareados por QR veem tudo,
    /// convidados só a aba compartilhada.
    fn may_see(&self, device_id: &str, session_id: &str) -> bool {
        self.guest_grant(device_id)
            .is_none_or(|g| g.session_id == session_id)
    }

    /// Abas com convidado ou link aberto.
    pub fn is_shared(&self, session_id: &str) -> bool {
        self.share_offer
            .as_ref()
            .is_some_and(|o| o.session_id == session_id)
            || self
                .settings
                .shares
                .iter()
                .any(|g| g.session_id == session_id)
    }

    /// Link recém-criado (ou o erro), lido uma vez pelo app.
    pub fn take_share_ready(&mut self) -> Option<Result<ShareOffer, String>> {
        self.share_ready.take()
    }

    /// Pode pedir um link agora (Orbit Remote ligado e conectado ao relay).
    pub fn can_share(&self) -> bool {
        self.handle.is_some() && self.status == ConnectionStatus::Connected
    }

    /// Revoga convidados com prazo vencido ou cuja aba não existe mais.
    pub fn expire_shares(&mut self, alive: impl Fn(&str) -> bool) -> Task<RemoteMsg> {
        let now = Utc::now();
        let stale: Vec<String> = self
            .settings
            .shares
            .iter()
            .filter(|g| g.expires_at <= now || !alive(&g.session_id))
            .map(|g| g.device_id.clone())
            .collect();
        if self
            .share_offer
            .as_ref()
            .is_some_and(|o| o.offer.expires_at <= now || !alive(&o.session_id))
        {
            self.cancel_share_offer();
        }
        Task::batch(stale.into_iter().map(|id| self.revoke(id)))
    }

    fn cancel_share_offer(&mut self) {
        if let (Some(share), Some(handle)) = (self.share_offer.take(), &self.handle) {
            handle.0.cancel_pairing(&share.offer.code);
        }
    }

    /// Starts streaming a session to a device. `snapshot` is what the screen shows now
    /// (see `TerminalEmulator::screen_snapshot`), sent first so later output that redraws in
    /// place lands on the right lines; it starts with the terminal size, `size` (cols, rows).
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

    /// Queues raw PTY output for every device subscribed to the session. When the terminal
    /// size changed since a device last heard it, a size report (`CSI 8 ; rows ; cols t`)
    /// goes first, in order with the output.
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

    pub fn status_notifications(
        &mut self,
        session_id: &str,
        status: RemoteAgentStatus,
    ) -> Vec<(String, RemoteMessage)> {
        if self.reported_agent_status.get(session_id) == Some(&status) {
            return Vec::new();
        }
        self.reported_agent_status
            .insert(session_id.to_string(), status);
        self.connected
            .iter()
            .filter(|device_id| self.may_see(device_id, session_id))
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

    /// Whether Web Push wake-ups are enabled in settings.
    pub fn push_enabled(&self) -> bool {
        self.settings.push_notifications
    }

    /// Fire-and-forget Web Push wake-up when `session_id` transitions into a
    /// state that needs the user (awaiting input/approval) or finishes. The
    /// push carries no content; the relay skips devices without a subscription.
    pub fn push_wakeup(&mut self, session_id: &str, status: RemoteAgentStatus) -> Task<RemoteMsg> {
        let previous = self
            .pushed_agent_status
            .insert(session_id.to_string(), status);
        let reason = push_reason_for_transition(previous, status);
        let (Some(reason), Some(handle)) = (reason, self.handle.clone()) else {
            return Task::none();
        };
        let device_ids: Vec<String> = self
            .settings
            .devices
            .iter()
            .filter(|d| self.guest_grant(&d.device_id).is_none())
            .map(|d| d.device_id.clone())
            .collect();
        if !self.settings.push_notifications
            || self.status != ConnectionStatus::Connected
            || device_ids.is_empty()
        {
            return Task::none();
        }
        Task::perform(
            async move {
                handle
                    .0
                    .notify_push(device_ids, reason)
                    .await
                    .map_err(short_error)
            },
            RemoteMsg::Sent,
        )
    }

    pub fn send_task(&self, device_id: String, message: RemoteMessage) -> Task<RemoteMsg> {
        let Some(handle) = self.handle.clone() else {
            return Task::none();
        };
        Task::perform(
            async move {
                handle
                    .0
                    .send(&device_id, message)
                    .await
                    .map_err(short_error)
            },
            RemoteMsg::Sent,
        )
    }

    /// Runs a blocking handler on a background thread and sends every resulting
    /// [`RemoteMessage`] in order to `device_id`, keeping the UI responsive.
    pub fn run_and_send_tasks<F>(&self, device_id: String, work: F) -> Task<RemoteMsg>
    where
        F: FnOnce() -> Vec<RemoteMessage> + Send + 'static,
    {
        let Some(handle) = self.handle.clone() else {
            return Task::none();
        };
        Task::perform(
            async move {
                let messages = crate::git_panel::run_blocking(work)
                    .await
                    .unwrap_or_default();
                for msg in messages {
                    handle.0.send(&device_id, msg).await.map_err(short_error)?;
                }
                Ok(())
            },
            RemoteMsg::Sent,
        )
    }

    pub fn can_pair(&self) -> bool {
        self.handle.is_some()
            && self.status == ConnectionStatus::Connected
            && !matches!(self.pairing, PairingUi::Requesting)
    }

    /// Seconds left on the displayed pairing offer.
    pub fn pairing_seconds_left(&self) -> Option<i64> {
        match &self.pairing {
            PairingUi::Showing { offer, .. } => {
                Some((offer.expires_at - self.now).num_seconds().max(0))
            }
            _ => None,
        }
    }

    pub fn subscription(&self) -> Subscription<RemoteMsg> {
        let mut subs = Vec::new();
        if let (true, Some(identity)) = (self.is_enabled(), self.settings.identity.clone()) {
            let generation = self.generation;
            let url = self.settings.relay_url.clone();
            subs.push(Subscription::run_with_id(
                ("orbit-remote", generation, url.clone()),
                relay_worker(generation, url, identity, self.shared_devices.clone()),
            ));
        }
        if matches!(self.pairing, PairingUi::Showing { .. }) {
            subs.push(iced::time::every(Duration::from_secs(1)).map(|_| RemoteMsg::Tick));
        }
        Subscription::batch(subs)
    }

    /// Applies a message. `workspaces` is only evaluated when a device asks
    /// for `ListWorkspaces`.
    pub fn update(
        &mut self,
        msg: RemoteMsg,
        workspaces: impl FnOnce() -> Vec<RemoteWorkspaceSummary>,
    ) -> Task<RemoteMsg> {
        match msg {
            RemoteMsg::UrlInputChanged(value) => {
                self.url_input = value;
                self.url_error = None;
            }
            RemoteMsg::ApplyUrl => self.apply_url(),
            RemoteMsg::ClearUrl => {
                self.url_input.clear();
                self.apply_url();
            }
            RemoteMsg::CopyPairingLink => {}
            RemoteMsg::OpenSettings => {}
            RemoteMsg::Worker(generation, event) => {
                if generation == self.generation {
                    return self.on_worker_event(event, workspaces);
                }
            }
            RemoteMsg::RequestPairing => {
                if let (true, Some(handle)) = (self.can_pair(), self.handle.clone()) {
                    // Um pareamento por vez: o próximo aparelho não pode virar convidado.
                    self.cancel_share_offer();
                    self.pairing = PairingUi::Requesting;
                    let generation = self.generation;
                    return Task::perform(
                        async move { handle.0.request_pairing().await.map_err(short_error) },
                        move |res| RemoteMsg::PairingReady(generation, res),
                    );
                }
            }
            RemoteMsg::PairingReady(generation, result) => {
                if generation != self.generation || self.pairing != PairingUi::Requesting {
                    return Task::none();
                }
                self.now = Utc::now();
                self.pairing = match result {
                    Ok(offer) => match QrMatrix::encode(&offer.pairing_url) {
                        Some(qr) => PairingUi::Showing { offer, qr },
                        None => PairingUi::Failed(tr("Falha ao gerar o QR code").to_string()),
                    },
                    Err(err) => PairingUi::Failed(err),
                };
            }
            RemoteMsg::CancelPairing => self.cancel_pairing(),
            RemoteMsg::RequestShare { session_id, title } => {
                let Some(handle) = self.handle.clone().filter(|_| self.can_share()) else {
                    self.share_ready = Some(Err(tr(
                        "Ligue o Orbit Remote em Configurações > Remoto para compartilhar por link.",
                    )
                    .to_string()));
                    return Task::none();
                };
                // Um pareamento por vez: cancela um QR aberto e um link anterior.
                self.cancel_pairing();
                self.cancel_share_offer();
                let generation = self.generation;
                return Task::perform(
                    async move { handle.0.request_pairing().await.map_err(short_error) },
                    move |res| {
                        RemoteMsg::ShareReady(generation, session_id.clone(), title.clone(), res)
                    },
                );
            }
            RemoteMsg::ShareReady(generation, session_id, title, result) => {
                if generation != self.generation {
                    return Task::none();
                }
                self.share_ready = Some(result.map(|offer| {
                    let share = ShareOffer {
                        offer,
                        session_id,
                        title,
                    };
                    self.share_offer = Some(share.clone());
                    share
                }));
            }
            RemoteMsg::StopShare(session_id) => {
                if self
                    .share_offer
                    .as_ref()
                    .is_some_and(|o| o.session_id == session_id)
                {
                    self.cancel_share_offer();
                }
                let guests: Vec<String> = self
                    .settings
                    .shares
                    .iter()
                    .filter(|g| g.session_id == session_id)
                    .map(|g| g.device_id.clone())
                    .collect();
                return Task::batch(guests.into_iter().map(|id| self.revoke(id)));
            }
            RemoteMsg::Tick => {
                self.now = Utc::now();
                if self.pairing_seconds_left() == Some(0) {
                    self.pairing =
                        PairingUi::Failed(tr("Código expirado. Gere um novo.").to_string());
                }
            }
            RemoteMsg::Revoke(device_id) => return self.revoke(device_id),
            RemoteMsg::RenameStart(device_id) => {
                self.renaming = self
                    .settings
                    .devices
                    .iter()
                    .find(|d| d.device_id == device_id)
                    .map(|d| (device_id, d.name.clone()));
                if self.renaming.is_some() {
                    return iced::widget::text_input::focus(iced::widget::text_input::Id::new(
                        crate::remote_settings::RENAME_INPUT_ID,
                    ));
                }
            }
            RemoteMsg::RenameInput(value) => {
                if let Some((_, typed)) = self.renaming.as_mut() {
                    *typed = value.chars().take(MAX_DEVICE_NAME_CHARS).collect();
                }
            }
            RemoteMsg::RenameSave => self.save_rename(),
            RemoteMsg::RenameCancel => self.renaming = None,
            RemoteMsg::SetPushNotifications(enabled) => {
                self.settings.push_notifications = enabled;
                self.persist();
            }
            RemoteMsg::RevokeDone(device_id, Err(err)) => {
                // Already removed locally; the relay gets the new list on reconnect.
                eprintln!("orbit remote: revoke {device_id} not confirmed by relay: {err}");
            }
            RemoteMsg::Sent(Err(err)) => eprintln!("orbit remote: send failed: {err}"),
            RemoteMsg::RevokeDone(_, Ok(())) | RemoteMsg::Sent(Ok(())) => {}
        }
        Task::none()
    }

    fn apply_url(&mut self) {
        let next = normalize_relay_url(&self.url_input);
        if let Err(err) = validate_relay_url(&next) {
            self.url_error = Some(err);
            return;
        }
        self.url_input = next.clone();
        self.url_error = None;
        if next == self.settings.relay_url {
            return;
        }
        self.settings.relay_url = next;
        if self.settings.is_enabled() && self.settings.identity.is_none() {
            self.settings.identity = Some(DesktopIdentity::generate());
        }
        self.persist();
        self.reset_connection();
    }

    /// Drops the current connection; the subscription restarts (new id) when
    /// a relay URL is configured.
    fn reset_connection(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.handle = None;
        self.connected.clear();
        self.output_windows.clear();
        self.output_sizes.clear();
        self.pairing = PairingUi::Idle;
        self.share_offer = None;
        self.status = if self.is_enabled() {
            ConnectionStatus::Connecting { attempt: 0 }
        } else {
            ConnectionStatus::Off
        };
    }

    fn cancel_pairing(&mut self) {
        if let (PairingUi::Showing { offer, .. }, Some(handle)) = (&self.pairing, &self.handle) {
            handle.0.cancel_pairing(&offer.code);
        }
        self.pairing = PairingUi::Idle;
    }

    /// Applies the typed name (trimmed, never empty) to the device being
    /// renamed. Names are local labels: the relay only knows device ids.
    fn save_rename(&mut self) {
        let Some((device_id, typed)) = self.renaming.take() else {
            return;
        };
        let name = typed.trim();
        if name.is_empty() {
            return;
        }
        let Some(device) = self
            .settings
            .devices
            .iter_mut()
            .find(|d| d.device_id == device_id)
        else {
            return;
        };
        if device.name == name {
            return;
        }
        device.name = name.to_string();
        self.sync_shared_devices();
        self.persist();
    }

    fn revoke(&mut self, device_id: String) -> Task<RemoteMsg> {
        let before = self.settings.devices.len();
        self.settings.devices.retain(|d| d.device_id != device_id);
        self.settings.shares.retain(|g| g.device_id != device_id);
        if self.settings.devices.len() == before {
            return Task::none();
        }
        if self
            .renaming
            .as_ref()
            .is_some_and(|(id, _)| id == &device_id)
        {
            self.renaming = None;
        }
        self.connected.remove(&device_id);
        self.output_windows
            .retain(|(subscribed_device, _), _| subscribed_device != &device_id);
        self.sync_shared_devices();
        self.persist();
        match self.handle.clone() {
            Some(handle) => Task::perform(
                {
                    let id = device_id.clone();
                    async move { handle.0.revoke_device(&id).await.map_err(short_error) }
                },
                move |res| RemoteMsg::RevokeDone(device_id.clone(), res),
            ),
            // Offline: the relay receives the updated list on the next Register.
            None => Task::none(),
        }
    }

    fn on_worker_event(
        &mut self,
        event: WorkerEvent,
        workspaces: impl FnOnce() -> Vec<RemoteWorkspaceSummary>,
    ) -> Task<RemoteMsg> {
        match event {
            WorkerEvent::Connecting { attempt } => {
                self.status = if attempt == 0 {
                    ConnectionStatus::Connecting { attempt }
                } else {
                    ConnectionStatus::Reconnecting { attempt }
                };
            }
            WorkerEvent::Connected(handle) => {
                self.handle = Some(handle);
                self.status = ConnectionStatus::Connected;
            }
            WorkerEvent::Lost { message } => {
                self.handle = None;
                self.share_offer = None;
                self.connected.clear();
                self.output_windows.clear();
                if matches!(
                    self.pairing,
                    PairingUi::Showing { .. } | PairingUi::Requesting
                ) {
                    self.pairing = PairingUi::Idle;
                }
                self.status = ConnectionStatus::Error { message };
            }
            WorkerEvent::Event(event) => return self.on_desktop_event(event, workspaces),
        }
        Task::none()
    }

    fn on_desktop_event(
        &mut self,
        event: DesktopEvent,
        _workspaces: impl FnOnce() -> Vec<RemoteWorkspaceSummary>,
    ) -> Task<RemoteMsg> {
        match event {
            DesktopEvent::DevicePaired(mut device) => {
                self.settings
                    .devices
                    .retain(|d| d.device_id != device.device_id);
                self.settings
                    .shares
                    .retain(|g| g.device_id != device.device_id);
                if let Some(share) = self.share_offer.take() {
                    // So o link de compartilhamento estava aberto: quem pareou e o convidado.
                    device.name = trf("Convidado: {title}", &[("title", &share.title)])
                        .chars()
                        .take(MAX_DEVICE_NAME_CHARS)
                        .collect();
                    self.settings.shares.push(ShareGrant {
                        device_id: device.device_id.clone(),
                        session_id: share.session_id,
                        title: share.title,
                        expires_at: Utc::now() + chrono::Duration::hours(SHARE_DURATION_HOURS),
                    });
                } else if matches!(self.pairing, PairingUi::Showing { .. }) {
                    self.pairing = PairingUi::Done {
                        device_name: device.name.clone(),
                    };
                }
                self.settings.devices.push(device);
                self.sync_shared_devices();
                self.persist();
            }
            DesktopEvent::DeviceConnected { device_id } => {
                self.connected.insert(device_id);
            }
            DesktopEvent::DeviceDisconnected { device_id } => {
                self.connected.remove(&device_id);
                self.output_windows
                    .retain(|(subscribed_device, _), _| subscribed_device != &device_id);
            }

            DesktopEvent::MessageReceived { .. } => {}
            DesktopEvent::Error(message) => eprintln!("orbit remote: {message}"),
            // The worker turns the closed channel into `WorkerEvent::Lost`.
            DesktopEvent::Disconnected => {}
        }
        Task::none()
    }

    fn sync_shared_devices(&self) {
        if let Ok(mut guard) = self.shared_devices.lock() {
            *guard = self.settings.devices.clone();
        }
    }

    fn persist(&mut self) {
        self.save_error = self.settings.save(&self.path).err().map(|err| {
            trf(
                "Não foi possível salvar {file}: {err}",
                &[("file", &REMOTE_FILE_NAME), ("err", &err)],
            )
        });
    }
}

/// Maps an agent status transition to a push reason. The first observation of
/// a session never pushes (avoids a burst for sessions restored at startup).
fn push_reason_for_transition(
    previous: Option<RemoteAgentStatus>,
    next: RemoteAgentStatus,
) -> Option<PushReason> {
    let previous = previous?;
    if previous == next {
        return None;
    }
    match next {
        RemoteAgentStatus::AwaitingInput | RemoteAgentStatus::AwaitingApproval => {
            Some(PushReason::AwaitingInput)
        }
        RemoteAgentStatus::Done | RemoteAgentStatus::Error => Some(PushReason::Done),
        RemoteAgentStatus::Idle | RemoteAgentStatus::Running => None,
    }
}

/// xterm's "report size in characters" form, which the phone's screen reads as a resize.
fn size_report((cols, rows): (u16, u16)) -> String {
    format!("\x1b[8;{rows};{cols}t")
}

/// Splits bytes into base64 chunks on the credit window; returns the ones it lets out now.
fn push_bytes(window: &mut CreditWindow, data: &[u8]) -> Vec<orbit_core::remote::SequencedChunk> {
    data.chunks(MAX_TERMINAL_CHUNK)
        .filter_map(|bytes| {
            let part = base64::engine::general_purpose::STANDARD.encode(bytes);
            window.push_chunk_bounded(part, true, MAX_TERMINAL_QUEUE).0
        })
        .collect()
}

fn terminal_output(session_id: &str, seq: u64, data: String, is_base64: bool) -> RemoteMessage {
    RemoteMessage::TerminalOutput {
        session_id: session_id.to_string(),
        seq,
        data,
        is_base64,
    }
}

/// Builds the simple protocol replies used by unit tests.
#[cfg(test)]
pub fn reply_for(
    message: &RemoteMessage,
    workspaces: impl FnOnce() -> Vec<RemoteWorkspaceSummary>,
) -> Option<RemoteMessage> {
    reply_for_with_name(message, workspaces, None)
}

#[cfg(test)]
fn reply_for_with_name(
    message: &RemoteMessage,
    workspaces: impl FnOnce() -> Vec<RemoteWorkspaceSummary>,
    desktop_name: Option<&str>,
) -> Option<RemoteMessage> {
    match message {
        RemoteMessage::Ping { nonce } => Some(RemoteMessage::Pong { nonce: *nonce }),
        RemoteMessage::Hello { .. } => Some(RemoteMessage::Hello {
            version: PROTOCOL_VERSION,
            device_name: desktop_name.unwrap_or(DESKTOP_HELLO_NAME).to_string(),
        }),
        RemoteMessage::ListWorkspaces => Some(RemoteMessage::Workspaces {
            workspaces: workspaces(),
        }),
        RemoteMessage::ListOrchestratorRuns { limit } => Some(orchestrator_runs_message(
            &orbit_core::orchestrator_history::load_runs(),
            orchestrator_runs_limit(*limit),
        )),
        _ => None,
    }
}

/// Effective run count for a `ListOrchestratorRuns { limit }` request.
pub fn orchestrator_runs_limit(limit: Option<u32>) -> usize {
    limit
        .map(|n| usize::try_from(n).unwrap_or(MAX_ORCHESTRATOR_RUNS))
        .unwrap_or(DEFAULT_ORCHESTRATOR_RUNS)
        .min(MAX_ORCHESTRATOR_RUNS)
}

/// `OrchestratorRuns` reply for persisted `records`: newest first, at most
/// `limit` runs (pure, no disk access).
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

/// Snapshot of the app's workspaces and sessions for `ListWorkspaces`.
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

/// O que fazer com um pedido de convidado (aparelho que entrou por link).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestDecision {
    /// Responder como para qualquer aparelho (`Hello`, `Ping`, a aba compartilhada).
    Allow,
    /// Responder com a lista filtrada só com a aba compartilhada.
    FilteredWorkspaces,
    /// Recusar: o convidado só lê uma aba.
    Deny,
}

/// Convidados leem a aba compartilhada e nada mais: não digitam, não abrem agentes, não
/// aprovam, não veem outras abas nem o Orquestrador.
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

/// Lista que um convidado vê: só a aba compartilhada, sem o caminho da pasta.
pub fn guest_workspace_summaries(
    workspaces: &[Workspace],
    session_id: &str,
    status_of: impl Fn(SessionId) -> Option<AgentStatus>,
) -> Vec<RemoteWorkspaceSummary> {
    workspace_summaries(workspaces, status_of)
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

/// Short, user-facing message for a client error.
pub fn short_error(err: ClientError) -> String {
    let msg = match err {
        ClientError::Url(_) => tr("URL do relay inválida").to_string(),
        ClientError::WebSocket(e) => trf("Relay inacessível ({err})", &[("err", &e)]),
        ClientError::Timeout => tr("Tempo esgotado").to_string(),
        ClientError::Closed => tr("Conexão encerrada").to_string(),
        ClientError::RelayError { code, message } => format!("{code}: {message}"),
        other => other.to_string(),
    };
    truncate_chars(&msg, MAX_ERROR_CHARS)
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Reconnecting outbound connection to the relay. Restarted by iced whenever
/// the subscription id (generation, url) changes; dropped when Remote is off.
fn relay_worker(
    generation: u64,
    url: String,
    identity: DesktopIdentity,
    devices: Arc<Mutex<Vec<PairedDevice>>>,
) -> impl Stream<Item = RemoteMsg> {
    iced::stream::channel(64, move |mut output| async move {
        let mut attempt: u32 = 0;
        loop {
            let _ = output
                .send(RemoteMsg::Worker(
                    generation,
                    WorkerEvent::Connecting { attempt },
                ))
                .await;
            let known = devices.lock().map(|g| g.clone()).unwrap_or_default();
            let message = match DesktopHandle::connect(&url, identity.clone(), known).await {
                Ok((handle, mut events)) => {
                    attempt = 0;
                    let _ = output
                        .send(RemoteMsg::Worker(
                            generation,
                            WorkerEvent::Connected(RemoteHandle(handle)),
                        ))
                        .await;
                    while let Some(event) = events.recv().await {
                        if event == DesktopEvent::Disconnected {
                            break;
                        }
                        let _ = output
                            .send(RemoteMsg::Worker(generation, WorkerEvent::Event(event)))
                            .await;
                    }
                    tr("Conexão com o relay perdida").to_string()
                }
                Err(err) => short_error(err),
            };
            attempt = attempt.saturating_add(1);
            let _ = output
                .send(RemoteMsg::Worker(generation, WorkerEvent::Lost { message }))
                .await;
            tokio::time::sleep(backoff_delay(attempt)).await;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration as ChronoDuration;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "orbit-remote-test-{label}-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn device(id: &str, name: &str) -> PairedDevice {
        PairedDevice {
            device_id: id.to_string(),
            public_key_b64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
            name: name.to_string(),
            paired_at: Utc::now(),
        }
    }

    fn orchestrator_record(id: &str, started_at: &str, states: &[&str]) -> OrchestratorRunRecord {
        let subtasks: Vec<serde_json::Value> = states
            .iter()
            .enumerate()
            .map(|(i, state)| {
                serde_json::json!({
                    "id": format!("s{i}"),
                    "title": format!("Passo {i}"),
                    "tier": "standard",
                    "model": "sonnet",
                    "state": state,
                    "depends_on": if i == 0 { vec![] } else { vec![format!("s{}", i - 1)] },
                })
            })
            .collect();
        serde_json::from_value(serde_json::json!({
            "id": id,
            "task": format!("Tarefa {id}"),
            "provider": "claude",
            "started_at": started_at,
            "subtasks": subtasks,
        }))
        .unwrap()
    }

    #[test]
    fn orchestrator_runs_message_orders_limits_and_maps_states() {
        use orbit_core::remote::RemoteSubtaskState;
        let mut stopped = orchestrator_record("run-b", "2026-12-11T12:00:00Z", &["done"]);
        stopped.stopped = true;
        let records = vec![
            orchestrator_record("run-a", "2026-12-10T09:00:00Z", &["done", "done"]),
            stopped,
            orchestrator_record(
                "run-c",
                "2026-12-11T15:00:00-03:00",
                &["done", "running", "pending", "failed", "skipped"],
            ),
        ];

        let RemoteMessage::OrchestratorRuns { runs } = orchestrator_runs_message(&records, 20)
        else {
            panic!("expected orchestrator_runs");
        };
        let ids: Vec<&str> = runs.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["run-c", "run-b", "run-a"]);
        assert_eq!(runs[0].status, "failed");
        assert_eq!(runs[1].status, "stopped");
        assert_eq!(runs[2].status, "ok");
        let states: Vec<RemoteSubtaskState> = runs[0].subtasks.iter().map(|s| s.state).collect();
        assert_eq!(
            states,
            [
                RemoteSubtaskState::Done,
                RemoteSubtaskState::Running,
                RemoteSubtaskState::Pending,
                RemoteSubtaskState::Failed,
                RemoteSubtaskState::Skipped,
            ]
        );
        assert_eq!(runs[0].subtasks[2].depends_on, vec!["s1".to_string()]);

        let RemoteMessage::OrchestratorRuns { runs } = orchestrator_runs_message(&records, 1)
        else {
            panic!("expected orchestrator_runs");
        };
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].id, "run-c");
        assert_eq!(
            orchestrator_runs_message(&[], 20),
            RemoteMessage::OrchestratorRuns { runs: vec![] }
        );

        assert_eq!(orchestrator_runs_limit(None), DEFAULT_ORCHESTRATOR_RUNS);
        assert_eq!(orchestrator_runs_limit(Some(5)), 5);
        assert_eq!(orchestrator_runs_limit(Some(0)), 0);
        assert_eq!(orchestrator_runs_limit(Some(999)), MAX_ORCHESTRATOR_RUNS);
    }

    #[test]
    fn settings_default_off_and_roundtrip_with_restricted_permissions() {
        let dir = temp_dir("roundtrip");
        let path = RemoteSettings::path_in(&dir);
        let loaded = RemoteSettings::load(&path).unwrap();
        assert!(!loaded.is_enabled());
        assert!(loaded.identity.is_none());

        let identity = DesktopIdentity::generate();
        let settings = RemoteSettings {
            relay_url: " https://relay.example.com/ ".to_string(),
            identity: Some(identity.clone()),
            devices: vec![
                device("a", "iPhone"),
                device("a", "dup"),
                device("b", "Pixel"),
            ],
            push_notifications: false,
            shares: Vec::new(),
        };
        settings.save(&path).unwrap();
        let loaded = RemoteSettings::load(&path).unwrap();
        assert_eq!(loaded.relay_url, "");
        assert!(!std::fs::read_to_string(&path)
            .unwrap()
            .contains("relay_url"));
        assert_eq!(loaded.identity.unwrap().id(), identity.id());
        assert_eq!(loaded.devices.len(), 2);
        assert!(!loaded.push_notifications);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        std::fs::write(&path, r#"{"relay_url":"http://127.0.0.1:8787"}"#).unwrap();
        let state = RemoteState::load(&dir);
        let generated = state.settings.identity.as_ref().unwrap().id().to_string();
        let reloaded = RemoteSettings::load(&path).unwrap();
        assert_eq!(reloaded.identity.unwrap().id(), generated);

        std::fs::write(&path, "{not json").unwrap();
        assert!(RemoteSettings::load(&path).is_err());
        let state = RemoteState::load(&dir);
        assert!(!state.is_enabled());
        assert!(state
            .save_error
            .as_deref()
            .is_some_and(|message| message.contains(REMOTE_FILE_NAME)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn push_preference_defaults_on_and_toggle_persists() {
        let dir = temp_dir("push-pref");
        let path = RemoteSettings::path_in(&dir);
        assert!(RemoteSettings::load(&path).unwrap().push_notifications);
        // Files written before the preference existed keep it enabled.
        std::fs::write(&path, r#"{"devices":[]}"#).unwrap();
        let mut state = RemoteState::load(&dir);
        assert!(state.push_enabled());
        let _ = state.update(RemoteMsg::SetPushNotifications(false), Vec::new);
        assert!(!state.push_enabled());
        assert!(!RemoteSettings::load(&path).unwrap().push_notifications);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn push_reason_only_for_transitions_that_need_the_user() {
        use RemoteAgentStatus::*;
        assert_eq!(push_reason_for_transition(None, AwaitingInput), None);
        assert_eq!(
            push_reason_for_transition(Some(Running), AwaitingInput),
            Some(PushReason::AwaitingInput)
        );
        assert_eq!(
            push_reason_for_transition(Some(Running), AwaitingApproval),
            Some(PushReason::AwaitingInput)
        );
        assert_eq!(
            push_reason_for_transition(Some(Running), Done),
            Some(PushReason::Done)
        );
        assert_eq!(push_reason_for_transition(Some(Done), Done), None);
        assert_eq!(push_reason_for_transition(Some(Done), Running), None);
        assert_eq!(push_reason_for_transition(Some(Done), Idle), None);
    }

    #[test]
    fn push_wakeup_is_inert_without_a_connection() {
        let dir = temp_dir("push-inert");
        let mut state = RemoteState::load(&dir);
        let _ = state.push_wakeup("s", RemoteAgentStatus::Running);
        // No handle: must not panic and must still track the transition.
        let _ = state.push_wakeup("s", RemoteAgentStatus::AwaitingInput);
        assert_eq!(
            state.pushed_agent_status.get("s"),
            Some(&RemoteAgentStatus::AwaitingInput)
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn url_validation_and_backoff() {
        assert!(validate_relay_url("").is_ok());
        assert!(validate_relay_url("https://relay.example.com").is_ok());
        assert!(validate_relay_url("ws://127.0.0.1:8787").is_ok());
        assert!(validate_relay_url("relay.example.com").is_err());
        assert_eq!(normalize_relay_url("  http://x/// "), "http://x");
        let secs: Vec<u64> = (1..=7).map(|a| backoff_delay(a).as_secs()).collect();
        assert_eq!(secs, vec![1, 2, 4, 8, 16, 30, 30]);
        assert_eq!(backoff_delay(u32::MAX).as_secs(), 30);
    }

    #[test]
    fn applying_url_generates_identity_once_and_persists() {
        let dir = temp_dir("apply");
        let mut state = RemoteState::load(&dir);
        assert_eq!(state.status, ConnectionStatus::Off);

        let _ = state.update(RemoteMsg::UrlInputChanged("ftp://bad".into()), Vec::new);
        let _ = state.update(RemoteMsg::ApplyUrl, Vec::new);
        assert!(state.url_error.is_some());
        assert!(!state.is_enabled());

        let _ = state.update(
            RemoteMsg::UrlInputChanged("https://relay.example.com/".into()),
            Vec::new,
        );
        let _ = state.update(RemoteMsg::ApplyUrl, Vec::new);
        assert!(state.is_enabled());
        assert_eq!(state.status, ConnectionStatus::Connecting { attempt: 0 });
        let id = state.settings.identity.as_ref().unwrap().id().to_string();

        let mut reloaded = RemoteState::load(&dir);
        reloaded.configure(&RemoteConfig {
            relay_url: "https://relay.example.com".to_string(),
            desktop_name: None,
        });
        assert_eq!(reloaded.settings.relay_url, "https://relay.example.com");
        assert_eq!(reloaded.settings.identity.as_ref().unwrap().id(), id);

        // Turning off keeps the identity so re-enabling preserves pairings.
        let _ = state.update(RemoteMsg::UrlInputChanged(String::new()), Vec::new);
        let _ = state.update(RemoteMsg::ApplyUrl, Vec::new);
        assert_eq!(state.status, ConnectionStatus::Off);
        let _ = state.update(
            RemoteMsg::UrlInputChanged("https://other.example.com".into()),
            Vec::new,
        );
        let _ = state.update(RemoteMsg::ApplyUrl, Vec::new);
        assert_eq!(state.settings.identity.as_ref().unwrap().id(), id);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn configured_relay_bootstraps_identity_and_prepopulates_url_field() {
        let dir = temp_dir("configured-relay");
        let mut state = RemoteState::load(&dir);
        state.configure(&RemoteConfig {
            relay_url: "https://relay.example.com".to_string(),
            desktop_name: Some("Workstation".to_string()),
        });
        assert_eq!(state.url_input, "https://relay.example.com");
        assert!(state.settings.identity.is_some());
        assert_eq!(state.status, ConnectionStatus::Connecting { attempt: 0 });
        assert!(RemoteSettings::load(&RemoteSettings::path_in(&dir))
            .unwrap()
            .identity
            .is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn worker_events_drive_status_devices_and_ignore_stale_generations() {
        let dir = temp_dir("events");
        let mut state = RemoteState::load(&dir);
        let _ = state.update(
            RemoteMsg::UrlInputChanged("http://127.0.0.1:1".into()),
            Vec::new,
        );
        let _ = state.update(RemoteMsg::ApplyUrl, Vec::new);
        let generation = state.generation;

        let ev = |e: DesktopEvent| RemoteMsg::Worker(generation, WorkerEvent::Event(e));
        let _ = state.update(
            ev(DesktopEvent::DevicePaired(device("d1", "iPhone"))),
            Vec::new,
        );
        let _ = state.update(
            ev(DesktopEvent::DeviceConnected {
                device_id: "d1".into(),
            }),
            Vec::new,
        );
        assert_eq!(state.devices().len(), 1);
        assert_eq!(state.connected_count(), 1);
        assert_eq!(RemoteState::load(&dir).devices().len(), 1);

        // Stale generation is ignored.
        let _ = state.update(
            RemoteMsg::Worker(
                generation.wrapping_sub(1),
                WorkerEvent::Lost {
                    message: "old".into(),
                },
            ),
            Vec::new,
        );
        assert_ne!(
            state.status,
            ConnectionStatus::Error {
                message: "old".into()
            }
        );

        let _ = state.update(
            RemoteMsg::Worker(
                generation,
                WorkerEvent::Lost {
                    message: "Relay inacessível".into(),
                },
            ),
            Vec::new,
        );
        assert_eq!(state.status.label(), "Erro");
        assert_eq!(state.connected_count(), 0);
        assert!(!state.can_pair());

        // Revoking offline removes and persists immediately.
        let _ = state.update(RemoteMsg::Revoke("d1".into()), Vec::new);
        assert!(state.devices().is_empty());
        assert!(RemoteState::load(&dir).devices().is_empty());
        assert!(state.shared_devices.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn safety_number_matches_the_phone_and_needs_identity_and_valid_key() {
        let dir = temp_dir("safety");
        let mut state = RemoteState::load(&dir);
        let phone = orbit_remote_client::DeviceIdentity::from_secret_bytes([2u8; 32]);
        let mut paired = device("d1", "Celular");
        paired.public_key_b64 = phone.public_key_b64();
        assert_eq!(state.safety_number(&paired), None);

        let desktop = DesktopIdentity::from_secret_bytes([1u8; 32]);
        state.settings.identity = Some(desktop.clone());
        let number = state.safety_number(&paired).unwrap();
        assert_eq!(
            number,
            safety_number(&desktop.public_key_bytes(), &phone.public_key_bytes())
        );
        assert_eq!(number.len(), 19);

        paired.public_key_b64 = "nao-e-chave".to_string();
        assert_eq!(state.safety_number(&paired), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn renaming_a_device_trims_caps_and_persists_only_real_changes() {
        let dir = temp_dir("rename");
        let mut state = RemoteState::load(&dir);
        state.settings.devices = vec![device("d1", "iPhone"), device("d2", "Tablet")];

        let _ = state.update(RemoteMsg::RenameStart("nope".into()), Vec::new);
        assert_eq!(state.renaming, None);

        let _ = state.update(RemoteMsg::RenameStart("d1".into()), Vec::new);
        assert_eq!(state.renaming, Some(("d1".into(), "iPhone".into())));
        let _ = state.update(RemoteMsg::RenameInput("x".repeat(60)), Vec::new);
        assert_eq!(
            state.renaming.as_ref().unwrap().1.chars().count(),
            MAX_DEVICE_NAME_CHARS
        );

        let _ = state.update(RemoteMsg::RenameInput("   ".into()), Vec::new);
        let _ = state.update(RemoteMsg::RenameSave, Vec::new);
        assert_eq!(state.renaming, None);
        assert_eq!(state.devices()[0].name, "iPhone");

        let _ = state.update(RemoteMsg::RenameStart("d1".into()), Vec::new);
        let _ = state.update(
            RemoteMsg::RenameInput("  Celular do Caio ".into()),
            Vec::new,
        );
        let _ = state.update(RemoteMsg::RenameSave, Vec::new);
        assert_eq!(state.devices()[0].name, "Celular do Caio");
        assert_eq!(state.devices()[1].name, "Tablet");
        assert_eq!(RemoteState::load(&dir).devices()[0].name, "Celular do Caio");
        assert_eq!(
            state.shared_devices.lock().unwrap()[0].name,
            "Celular do Caio"
        );

        let _ = state.update(RemoteMsg::RenameStart("d2".into()), Vec::new);
        let _ = state.update(RemoteMsg::RenameCancel, Vec::new);
        assert_eq!(state.renaming, None);
        assert_eq!(state.devices()[1].name, "Tablet");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pairing_offer_countdown_expires() {
        let dir = temp_dir("pairing");
        let mut state = RemoteState::load(&dir);
        state.pairing = PairingUi::Requesting;
        let offer = PairingOffer {
            code: "AB12-CD34".into(),
            pairing_url: "https://relay.example.com/pair#v=1&code=AB12-CD34&dpk=x&ps=y".into(),
            expires_at: Utc::now() + ChronoDuration::seconds(120),
        };
        let _ = state.update(RemoteMsg::PairingReady(0, Ok(offer.clone())), Vec::new);
        assert!(matches!(state.pairing, PairingUi::Showing { .. }));
        let left = state.pairing_seconds_left().unwrap();
        assert!((118..=120).contains(&left), "{left}");

        if let PairingUi::Showing { offer, .. } = &mut state.pairing {
            offer.expires_at = Utc::now() - ChronoDuration::seconds(1);
        }
        let _ = state.update(RemoteMsg::Tick, Vec::new);
        assert!(matches!(state.pairing, PairingUi::Failed(_)));

        let _ = state.update(RemoteMsg::CancelPairing, Vec::new);
        assert_eq!(state.pairing, PairingUi::Idle);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn terminal_credit_window_encodes_bytes_and_drains_only_after_ack() {
        let dir = temp_dir("terminal-window");
        let mut state = RemoteState::load(&dir);
        assert!(state
            .subscribe_terminal("device-a", "session-a", 1, b"", (80, 24))
            .is_empty());
        let data = vec![b'x'; MAX_TERMINAL_CHUNK + 1];
        let first = state.publish_terminal_output("session-a", &data, (80, 24));
        assert_eq!(first.len(), 1);
        match &first[0].1 {
            RemoteMessage::TerminalOutput {
                seq,
                data,
                is_base64,
                ..
            } => {
                assert_eq!(*seq, 1);
                assert!(*is_base64);
                assert_eq!(
                    base64::engine::general_purpose::STANDARD
                        .decode(data)
                        .unwrap(),
                    vec![b'x'; MAX_TERMINAL_CHUNK]
                );
            }
            other => panic!("unexpected message {other:?}"),
        }
        let drained = state.acknowledge_terminal("device-a", "session-a", 1);
        assert_eq!(drained.len(), 1);
        assert!(matches!(
            &drained[0],
            RemoteMessage::TerminalOutput {
                seq: 2,
                is_base64: true,
                ..
            }
        ));
        assert!(state
            .publish_terminal_output("other-session", b"ignored", (80, 24))
            .is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    fn decoded(message: &RemoteMessage) -> (u64, Vec<u8>) {
        match message {
            RemoteMessage::TerminalOutput {
                seq,
                data,
                is_base64: true,
                ..
            } => (
                *seq,
                base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .unwrap(),
            ),
            other => panic!("unexpected message {other:?}"),
        }
    }

    #[test]
    fn terminal_subscription_sends_the_screen_first_and_size_changes_in_order() {
        let dir = temp_dir("terminal-snapshot");
        let mut state = RemoteState::load(&dir);
        let first = state.subscribe_terminal(
            "device-a",
            "session-a",
            8,
            b"\x1b[8;24;100tscreen",
            (100, 24),
        );
        assert_eq!(first.len(), 1);
        assert_eq!(decoded(&first[0]), (1, b"\x1b[8;24;100tscreen".to_vec()));

        let same = state.publish_terminal_output("session-a", b"out", (100, 24));
        assert_eq!(decoded(&same[0].1), (2, b"out".to_vec()));

        let resized = state.publish_terminal_output("session-a", b"redraw", (90, 30));
        assert_eq!(decoded(&resized[0].1), (3, b"\x1b[8;30;90tredraw".to_vec()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn share_link_pairs_a_read_only_guest_scoped_to_one_tab() {
        let dir = temp_dir("share");
        let mut state = RemoteState::load(&dir);
        let _ = state.update(
            RemoteMsg::UrlInputChanged("http://127.0.0.1:1".into()),
            Vec::new,
        );
        let _ = state.update(RemoteMsg::ApplyUrl, Vec::new);
        let generation = state.generation;

        // Sem conexão, o pedido de link vira aviso.
        let _ = state.update(
            RemoteMsg::RequestShare {
                session_id: "s1".into(),
                title: "build".into(),
            },
            Vec::new,
        );
        assert!(matches!(state.take_share_ready(), Some(Err(_))));

        let offer = PairingOffer {
            code: "ABCD-EFGH".into(),
            pairing_url: "https://relay.example/pair#v=1&code=ABCD-EFGH&dpk=x&ps=y".into(),
            expires_at: Utc::now() + chrono::Duration::minutes(5),
        };
        let _ = state.update(
            RemoteMsg::ShareReady(generation, "s1".into(), "build".into(), Ok(offer)),
            Vec::new,
        );
        let share = state.take_share_ready().unwrap().unwrap();
        assert!(share.link().ends_with("&ps=y&ro=1"));
        assert!(state.is_shared("s1"));

        let ev = |e: DesktopEvent| RemoteMsg::Worker(generation, WorkerEvent::Event(e));
        let _ = state.update(
            ev(DesktopEvent::DevicePaired(device("g1", "Orbit Web"))),
            Vec::new,
        );
        let _ = state.update(
            ev(DesktopEvent::DeviceConnected {
                device_id: "g1".into(),
            }),
            Vec::new,
        );
        state.connected.insert("phone".into());
        let grant = state.guest_grant("g1").cloned().unwrap();
        assert_eq!(grant.session_id, "s1");
        assert!(grant.expires_at > Utc::now());
        assert!(state.devices()[0].name.contains("build"));
        assert!(state.share_offer.is_none());

        // O convidado só recebe notícias da própria aba.
        let other: Vec<String> = state
            .status_notifications("s2", RemoteAgentStatus::Running)
            .into_iter()
            .map(|(d, _)| d)
            .collect();
        assert_eq!(other, vec!["phone".to_string()]);
        assert_eq!(
            state
                .status_notifications("s1", RemoteAgentStatus::Running)
                .len(),
            2
        );

        // Persiste e some ao parar de compartilhar.
        assert!(RemoteState::load(&dir).guest_grant("g1").is_some());
        let _ = state.update(RemoteMsg::StopShare("s1".into()), Vec::new);
        assert!(state.guest_grant("g1").is_none());
        assert!(state.devices().is_empty());
        assert!(!state.is_shared("s1"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn expired_or_closed_tab_shares_are_revoked() {
        let dir = temp_dir("share-expire");
        let mut state = RemoteState::load(&dir);
        state.settings.devices = vec![device("g1", "a"), device("g2", "b")];
        state.settings.shares = vec![
            ShareGrant {
                device_id: "g1".into(),
                session_id: "s1".into(),
                title: "a".into(),
                expires_at: Utc::now() - chrono::Duration::minutes(1),
            },
            ShareGrant {
                device_id: "g2".into(),
                session_id: "s2".into(),
                title: "b".into(),
                expires_at: Utc::now() + chrono::Duration::hours(1),
            },
        ];
        let _ = state.expire_shares(|sid| sid == "s1" || sid == "s2");
        assert!(state.guest_grant("g1").is_none());
        assert!(state.guest_grant("g2").is_some());
        let _ = state.expire_shares(|sid| sid == "s1");
        assert!(state.guest_grant("g2").is_none());
        assert!(state.devices().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn guests_can_only_read_the_shared_tab() {
        use GuestDecision::*;
        let d = |m: RemoteMessage| guest_decision(&m, "s1");
        assert_eq!(d(RemoteMessage::Ping { nonce: 1 }), Allow);
        assert_eq!(d(RemoteMessage::ListWorkspaces), FilteredWorkspaces);
        assert_eq!(
            d(RemoteMessage::Subscribe {
                session_id: "s1".into(),
                window: 8
            }),
            Allow
        );
        assert_eq!(
            d(RemoteMessage::Subscribe {
                session_id: "s2".into(),
                window: 8
            }),
            Deny
        );
        assert_eq!(
            d(RemoteMessage::Ack {
                session_id: "s2".into(),
                seq: 1
            }),
            Deny
        );
        assert_eq!(
            d(RemoteMessage::Input {
                session_id: "s1".into(),
                data: "rm -rf ~\r".into()
            }),
            Deny
        );
        assert_eq!(
            d(RemoteMessage::StartAgent {
                workspace_id: "w".into(),
                prompt: "x".into(),
                provider: None
            }),
            Deny
        );
        assert_eq!(d(RemoteMessage::ListOrchestratorRuns { limit: None }), Deny);
        assert_eq!(
            d(RemoteMessage::StartTerminal {
                workspace_id: "w".into()
            }),
            Deny
        );
    }

    #[test]
    fn guest_sees_only_the_shared_tab_without_paths() {
        let mut ws = Workspace::new("orbit", PathBuf::from("/home/caio/orbit"));
        let a = ws.add_session("a", orbit_core::SessionKind::Shell);
        let _b = ws.add_session("b", orbit_core::SessionKind::Shell);
        let other = Workspace::new("x", PathBuf::from("/tmp/x"));
        let list = guest_workspace_summaries(&[ws, other], &a.to_string(), |_| None);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].sessions.len(), 1);
        assert_eq!(list[0].sessions[0].id, a.to_string());
        assert!(list[0].path.is_empty());
    }

    #[test]
    fn agent_status_only_broadcasts_transitions_to_connected_devices() {
        let dir = temp_dir("agent-status");
        let mut state = RemoteState::load(&dir);
        state.connected.insert("device-a".to_string());
        let first = state.status_notifications("session-a", RemoteAgentStatus::Running);
        assert_eq!(first.len(), 1);
        assert!(matches!(
            &first[0].1,
            RemoteMessage::AgentStatus {
                status: RemoteAgentStatus::Running,
                ..
            }
        ));
        assert!(state
            .status_notifications("session-a", RemoteAgentStatus::Running)
            .is_empty());
        let changed = state.status_notifications("session-a", RemoteAgentStatus::Done);
        assert_eq!(changed.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn replies_to_ping_hello_and_list_workspaces_only() {
        let pong = reply_for(&RemoteMessage::Ping { nonce: 7 }, Vec::new);
        assert_eq!(pong, Some(RemoteMessage::Pong { nonce: 7 }));
        match reply_for(
            &RemoteMessage::Hello {
                version: 1,
                device_name: "iPhone".into(),
            },
            Vec::new,
        ) {
            Some(RemoteMessage::Hello { version, .. }) => assert_eq!(version, PROTOCOL_VERSION),
            other => panic!("unexpected {other:?}"),
        }

        let mut ws = Workspace::new("orbit", "/tmp/orbit");
        let session =
            orbit_core::Session::new(ws.id, "Shell 1", orbit_core::SessionKind::Shell, "/tmp");
        let sid = session.id;
        ws.sessions.push(session);
        let summaries =
            workspace_summaries(&[ws], |id| (id == sid).then_some(AgentStatus::Running));
        match reply_for(&RemoteMessage::ListWorkspaces, || summaries.clone()) {
            Some(RemoteMessage::Workspaces { workspaces }) => {
                assert_eq!(workspaces.len(), 1);
                assert_eq!(workspaces[0].name, "orbit");
                assert_eq!(workspaces[0].sessions[0].title, "Shell 1");
                assert_eq!(workspaces[0].sessions[0].status, RemoteAgentStatus::Running);
                assert_eq!(workspaces[0].sessions[0].kind, RemoteSessionKind::Shell);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(reply_for(
            &RemoteMessage::Subscribe {
                session_id: "x".into(),
                window: 8
            },
            Vec::new
        )
        .is_none());
    }

    #[test]
    fn qr_matrix_encodes_pairing_url() {
        let qr = QrMatrix::encode(
            "https://relay.example.com/pair#v=1&code=AB12-CD34&dpk=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&ps=BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
        )
        .unwrap();
        assert!(qr.width >= 21);
        assert_eq!(qr.dark.len(), qr.width * qr.width);
        // Finder pattern corner is dark.
        assert!(qr.is_dark(0, 0));
    }
}
