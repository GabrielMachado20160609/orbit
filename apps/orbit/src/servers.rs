//! Orbit Server client (desktop side): the desktop connects to one or more
//! headless `orbit-server` hosts through the relay, as a paired *device*.
//!
//! - `servers.json` (mode 0600 on Unix) keeps this desktop's device identity and
//!   the paired servers (relay URL, server public key, name).
//! - One reconnecting [`DeviceHandle`] subscription per server, all at once.
//! - Each server's projects (`Workspaces`) and capabilities (`Hello`) are kept
//!   here so the sidebar can show them with a cloud icon and the server name.
//!
//! The view of the Settings card lives in [`crate::servers_settings`].

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use iced::futures::{SinkExt, Stream};
use iced::{Subscription, Task};
use orbit_core::remote::{RemoteMessage, RemoteWorkspaceSummary, PROTOCOL_VERSION};
use orbit_remote_client::{
    parse_pairing_url, ClientError, DeviceEvent, DeviceHandle, DeviceIdentity,
};
use serde::{Deserialize, Serialize};

use crate::i18n::{tr, trf};
use crate::remote::{backoff_delay, short_error, ConnectionStatus};

/// File (inside the Orbit config dir) with the device identity and servers.
pub const SERVERS_FILE_NAME: &str = "servers.json";
/// Longest server label kept (the server announces its own name in `Hello`).
pub const MAX_SERVER_NAME_CHARS: usize = 40;
/// How often the project list of each connected server is refreshed.
pub const WORKSPACES_REFRESH: Duration = Duration::from_secs(10);
/// Name this desktop announces to servers.
const DEVICE_NAME: &str = "Orbit Desktop";

/// One paired Orbit Server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerEntry {
    /// Server identity id (derived from its static public key).
    pub id: String,
    pub name: String,
    /// Relay base URL (`wss://...`), as read from the pairing link.
    pub relay_url: String,
    /// Server static public key (base64url), authenticated on every reconnect.
    pub public_key_b64: String,
    pub paired_at: DateTime<Utc>,
    /// Ids of the projects this computer keeps out of the sidebar list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden_projects: Vec<String>,
}

impl ServerEntry {
    pub fn hides(&self, project: &str) -> bool {
        self.hidden_projects.iter().any(|id| id == project)
    }
}

/// Contents of `servers.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ServersFile {
    /// This desktop's device identity, created on the first pairing.
    #[serde(default)]
    pub identity: Option<DeviceIdentity>,
    #[serde(default)]
    pub servers: Vec<ServerEntry>,
}

impl ServersFile {
    pub fn path_in(config_dir: &Path) -> PathBuf {
        config_dir.join(SERVERS_FILE_NAME)
    }

    /// Loads the file (default when missing). On Unix a file readable by
    /// group/others is tightened back to 0600 before reading, because it holds
    /// a private key; `Ok(true)` in the second slot reports that repair.
    pub fn load(path: &Path) -> io::Result<(Self, bool)> {
        let repaired = restrict_permissions(path)?;
        let raw = match std::fs::read(path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Ok((Self::default(), false))
            }
            Err(err) => return Err(err),
        };
        let file: Self = serde_json::from_slice(&raw)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
        Ok((file.sanitized(), repaired))
    }

    /// Atomic write, owner-only (0600) on Unix.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
        orbit_core::atomic_write_private(path, &bytes)
    }

    fn sanitized(mut self) -> Self {
        let mut seen = std::collections::BTreeSet::new();
        self.servers
            .retain(|s| !s.id.is_empty() && seen.insert(s.id.clone()));
        self
    }

    /// Adds or replaces (same id) a server, keeping the list order.
    pub fn upsert(&mut self, entry: ServerEntry) {
        match self.servers.iter_mut().find(|s| s.id == entry.id) {
            // Pairing again does not bring back what was hidden.
            Some(existing) => {
                let hidden_projects = std::mem::take(&mut existing.hidden_projects);
                *existing = ServerEntry {
                    hidden_projects,
                    ..entry
                };
            }
            None => self.servers.push(entry),
        }
    }
}

#[cfg(unix)]
fn restrict_permissions(path: &Path) -> io::Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    match std::fs::metadata(path) {
        Ok(meta) if meta.permissions().mode() & 0o077 != 0 => {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
            Ok(true)
        }
        Ok(_) => Ok(false),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &Path) -> io::Result<bool> {
    Ok(false)
}

/// Cleans the name a server announces before showing it.
pub fn clean_server_name(raw: &str, fallback: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_SERVER_NAME_CHARS)
        .collect();
    if cleaned.is_empty() {
        fallback.to_string()
    } else {
        cleaned
    }
}

/// Short label of a relay URL (`relay.example.com`) for the server list.
pub fn relay_host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#'])
        .next()
        .unwrap_or(rest)
        .to_string()
}

/// `DeviceHandle` wrapper so it can travel inside messages (Debug + Clone).
#[derive(Clone)]
pub struct ServerHandle(pub DeviceHandle);

impl fmt::Debug for ServerHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ServerHandle({})", self.0.desktop_id())
    }
}

/// Events produced by a server's reconnecting worker.
#[derive(Debug, Clone)]
pub enum ServerWorkerEvent {
    Connecting {
        attempt: u32,
    },
    Connected(ServerHandle),
    Message(RemoteMessage),
    Lost {
        message: String,
    },
    /// The server revoked this desktop: the worker stops retrying.
    Revoked {
        reason: String,
    },
}

