//! Persistencia do estado do `orbit-server` em `$STATE_DIRECTORY`:
//! - `identity.json` (0600, chave X25519 estatica)
//! - `devices.json` (0600, aparelhos pareados)
//! - `sessions.json` (workspaces e sessoes vivas para restauracao)
//! - `scrollback/<session_id>.ansi` (telas salvas via `OrbitStorage`)

use std::fs;
use std::path::{Path, PathBuf};

use orbit_core::{AgentKind, OrbitStorage, SessionId, SessionKind, WorkspaceId};
use orbit_remote_client::{DesktopIdentity, PairedDevice};
use serde::{Deserialize, Serialize};

use crate::security::{verify_secret_file_mode, write_secret_file};

pub const IDENTITY_FILE: &str = "identity.json";
pub const DEVICES_FILE: &str = "devices.json";
pub const SESSIONS_FILE: &str = "sessions.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedSession {
    pub id: SessionId,
    pub title: String,
    pub kind: SessionKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_kind: Option<AgentKind>,
    #[serde(default)]
    pub skip_permissions: bool,
    pub cwd: PathBuf,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedWorkspace {
    pub id: WorkspaceId,
    pub name: String,
    pub path: PathBuf,
    #[serde(default)]
    pub linked_vaults: Vec<PathBuf>,
    #[serde(default)]
    pub sessions: Vec<PersistedSession>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedServerState {
    pub version: u32,
    #[serde(default)]
    pub workspaces: Vec<PersistedWorkspace>,
}

/// Carrega ou cria a identidade X25519 em `state_dir/identity.json`, recusando iniciar se o
/// arquivo existente tiver permissao mais aberta que `0600`.
pub fn load_or_create_identity(state_dir: &Path) -> Result<DesktopIdentity, String> {
    crate::config::ensure_private_dir(state_dir)
        .map_err(|e| format!("Falha ao preparar diretorio de estado: {e}"))?;
    let path = state_dir.join(IDENTITY_FILE);
    if path.exists() {
        verify_secret_file_mode(&path)?;
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("Falha ao ler {}: {e}", path.display()))?;
        serde_json::from_str(&raw)
            .map_err(|e| format!("Identidade invalida em {}: {e}", path.display()))
    } else {
        let identity = DesktopIdentity::generate();
        let json = serde_json::to_vec_pretty(&identity)
            .map_err(|e| format!("Falha ao serializar identidade: {e}"))?;
        write_secret_file(&path, &json)
            .map_err(|e| format!("Falha ao gravar {}: {e}", path.display()))?;
        Ok(identity)
    }
}

pub fn load_devices(state_dir: &Path) -> Result<Vec<PairedDevice>, String> {
    let path = state_dir.join(DEVICES_FILE);
    if !path.exists() {
        return Ok(Vec::new());
    }
    verify_secret_file_mode(&path)?;
    let raw =
        fs::read_to_string(&path).map_err(|e| format!("Falha ao ler {}: {e}", path.display()))?;
    serde_json::from_str(&raw).map_err(|e| format!("Lista de aparelhos invalida: {e}"))
}

pub fn save_devices(state_dir: &Path, devices: &[PairedDevice]) -> Result<(), String> {
    let path = state_dir.join(DEVICES_FILE);
    let json = serde_json::to_vec_pretty(devices)
        .map_err(|e| format!("Falha ao serializar aparelhos: {e}"))?;
    write_secret_file(&path, &json).map_err(|e| format!("Falha ao gravar {}: {e}", path.display()))
}

pub fn load_sessions(state_dir: &Path) -> PersistedServerState {
    let path = state_dir.join(SESSIONS_FILE);
    fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub fn save_sessions(state_dir: &Path, state: &PersistedServerState) -> Result<(), String> {
    let path = state_dir.join(SESSIONS_FILE);
    let json = serde_json::to_vec_pretty(state)
        .map_err(|e| format!("Falha ao serializar sessoes: {e}"))?;
    write_secret_file(&path, &json).map_err(|e| format!("Falha ao gravar {}: {e}", path.display()))
}

pub fn save_scrollbacks(state_dir: &Path, entries: &[(SessionId, String)], keep: &[SessionId]) {
    let storage = OrbitStorage::new(state_dir);
    let _ = storage.save_scrollbacks(entries, keep);
}

pub fn load_scrollback(state_dir: &Path, id: SessionId) -> Option<String> {
    OrbitStorage::new(state_dir).load_scrollback(id)
}