#[derive(Debug, Clone)]
pub enum ServersMsg {
    PairInputChanged(String),
    Pair,
    Paired(Result<ServerEntry, String>),
    Remove(String),
    Worker(String, u64, ServerWorkerEvent),
    RefreshWorkspaces,
    Sent(Result<(), String>),
}

/// Live state of one server (not persisted).
#[derive(Debug, Clone)]
pub struct ServerRuntime {
    pub status: ConnectionStatus,
    handle: Option<ServerHandle>,
    pub workspaces: Vec<RemoteWorkspaceSummary>,
    pub capabilities: Vec<String>,
    pub version: u32,
    /// Bumped to restart the worker (e.g. after re-pairing the same server).
    generation: u64,
    pub revoked: Option<String>,
}

impl Default for ServerRuntime {
    fn default() -> Self {
        Self {
            status: ConnectionStatus::Connecting { attempt: 0 },
            handle: None,
            workspaces: Vec::new(),
            capabilities: Vec::new(),
            version: 1,
            generation: 0,
            revoked: None,
        }
    }
}

impl ServerRuntime {
    pub fn has_capability(&self, name: &str) -> bool {
        self.capabilities.iter().any(|c| c == name)
    }

    pub fn is_connected(&self) -> bool {
        self.status == ConnectionStatus::Connected && self.handle.is_some()
    }
}

/// A server message the app must act on (e.g. terminal output for a tab).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inbound {
    pub server_id: String,
    pub message: RemoteMessage,
}

pub struct ServersState {
    path: PathBuf,
    pub(crate) file: ServersFile,
    pub(crate) runtime: HashMap<String, ServerRuntime>,
    pub(crate) pair_input: String,
    pub(crate) pairing: bool,
    pub(crate) error: Option<String>,
    pub(crate) notice: Option<String>,
    next_generation: u64,
    /// Servers that (re)connected since the app last asked (remote tabs resubscribe).
    reconnected: Vec<String>,
}

impl ServersState {
    pub fn load(config_dir: &Path) -> Self {
        let path = ServersFile::path_in(config_dir);
        let (file, error, notice) = match ServersFile::load(&path) {
            Ok((file, repaired)) => (
                file,
                None,
                repaired.then(|| {
                    tr("servers.json estava legível por outros usuários; permissões ajustadas para 0600.")
                        .to_string()
                }),
            ),
            Err(err) => (
                ServersFile::default(),
                Some(trf(
                    "Falha ao ler servers.json: {error}",
                    &[("error", &err)],
                )),
                None,
            ),
        };
        let runtime = file
            .servers
            .iter()
            .map(|s| (s.id.clone(), ServerRuntime::default()))
            .collect();
        Self {
            path,
            file,
            runtime,
            pair_input: String::new(),
            pairing: false,
            error,
            notice,
            next_generation: 1,
            reconnected: Vec::new(),
        }
    }

    pub fn servers(&self) -> &[ServerEntry] {
        &self.file.servers
    }

    pub fn runtime(&self, server_id: &str) -> Option<&ServerRuntime> {
        self.runtime.get(server_id)
    }

    pub fn server(&self, server_id: &str) -> Option<&ServerEntry> {
        self.file.servers.iter().find(|s| s.id == server_id)
    }

    /// Hides a server project from this computer's sidebar, or shows it again.
    pub fn set_project_hidden(&mut self, server_id: &str, project: &str, hidden: bool) {
        let Some(entry) = self.file.servers.iter_mut().find(|s| s.id == server_id) else {
            return;
        };
        if entry.hides(project) == hidden {
            return;
        }
        if hidden {
            entry.hidden_projects.push(project.to_string());
        } else {
            entry.hidden_projects.retain(|id| id != project);
        }
        self.persist();
    }

    /// Servers that connected (again) since the last call.
    pub fn take_reconnected(&mut self) -> Vec<String> {
        std::mem::take(&mut self.reconnected)
    }

    /// Workspaces of every server, for syncing remote tabs.
    pub fn all_workspaces(&self) -> impl Iterator<Item = (&str, &[RemoteWorkspaceSummary])> {
        self.runtime
            .iter()
            .map(|(id, rt)| (id.as_str(), rt.workspaces.as_slice()))
    }

    pub fn connected_count(&self) -> usize {
        self.runtime.values().filter(|r| r.is_connected()).count()
    }

    pub fn subscription(&self) -> Subscription<ServersMsg> {
        let Some(identity) = self.file.identity.clone() else {
            return Subscription::none();
        };
        let mut subs = Vec::new();
        for server in &self.file.servers {
            let runtime = self.runtime.get(&server.id);
            if runtime.is_some_and(|r| r.revoked.is_some()) {
                continue;
            }
            let generation = runtime.map_or(0, |r| r.generation);
            subs.push(Subscription::run_with_id(
                ("orbit-server", server.id.clone(), generation),
                server_worker(server.clone(), identity.clone(), generation),
            ));
        }
        if self.runtime.values().any(ServerRuntime::is_connected) {
            subs.push(iced::time::every(WORKSPACES_REFRESH).map(|_| ServersMsg::RefreshWorkspaces));
        }
        Subscription::batch(subs)
    }

    /// Sends one message to a connected server (no-op when offline).
    pub fn send(&self, server_id: &str, message: RemoteMessage) -> Task<ServersMsg> {
        let Some(handle) = self.runtime.get(server_id).and_then(|r| r.handle.clone()) else {
            return Task::none();
        };
        Task::perform(
            async move { handle.0.send(message).await.map_err(short_error) },
            ServersMsg::Sent,
        )
    }

    fn persist(&mut self) {
        if let Err(err) = self.file.save(&self.path) {
            self.error = Some(trf(
                "Falha ao salvar servers.json: {error}",
                &[("error", &err)],
            ));
        }
    }

    /// Applies a message; returns a follow-up task and, when the server sent
    /// something the app must route (terminal output, session ids), that message.
    pub fn update(&mut self, msg: ServersMsg) -> (Task<ServersMsg>, Option<Inbound>) {
        match msg {
            ServersMsg::PairInputChanged(value) => {
                self.pair_input = value;
                self.error = None;
            }
            ServersMsg::Pair => {
                let raw = self.pair_input.trim().to_string();
                if raw.is_empty() || self.pairing {
                    return (Task::none(), None);
                }
                let parsed = match parse_pairing_url(&raw) {
                    Ok(parsed) => parsed,
                    Err(_) => {
                        self.error = Some(
                            tr("Link de pareamento inválido. Use o link de `orbit-server pair`.")
                                .to_string(),
                        );
                        return (Task::none(), None);
                    }
                };
                if self.file.identity.is_none() {
                    self.file.identity = Some(DeviceIdentity::generate());
                    self.persist();
                }
                let Some(identity) = self.file.identity.clone() else {
                    return (Task::none(), None);
                };
                self.pairing = true;
                self.error = None;
                self.notice = None;
                return (
                    Task::perform(
                        pair_server(raw, parsed.relay_ws_url, identity),
                        ServersMsg::Paired,
                    ),
                    None,
                );
            }
            ServersMsg::Paired(result) => {
                self.pairing = false;
                match result {
                    Ok(entry) => {
                        self.pair_input.clear();
                        self.notice =
                            Some(trf("Servidor {name} adicionado.", &[("name", &entry.name)]));
                        let generation = self.bump_generation();
                        let runtime = self.runtime.entry(entry.id.clone()).or_default();
                        *runtime = ServerRuntime {
                            generation,
                            ..ServerRuntime::default()
                        };
                        self.file.upsert(entry);
                        self.persist();
                    }
                    Err(message) => self.error = Some(message),
                }
            }
            ServersMsg::Remove(server_id) => {
                let handle = self.runtime.remove(&server_id).and_then(|r| r.handle);
                self.file.servers.retain(|s| s.id != server_id);
                self.persist();
                if let Some(handle) = handle {
                    return (
                        Task::perform(
                            async move { handle.0.close().await.map_err(short_error) },
                            ServersMsg::Sent,
                        ),
                        None,
                    );
                }
            }
            ServersMsg::Worker(server_id, generation, event) => {
                return self.apply_worker(server_id, generation, event);
            }
            ServersMsg::RefreshWorkspaces => {
                let ids: Vec<String> = self
                    .runtime
                    .iter()
                    .filter(|(_, r)| r.is_connected())
                    .map(|(id, _)| id.clone())
                    .collect();
                return (
                    Task::batch(
                        ids.iter()
                            .map(|id| self.send(id, RemoteMessage::ListWorkspaces)),
                    ),
                    None,
                );
            }
            ServersMsg::Sent(result) => {
                // A failed send means the connection dropped; the worker reconnects.
                if let Err(err) = result {
                    eprintln!("orbit-server send failed: {err}");
                }
            }
        }
        (Task::none(), None)
    }

    fn bump_generation(&mut self) -> u64 {
        self.next_generation += 1;
        self.next_generation
    }

    fn apply_worker(
        &mut self,
        server_id: String,
        generation: u64,
        event: ServerWorkerEvent,
    ) -> (Task<ServersMsg>, Option<Inbound>) {
        let Some(runtime) = self.runtime.get_mut(&server_id) else {
            return (Task::none(), None);
        };
        if runtime.generation != generation {
            return (Task::none(), None);
        }
        match event {
            ServerWorkerEvent::Connecting { attempt } => {
                runtime.status = if attempt == 0 {
                    ConnectionStatus::Connecting { attempt }
                } else {
                    ConnectionStatus::Reconnecting { attempt }
                };
            }
            ServerWorkerEvent::Connected(handle) => {
                runtime.handle = Some(handle);
                runtime.status = ConnectionStatus::Connected;
                self.reconnected.push(server_id);
            }
            ServerWorkerEvent::Lost { message } => {
                runtime.handle = None;
                runtime.status = ConnectionStatus::Error { message };
            }
            ServerWorkerEvent::Revoked { reason } => {
                runtime.handle = None;
                runtime.status = ConnectionStatus::Error {
                    message: tr("Acesso revogado pelo servidor").to_string(),
                };
                runtime.revoked = Some(reason);
            }
            ServerWorkerEvent::Message(message) => {
                return self.apply_message(server_id, message);
            }
        }
        (Task::none(), None)
    }

    fn apply_message(
        &mut self,
        server_id: String,
        message: RemoteMessage,
    ) -> (Task<ServersMsg>, Option<Inbound>) {
        let Some(runtime) = self.runtime.get_mut(&server_id) else {
            return (Task::none(), None);
        };
        match message {
            RemoteMessage::Hello {
                version,
                device_name,
                capabilities,
                ..
            } => {
                runtime.version = version;
                runtime.capabilities = capabilities;
                let mut renamed = false;
                if let Some(entry) = self.file.servers.iter_mut().find(|s| s.id == server_id) {
                    let name = clean_server_name(&device_name, &entry.name);
                    if name != entry.name {
                        entry.name = name;
                        renamed = true;
                    }
                }
                if renamed {
                    self.persist();
                }
            }
            RemoteMessage::Workspaces { workspaces } => {
                runtime.workspaces = workspaces;
            }
            RemoteMessage::AgentStatus {
                ref session_id,
                status,
                ref title,
                ..
            } => {
                for session in runtime
                    .workspaces
                    .iter_mut()
                    .flat_map(|w| w.sessions.iter_mut())
                    .filter(|s| &s.id == session_id)
                {
                    session.status = status;
                    if let Some(title) = title {
                        session.title = title.clone();
                    }
                }
                return (Task::none(), Some(Inbound { server_id, message }));
            }
            RemoteMessage::Ping { nonce } => {
                return (self.send(&server_id, RemoteMessage::Pong { nonce }), None);
            }
            other => {
                return (
                    Task::none(),
                    Some(Inbound {
                        server_id,
                        message: other,
                    }),
                )
            }
        }
        (Task::none(), None)
    }
}

/// Pairs with a server from its one-time link and returns the entry to save.
/// The pairing connection is closed right away; the regular worker then
/// reconnects with the saved identity.
async fn pair_server(
    pairing_url: String,
    relay_ws_url: String,
    identity: DeviceIdentity,
) -> Result<ServerEntry, String> {
    let parsed = parse_pairing_url(&pairing_url).map_err(|e| e.to_string())?;
    let (handle, server_id, mut events) =
        DeviceHandle::pair_with_url(&pairing_url, identity, DEVICE_NAME)
            .await
            .map_err(pairing_error)?;
    // Ask for the server name, wait briefly for it, then close.
    let _ = handle
        .send(RemoteMessage::Hello {
            version: PROTOCOL_VERSION,
            device_name: DEVICE_NAME.to_string(),
            capabilities: Vec::new(),
            app_version: None,
            host_kind: None,
        })
        .await;
    let fallback = relay_host(&relay_ws_url);
    let name = tokio::time::timeout(Duration::from_secs(4), async {
        while let Some(event) = events.recv().await {
            if let DeviceEvent::MessageReceived(RemoteMessage::Hello { device_name, .. }) = event {
                return Some(device_name);
            }
        }
        None
    })
    .await
    .ok()
    .flatten()
    .map_or_else(|| fallback.clone(), |n| clean_server_name(&n, &fallback));
    let _ = handle.close().await;
    Ok(ServerEntry {
        id: server_id,
        name,
        relay_url: relay_ws_url,
        public_key_b64: parsed.desktop_public_key_b64,
        paired_at: Utc::now(),
        hidden_projects: Vec::new(),
    })
}

fn pairing_error(err: ClientError) -> String {
    match err {
        ClientError::RelayError { .. } => trf(
            "O servidor recusou o pareamento ({error}). Gere um link novo com `orbit-server pair`.",
            &[("error", &short_error(err))],
        ),
        other => trf(
            "Falha ao parear: {error}",
            &[("error", &short_error(other))],
        ),
    }
}

/// Reconnecting outbound connection to one server. Restarted by iced when the
/// subscription id (server id, generation) changes; dropped when removed.
fn server_worker(
    server: ServerEntry,
    identity: DeviceIdentity,
    generation: u64,
) -> impl Stream<Item = ServersMsg> {
    iced::stream::channel(64, move |mut output| async move {
        let id = server.id.clone();
        let mut attempt: u32 = 0;
        loop {
            let _ = output
                .send(ServersMsg::Worker(
                    id.clone(),
                    generation,
                    ServerWorkerEvent::Connecting { attempt },
                ))
                .await;
            let result = DeviceHandle::reconnect(
                &server.relay_url,
                server.id.clone(),
                server.public_key_b64.clone(),
                identity.clone(),
            )
            .await;
            let message = match result {
                Ok((handle, mut events)) => {
                    attempt = 0;
                    let _ = handle
                        .send(RemoteMessage::Hello {
                            version: PROTOCOL_VERSION,
                            device_name: DEVICE_NAME.to_string(),
                            capabilities: Vec::new(),
                            app_version: None,
                            host_kind: None,
                        })
                        .await;
                    let _ = handle.send(RemoteMessage::ListWorkspaces).await;
                    let _ = output
                        .send(ServersMsg::Worker(
                            id.clone(),
                            generation,
                            ServerWorkerEvent::Connected(ServerHandle(handle)),
                        ))
                        .await;
                    let mut revoked = None;
                    while let Some(event) = events.recv().await {
                        match event {
                            DeviceEvent::MessageReceived(message) => {
                                let _ = output
                                    .send(ServersMsg::Worker(
                                        id.clone(),
                                        generation,
                                        ServerWorkerEvent::Message(message),
                                    ))
                                    .await;
                            }
                            DeviceEvent::Revoked { reason } => {
                                revoked = Some(reason);
                                break;
                            }
                            DeviceEvent::Disconnected | DeviceEvent::DesktopDisconnected => break,
                            DeviceEvent::PushRegistered | DeviceEvent::Error(_) => {}
                        }
                    }
                    if let Some(reason) = revoked {
                        let _ = output
                            .send(ServersMsg::Worker(
                                id.clone(),
                                generation,
                                ServerWorkerEvent::Revoked { reason },
                            ))
                            .await;
                        std::future::pending::<()>().await;
                    }
                    tr("Conexão com o servidor perdida").to_string()
                }
                Err(ClientError::Revoked(reason)) => {
                    let _ = output
                        .send(ServersMsg::Worker(
                            id.clone(),
                            generation,
                            ServerWorkerEvent::Revoked { reason },
                        ))
                        .await;
                    std::future::pending::<()>().await;
                    unreachable!()
                }
                Err(err) => short_error(err),
            };
            attempt = attempt.saturating_add(1);
            let _ = output
                .send(ServersMsg::Worker(
                    id.clone(),
                    generation,
                    ServerWorkerEvent::Lost { message },
                ))
                .await;
            tokio::time::sleep(backoff_delay(attempt)).await;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_core::remote::{RemoteAgentStatus, RemoteSessionKind, RemoteSessionSummary};

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "orbit-servers-test-{label}-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn hidden_server_projects_are_saved_and_survive_pairing_again() {
        let dir = temp_dir("hidden");
        let path = ServersFile::path_in(&dir);
        let mut file = ServersFile::default();
        file.upsert(entry("srv", "oracle"));
        file.save(&path).unwrap();
        // Nothing new in the file of someone who hides nothing.
        assert!(!std::fs::read_to_string(&path)
            .unwrap()
            .contains("hidden_projects"));

        let mut state = ServersState::load(&dir);
        state.set_project_hidden("srv", "w1", true);
        state.set_project_hidden("srv", "w1", true);
        state.set_project_hidden("other", "w1", true);
        let (mut file, _) = ServersFile::load(&path).unwrap();
        assert_eq!(file.servers[0].hidden_projects, ["w1"]);

        file.upsert(entry("srv", "oracle-new"));
        assert_eq!(file.servers[0].name, "oracle-new");
        assert!(file.servers[0].hides("w1"));

        state.set_project_hidden("srv", "w1", false);
        assert!(!state.servers()[0].hides("w1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn entry(id: &str, name: &str) -> ServerEntry {
        ServerEntry {
            id: id.to_string(),
            name: name.to_string(),
            relay_url: "wss://relay.example.com".to_string(),
            public_key_b64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
            paired_at: Utc::now(),
            hidden_projects: Vec::new(),
        }
    }

    fn state_with(servers: &[ServerEntry]) -> (ServersState, PathBuf) {
        let dir = temp_dir("state");
        let file = ServersFile {
            identity: Some(DeviceIdentity::generate()),
            servers: servers.to_vec(),
        };
        file.save(&ServersFile::path_in(&dir)).unwrap();
        (ServersState::load(&dir), dir)
    }

    #[test]
    fn servers_file_roundtrip_is_owner_only_and_deduplicated() {
        let dir = temp_dir("roundtrip");
        let path = ServersFile::path_in(&dir);
        let identity = DeviceIdentity::generate();
        let file = ServersFile {
            identity: Some(identity.clone()),
            servers: vec![entry("a", "oracle"), entry("a", "dup"), entry("b", "casa")],
        };
        file.save(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let (loaded, repaired) = ServersFile::load(&path).unwrap();
        assert!(!repaired);
        assert_eq!(loaded.identity.unwrap().id(), identity.id());
        let ids: Vec<_> = loaded.servers.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(ids, ["oracle", "casa"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn world_readable_servers_file_is_tightened_on_load() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("perms");
        let path = ServersFile::path_in(&dir);
        ServersFile::default().save(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let (_, repaired) = ServersFile::load(&path).unwrap();
        assert!(repaired);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let state = ServersState::load(&dir);
        assert!(state.notice.is_none(), "already repaired, no second notice");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_file_loads_empty_without_identity() {
        let dir = temp_dir("missing");
        let state = ServersState::load(&dir);
        assert!(state.servers().is_empty());
        assert!(state.file.identity.is_none());
        assert!(state.error.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn upsert_replaces_same_server() {
        let mut file = ServersFile::default();
        file.upsert(entry("a", "one"));
        file.upsert(entry("b", "two"));
        file.upsert(entry("a", "renamed"));
        let names: Vec<_> = file.servers.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["renamed", "two"]);
    }

    #[test]
    fn server_names_and_hosts_are_cleaned() {
        assert_eq!(clean_server_name("  oracle\u{7}  ", "x"), "oracle");
        assert_eq!(clean_server_name("", "relay.host"), "relay.host");
        assert_eq!(clean_server_name(&"a".repeat(80), "x").chars().count(), 40);
        assert_eq!(
            relay_host("wss://relay.example.com/ws"),
            "relay.example.com"
        );
        assert_eq!(relay_host("relay.example.com"), "relay.example.com");
    }

    #[test]
    fn invalid_pairing_link_reports_error_without_network() {
        let dir = temp_dir("pair");
        let mut state = ServersState::load(&dir);
        let _ = state.update(ServersMsg::PairInputChanged("https://example.com".into()));
        let _ = state.update(ServersMsg::Pair);
        assert!(!state.pairing);
        assert!(state.error.is_some());
        assert!(
            state.file.identity.is_none(),
            "no identity created for a bad link"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hello_and_workspaces_update_runtime_and_persist_name() {
        let (mut state, dir) = state_with(&[entry("srv", "relay.example.com")]);
        let generation = state.runtime["srv"].generation;
        let _ = state.update(ServersMsg::Worker(
            "srv".into(),
            generation,
            ServerWorkerEvent::Message(RemoteMessage::Hello {
                version: 2,
                device_name: "oracle-arm".into(),
                capabilities: vec!["server".into(), "resize".into()],
                app_version: None,
                host_kind: None,
            }),
        ));
        let rt = state.runtime("srv").unwrap();
        assert_eq!(rt.version, 2);
        assert!(rt.has_capability("resize"));
        assert!(!rt.has_capability("close_session"));
        assert_eq!(state.server("srv").unwrap().name, "oracle-arm");
        let (reloaded, _) = ServersFile::load(&ServersFile::path_in(&dir)).unwrap();
        assert_eq!(reloaded.servers[0].name, "oracle-arm");

        let workspaces = vec![RemoteWorkspaceSummary {
            id: "w1".into(),
            name: "api".into(),
            path: "/srv/projects/api".into(),
            sessions: vec![RemoteSessionSummary {
                id: "s1".into(),
                title: "Shell".into(),
                kind: RemoteSessionKind::Shell,
                status: RemoteAgentStatus::Idle,
                finished: false,
            }],
            hidden: false,
        }];
        let (_, inbound) = state.update(ServersMsg::Worker(
            "srv".into(),
            generation,
            ServerWorkerEvent::Message(RemoteMessage::Workspaces {
                workspaces: workspaces.clone(),
            }),
        ));
        assert!(inbound.is_none());
        assert_eq!(state.runtime("srv").unwrap().workspaces, workspaces);

        let (_, inbound) = state.update(ServersMsg::Worker(
            "srv".into(),
            generation,
            ServerWorkerEvent::Message(RemoteMessage::AgentStatus {
                session_id: "s1".into(),
                status: RemoteAgentStatus::Running,
                detail: None,
                title: None,
                finished: false,
            }),
        ));
        assert!(inbound.is_some());
        assert_eq!(
            state.runtime("srv").unwrap().workspaces[0].sessions[0].status,
            RemoteAgentStatus::Running
        );

        let (_, inbound) = state.update(ServersMsg::Worker(
            "srv".into(),
            generation,
            ServerWorkerEvent::Message(RemoteMessage::SessionOpened {
                session_id: "s2".into(),
            }),
        ));
        assert_eq!(inbound.unwrap().server_id, "srv");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_generation_and_unknown_server_are_ignored() {
        let (mut state, dir) = state_with(&[entry("srv", "oracle")]);
        let _ = state.update(ServersMsg::Worker(
            "srv".into(),
            999,
            ServerWorkerEvent::Lost {
                message: "x".into(),
            },
        ));
        assert_eq!(
            state.runtime("srv").unwrap().status,
            ConnectionStatus::Connecting { attempt: 0 }
        );
        let _ = state.update(ServersMsg::Worker(
            "nope".into(),
            0,
            ServerWorkerEvent::Lost {
                message: "x".into(),
            },
        ));
        assert!(state.runtime("nope").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn revoked_server_stops_its_worker_and_remove_forgets_it() {
        let (mut state, dir) = state_with(&[entry("a", "one"), entry("b", "two")]);
        let _ = state.update(ServersMsg::Worker(
            "a".into(),
            0,
            ServerWorkerEvent::Revoked {
                reason: "revoked".into(),
            },
        ));
        let rt = state.runtime("a").unwrap();
        assert!(rt.revoked.is_some());
        assert!(matches!(rt.status, ConnectionStatus::Error { .. }));
        let _ = state.update(ServersMsg::Remove("a".into()));
        assert!(state.server("a").is_none());
        assert!(state.runtime("a").is_none());
        let (reloaded, _) = ServersFile::load(&ServersFile::path_in(&dir)).unwrap();
        assert_eq!(reloaded.servers.len(), 1);
        assert_eq!(reloaded.servers[0].id, "b");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn several_servers_connect_independently() {
        let (mut state, dir) = state_with(&[entry("a", "one"), entry("b", "two")]);
        let _ = state.update(ServersMsg::Worker(
            "b".into(),
            0,
            ServerWorkerEvent::Connecting { attempt: 3 },
        ));
        assert_eq!(
            state.runtime("b").unwrap().status,
            ConnectionStatus::Reconnecting { attempt: 3 }
        );
        assert_eq!(
            state.runtime("a").unwrap().status,
            ConnectionStatus::Connecting { attempt: 0 }
        );
        assert_eq!(state.connected_count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Ponta a ponta: relay local + `orbit-server` real; o desktop pareia pelo link,
/// reconecta pelo worker e recebe nome, capabilities e projetos do servidor.
#[cfg(all(test, unix))]
pub(super) mod e2e {
    use super::*;
    use iced::futures::StreamExt;
    use orbit_relay::{RelayConfig, RelayServer};
    use orbit_server::config::{ServerConfig, WorkspaceConfig};
    use orbit_server::control::{send_control, ControlRequest, ControlResponse};
    use orbit_server::server::{run_server, RunOptions};
    use std::time::Instant;
    use tokio::sync::oneshot;

    pub(super) struct Harness {
        pub base: PathBuf,
        pub relay_url: String,
        pub socket_path: PathBuf,
        relay_stop: Option<oneshot::Sender<()>>,
        server_stop: Option<oneshot::Sender<()>>,
    }

    impl Harness {
        pub async fn start(label: &str) -> Self {
            let base = std::env::temp_dir().join(format!(
                "orbit-desktop-servers-{label}-{}",
                uuid::Uuid::new_v4()
            ));
            let project = base.join("project");
            std::fs::create_dir_all(&project).unwrap();
            let relay = RelayServer::bind(
                RelayConfig {
                    bind: "127.0.0.1:0".to_string(),
                    public_url: "http://127.0.0.1".to_string(),
                    web_dir: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("../../crates/orbit-relay/web"),
                    rate_per_sec: 500,
                    ..RelayConfig::default()
                },
                None,
            )
            .await
            .expect("bind relay");
            let relay_url = format!("http://{}", relay.local_addr);
            let (relay_stop, relay_rx) = oneshot::channel::<()>();
            tokio::spawn(async move {
                let _ = relay
                    .serve_with_shutdown(async move {
                        let _ = relay_rx.await;
                    })
                    .await;
            });
            let socket_path = base.join("orbit-server.sock");
            let config = ServerConfig {
                relay_url: relay_url.clone(),
                server_name: "Oracle Test".to_string(),
                allowed_roots: vec![base.clone()],
                max_sessions: None,
                default_shell: Some("/bin/sh".to_string()),
                resume_queue_after_restart: false,
                vaults: Vec::new(),
                workspaces: vec![WorkspaceConfig {
                    name: "demo".to_string(),
                    path: project,
                    linked_vaults: Vec::new(),
                    trust_repo_vault_links: false,
                }],
            };
            let (server_stop, server_rx) = oneshot::channel::<()>();
            let (state_dir, sock) = (base.join("state"), socket_path.clone());
            tokio::spawn(async move {
                run_server(
                    RunOptions {
                        config,
                        state_dir,
                        socket_path: sock,
                        skip_root_check: true,
                        update: None,
                    },
                    server_rx,
                )
                .await
            });
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if let Ok(ControlResponse::Status {
                    connected_to_relay: true,
                    ..
                }) = send_control(&socket_path, ControlRequest::Status).await
                {
                    break;
                }
                assert!(Instant::now() < deadline, "orbit-server did not connect");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Self {
                base,
                relay_url,
                socket_path,
                relay_stop: Some(relay_stop),
                server_stop: Some(server_stop),
            }
        }

        /// One-time pairing link, with the relay's ephemeral port.
        pub async fn pairing_url(&self) -> String {
            match send_control(&self.socket_path, ControlRequest::Pair)
                .await
                .expect("pair via socket")
            {
                ControlResponse::Pair { pairing_url, .. } => {
                    let fragment = pairing_url.split('#').nth(1).unwrap();
                    format!("{}/pair#{fragment}", self.relay_url)
                }
                other => panic!("expected Pair, got {other:?}"),
            }
        }
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            if let Some(tx) = self.server_stop.take() {
                let _ = tx.send(());
            }
            if let Some(tx) = self.relay_stop.take() {
                let _ = tx.send(());
            }
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    /// Feeds worker events into `state` until `done` holds (10 s limit).
    pub(super) async fn pump_until(
        state: &mut ServersState,
        stream: &mut (impl Stream<Item = ServersMsg> + Unpin),
        inbound: &mut Vec<Inbound>,
        done: impl Fn(&ServersState, &[Inbound]) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(state, inbound) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "timed out waiting for the server");
            let Ok(Some(msg)) = tokio::time::timeout(left, stream.next()).await else {
                panic!("server worker ended or timed out");
            };
            let (_, routed) = state.update(msg);
            inbound.extend(routed);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn desktop_pairs_and_lists_server_projects() {
        let harness = Harness::start("pair").await;
        let url = harness.pairing_url().await;
        let parsed = parse_pairing_url(&url).unwrap();
        let identity = DeviceIdentity::generate();
        let entry = pair_server(url.clone(), parsed.relay_ws_url.clone(), identity.clone())
            .await
            .expect("pair desktop with server");
        assert_eq!(entry.name, "Oracle Test");
        assert_eq!(entry.id, parsed.desktop_id);
        assert!(entry.relay_url.starts_with("ws://127.0.0.1:"));

        // A pairing link is single-use.
        let again = pair_server(url, parsed.relay_ws_url, DeviceIdentity::generate()).await;
        assert!(again.is_err());

        let dir = harness.base.join("desktop-config");
        std::fs::create_dir_all(&dir).unwrap();
        ServersFile {
            identity: Some(identity.clone()),
            servers: vec![entry.clone()],
        }
        .save(&ServersFile::path_in(&dir))
        .unwrap();
        let mut state = ServersState::load(&dir);
        let mut stream = Box::pin(server_worker(entry.clone(), identity, 0));
        let mut inbound = Vec::new();
        pump_until(&mut state, &mut stream, &mut inbound, |s, _| {
            s.runtime(&entry.id)
                .is_some_and(|r| r.is_connected() && !r.workspaces.is_empty() && r.version >= 2)
        })
        .await;
        let rt = state.runtime(&entry.id).unwrap();
        assert!(rt.has_capability("server"));
        assert!(rt.has_capability("open_shell"));
        assert_eq!(rt.workspaces[0].name, "demo");
        assert_eq!(state.connected_count(), 1);
    }
}

/// Ponta a ponta das abas remotas (Fase 2b): shell aberto no servidor, entrada
/// digitada no desktop e saída em ordem com `Ack`, tudo pelo relay.
#[cfg(all(test, unix))]
mod e2e_tabs {
    use super::e2e::{pump_until, Harness};
    use super::*;
    use crate::remote_tabs::{RemoteTabs, SessionTransport};

    async fn flush(state: &ServersState, tabs: &mut RemoteTabs) {
        for (server_id, message) in tabs.take_outbox() {
            let handle = state.runtime[&server_id].handle.clone().expect("connected");
            handle.0.send(message).await.expect("send to server");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn remote_tab_types_into_a_server_shell_and_reads_its_output() {
        let harness = Harness::start("tabs").await;
        let url = harness.pairing_url().await;
        let parsed = parse_pairing_url(&url).unwrap();
        let identity = DeviceIdentity::generate();
        let entry = pair_server(url, parsed.relay_ws_url, identity.clone())
            .await
            .unwrap();
        let dir = harness.base.join("desktop-config");
        std::fs::create_dir_all(&dir).unwrap();
        ServersFile {
            identity: Some(identity.clone()),
            servers: vec![entry.clone()],
        }
        .save(&ServersFile::path_in(&dir))
        .unwrap();
        let mut state = ServersState::load(&dir);
        let mut stream = Box::pin(server_worker(entry.clone(), identity, 0));
        let mut inbound = Vec::new();
        let sid = entry.id.clone();
        pump_until(&mut state, &mut stream, &mut inbound, |s, _| {
            s.runtime(&sid)
                .is_some_and(|r| r.is_connected() && !r.workspaces.is_empty())
        })
        .await;
        assert_eq!(state.take_reconnected(), std::slice::from_ref(&sid));
        let workspace_id = state.runtime(&sid).unwrap().workspaces[0].id.clone();

        let mut tabs = RemoteTabs::default();
        tabs.expect_open(&sid);
        let handle = state.runtime[&sid].handle.clone().unwrap();
        handle
            .0
            .send(RemoteMessage::OpenShell {
                workspace_id,
                cols: Some(100),
                rows: Some(30),
            })
            .await
            .unwrap();
        pump_until(&mut state, &mut stream, &mut inbound, |_, inb| {
            inb.iter()
                .any(|i| matches!(i.message, RemoteMessage::SessionOpened { .. }))
        })
        .await;
        let session_id = inbound
            .iter()
            .find_map(|i| match &i.message {
                RemoteMessage::SessionOpened { session_id } => Some(session_id.clone()),
                _ => None,
            })
            .unwrap();
        assert!(tabs.take_expected_open(&sid));
        let (tab, new) = tabs.open(&sid, &session_id, "Shell");
        assert!(new);
        tabs.resize(tab, 90, 28).unwrap();
        tabs.write(tab, b"echo ORBIT_DESKTOP_$((40+2))\n").unwrap();
        flush(&state, &mut tabs).await;

        let mut screen = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !String::from_utf8_lossy(&screen).contains("ORBIT_DESKTOP_42") {
            assert!(
                std::time::Instant::now() < deadline,
                "no output from the server shell"
            );
            inbound.clear();
            pump_until(&mut state, &mut stream, &mut inbound, |_, inb| {
                inb.iter()
                    .any(|i| matches!(i.message, RemoteMessage::TerminalOutput { .. }))
            })
            .await;
            for item in inbound.drain(..) {
                if let RemoteMessage::TerminalOutput {
                    session_id: out_session,
                    seq,
                    data,
                    is_base64,
                } = item.message
                {
                    if let Some((id, bytes)) =
                        tabs.accept_output(&item.server_id, &out_session, seq, &data, is_base64)
                    {
                        assert_eq!(id, tab);
                        screen.extend_from_slice(&bytes);
                    }
                }
            }
            // Acks keep the credit window open.
            flush(&state, &mut tabs).await;
        }

        // Ending the session on the server removes it from the project list.
        tabs.end_on_server(tab);
        flush(&state, &mut tabs).await;
        handle.0.send(RemoteMessage::ListWorkspaces).await.unwrap();
        let sid2 = sid.clone();
        let gone = session_id.clone();
        pump_until(&mut state, &mut stream, &mut inbound, move |s, _| {
            s.runtime(&sid2).is_some_and(|r| {
                !r.workspaces
                    .iter()
                    .flat_map(|w| w.sessions.iter())
                    .any(|x| x.id == gone)
            })
        })
        .await;
    }
}
