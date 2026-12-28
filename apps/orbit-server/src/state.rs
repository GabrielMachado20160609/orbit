//! Persistence of the `orbit-server` state in `$STATE_DIRECTORY`:
//! - `identity.json` (0600, static X25519 key)
//! - `devices.json` (0600, paired devices)
//! - `push.json` (0600, where to send the notices of each phone)
//! - `sessions.json` (workspaces and live sessions to restore)
//! - `agent_queue.json` (0600, request queue for the agents)
//! - `scrollback/<session_id>.ansi` (screens saved through `OrbitStorage`)

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use orbit_core::remote::RemotePushTarget;
use orbit_core::{AgentKind, OrbitStorage, SessionId, SessionKind, WorkspaceId};
use orbit_remote_client::{DesktopIdentity, PairedDevice};
use serde::{Deserialize, Serialize};

use crate::security::{verify_secret_file_mode, write_secret_file};
use crate::server::StoredQueue;

pub const IDENTITY_FILE: &str = "identity.json";
pub const DEVICES_FILE: &str = "devices.json";
pub const PUSH_FILE: &str = "push.json";
pub const SESSIONS_FILE: &str = "sessions.json";
pub const QUEUE_FILE: &str = "agent_queue.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedSession {
    pub id: SessionId,
    pub title: String,
    pub kind: SessionKind,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "orbit_core::agent::deserialize_optional_agent_kind"
    )]
    pub agent_kind: Option<AgentKind>,
    /// CLI conversation resumed by the phone, when it is not the one with the same id as the
    /// session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// Model chosen on the phone when opening the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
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

/// Loads or creates the X25519 identity in `state_dir/identity.json`, refusing to start if the
/// existing file has a permission more open than `0600`.
pub fn load_or_create_identity(state_dir: &Path) -> Result<DesktopIdentity, String> {
    crate::config::ensure_private_dir(state_dir)
        .map_err(|e| format!("Failed to prepare the state directory: {e}"))?;
    let path = state_dir.join(IDENTITY_FILE);
    if path.exists() {
        verify_secret_file_mode(&path)?;
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
        serde_json::from_str(&raw)
            .map_err(|e| format!("Invalid identity in {}: {e}", path.display()))
    } else {
        let identity = DesktopIdentity::generate();
        let json = serde_json::to_vec_pretty(&identity)
            .map_err(|e| format!("Failed to serialize the identity: {e}"))?;
        write_secret_file(&path, &json)
            .map_err(|e| format!("Failed to write {}: {e}", path.display()))?;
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
        fs::read_to_string(&path).map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    serde_json::from_str(&raw).map_err(|e| format!("Invalid device list: {e}"))
}

pub fn save_devices(state_dir: &Path, devices: &[PairedDevice]) -> Result<(), String> {
    let path = state_dir.join(DEVICES_FILE);
    let json = serde_json::to_vec_pretty(devices)
        .map_err(|e| format!("Failed to serialize the devices: {e}"))?;
    write_secret_file(&path, &json).map_err(|e| format!("Failed to write {}: {e}", path.display()))
}

pub fn load_push_targets(state_dir: &Path) -> Result<BTreeMap<String, RemotePushTarget>, String> {
    let path = state_dir.join(PUSH_FILE);
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    verify_secret_file_mode(&path)?;
    let raw =
        fs::read_to_string(&path).map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    // Losing the notices is no reason for the server not to start.
    Ok(serde_json::from_str(&raw).unwrap_or_default())
}

pub fn save_push_targets(
    state_dir: &Path,
    targets: &BTreeMap<String, RemotePushTarget>,
) -> Result<(), String> {
    let path = state_dir.join(PUSH_FILE);
    let json = serde_json::to_vec_pretty(targets)
        .map_err(|e| format!("Failed to serialize the notices: {e}"))?;
    write_secret_file(&path, &json).map_err(|e| format!("Failed to write {}: {e}", path.display()))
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
        .map_err(|e| format!("Failed to serialize the sessions: {e}"))?;
    write_secret_file(&path, &json).map_err(|e| format!("Failed to write {}: {e}", path.display()))
}

/// Request queue. A file that cannot be read is kept aside, so the next save does not erase it.
pub(crate) fn load_queue(state_dir: &Path) -> StoredQueue {
    let path = state_dir.join(QUEUE_FILE);
    let Ok(raw) = fs::read_to_string(&path) else {
        return StoredQueue::default();
    };
    serde_json::from_str(&raw).unwrap_or_else(|err| {
        tracing::warn!(%err, "invalid agent_queue.json; kept as agent_queue.json.bad");
        let _ = fs::rename(&path, state_dir.join(format!("{QUEUE_FILE}.bad")));
        StoredQueue::default()
    })
}

pub(crate) fn save_queue(state_dir: &Path, queue: &StoredQueue) -> Result<(), String> {
    let path = state_dir.join(QUEUE_FILE);
    let json = serde_json::to_vec_pretty(queue)
        .map_err(|e| format!("Failed to serialize the queue: {e}"))?;
    write_secret_file(&path, &json).map_err(|e| format!("Failed to write {}: {e}", path.display()))
}

pub fn save_scrollbacks(state_dir: &Path, entries: &[(SessionId, String)], keep: &[SessionId]) {
    let storage = OrbitStorage::new(state_dir);
    let _ = storage.save_scrollbacks(entries, keep);
}

pub fn load_scrollback(state_dir: &Path, id: SessionId) -> Option<String> {
    OrbitStorage::new(state_dir).load_scrollback(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Disposable state directory: no test touches the real state.
    struct TempState(PathBuf);

    impl TempState {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("orbit-srv-state-{name}-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempState {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Writes a fixture file already with 0600, so the read passes the permission check and reaches
    /// the content.
    fn write_private(path: &Path, contents: &str) {
        fs::write(path, contents).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    fn assert_private_mode(path: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{} should be 0600", path.display());
        }
        #[cfg(not(unix))]
        let _ = path;
    }

    fn paired_device(id: &str, name: &str) -> PairedDevice {
        PairedDevice {
            device_id: id.to_string(),
            public_key_b64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
            name: name.to_string(),
            paired_at: "2026-12-24T12:00:00Z".parse().unwrap(),
        }
    }

    fn push_target(endpoint: &str) -> RemotePushTarget {
        RemotePushTarget {
            endpoint: endpoint.to_string(),
            p256dh: "public-key".to_string(),
            auth: "secret".to_string(),
            vapid_key: "vapid".to_string(),
        }
    }

    fn sample_state() -> PersistedServerState {
        PersistedServerState {
            version: 1,
            workspaces: vec![PersistedWorkspace {
                id: WorkspaceId::new_v4(),
                name: "orbit".to_string(),
                path: PathBuf::from("/srv/orbit"),
                linked_vaults: vec![PathBuf::from("/srv/notes")],
                sessions: vec![
                    PersistedSession {
                        id: SessionId::new_v4(),
                        title: "agent".to_string(),
                        kind: SessionKind::Agent,
                        agent_kind: Some(AgentKind::Codex),
                        conversation: Some("conversation-1".to_string()),
                        model: Some("model-x".to_string()),
                        skip_permissions: true,
                        cwd: PathBuf::from("/srv/orbit"),
                        cols: 120,
                        rows: 40,
                    },
                    PersistedSession {
                        id: SessionId::new_v4(),
                        title: "shell".to_string(),
                        kind: SessionKind::Shell,
                        agent_kind: None,
                        conversation: None,
                        model: None,
                        skip_permissions: false,
                        cwd: PathBuf::from("/srv/orbit/crates"),
                        cols: 80,
                        rows: 24,
                    },
                ],
            }],
        }
    }

    #[test]
    fn identity_is_created_when_missing_and_reloaded_unchanged() {
        let tmp = TempState::new("identity-new");
        // The state directory does not even exist yet.
        let state_dir = tmp.path().join("state");

        let created = load_or_create_identity(&state_dir).unwrap();
        assert_private_mode(&state_dir.join(IDENTITY_FILE));

        let reloaded = load_or_create_identity(&state_dir).unwrap();
        assert_eq!(created, reloaded);
        assert_eq!(created.id(), reloaded.id());
    }

    #[test]
    fn corrupt_identity_is_an_error_and_the_file_is_left_in_place() {
        let tmp = TempState::new("identity-corrupt");
        let path = tmp.path().join(IDENTITY_FILE);
        write_private(&path, "{ not json");

        let err = load_or_create_identity(tmp.path()).unwrap_err();
        assert!(err.contains("Invalid identity"), "{err}");
        // Does not generate another identity over the one that could not be read.
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ not json");
    }

    #[cfg(unix)]
    #[test]
    fn identity_with_open_permissions_is_refused() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = TempState::new("identity-mode");
        load_or_create_identity(tmp.path()).unwrap();
        let path = tmp.path().join(IDENTITY_FILE);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();

        let err = load_or_create_identity(tmp.path()).unwrap_err();
        assert!(err.contains("Insecure permission"), "{err}");
    }

    #[test]
    fn devices_missing_file_loads_empty() {
        let tmp = TempState::new("devices-missing");
        assert_eq!(load_devices(tmp.path()).unwrap(), Vec::new());
        // A state directory that does not exist is also just "no devices".
        assert_eq!(
            load_devices(&tmp.path().join("nothing")).unwrap(),
            Vec::new()
        );
    }

    #[test]
    fn devices_roundtrip_through_disk() {
        let tmp = TempState::new("devices-roundtrip");
        // Saving creates the missing state directory.
        let state_dir = tmp.path().join("state");
        let devices = vec![
            paired_device("dev-1", "phone"),
            paired_device("dev-2", "tablet"),
        ];

        save_devices(&state_dir, &devices).unwrap();
        assert_private_mode(&state_dir.join(DEVICES_FILE));
        assert_eq!(load_devices(&state_dir).unwrap(), devices);

        save_devices(&state_dir, &[]).unwrap();
        assert_eq!(load_devices(&state_dir).unwrap(), Vec::new());
    }

    #[test]
    fn corrupt_devices_file_is_an_error() {
        let tmp = TempState::new("devices-corrupt");
        let path = tmp.path().join(DEVICES_FILE);

        write_private(&path, "this is not a list");
        let err = load_devices(tmp.path()).unwrap_err();
        assert!(err.contains("Invalid device list"), "{err}");

        // Valid JSON, but not the device list.
        write_private(&path, r#"{"device_id":"dev-1"}"#);
        assert!(load_devices(tmp.path()).is_err());
    }

    #[test]
    fn push_targets_missing_file_loads_empty() {
        let tmp = TempState::new("push-missing");
        assert!(load_push_targets(tmp.path()).unwrap().is_empty());
    }

    #[test]
    fn push_targets_roundtrip_through_disk() {
        let tmp = TempState::new("push-roundtrip");
        let targets = BTreeMap::from([
            ("dev-1".to_string(), push_target("https://push.example/1")),
            ("dev-2".to_string(), push_target("https://push.example/2")),
        ]);

        save_push_targets(tmp.path(), &targets).unwrap();
        assert_private_mode(&tmp.path().join(PUSH_FILE));
        assert_eq!(load_push_targets(tmp.path()).unwrap(), targets);
    }

    #[test]
    fn corrupt_push_targets_load_empty_instead_of_failing() {
        let tmp = TempState::new("push-corrupt");
        let path = tmp.path().join(PUSH_FILE);
        write_private(&path, "{ broken");

        // Losing the notices does not stop the server from starting.
        assert!(load_push_targets(tmp.path()).unwrap().is_empty());

        // And the next save leaves a readable file again.
        let targets =
            BTreeMap::from([("dev-1".to_string(), push_target("https://push.example/1"))]);
        save_push_targets(tmp.path(), &targets).unwrap();
        assert_eq!(load_push_targets(tmp.path()).unwrap(), targets);
    }

    #[test]
    fn sessions_missing_file_loads_default() {
        let tmp = TempState::new("sessions-missing");
        assert_eq!(load_sessions(tmp.path()), PersistedServerState::default());
    }

    #[test]
    fn sessions_roundtrip_through_disk() {
        let tmp = TempState::new("sessions-roundtrip");
        let state = sample_state();

        save_sessions(tmp.path(), &state).unwrap();
        assert_private_mode(&tmp.path().join(SESSIONS_FILE));
        assert_eq!(load_sessions(tmp.path()), state);
    }

    #[test]
    fn corrupt_sessions_file_loads_default_and_is_left_in_place() {
        let tmp = TempState::new("sessions-corrupt");
        let path = tmp.path().join(SESSIONS_FILE);
        write_private(&path, "[[[");

        assert_eq!(load_sessions(tmp.path()), PersistedServerState::default());
        assert_eq!(fs::read_to_string(&path).unwrap(), "[[[");
    }

    #[test]
    fn sessions_file_without_the_optional_fields_still_loads() {
        let tmp = TempState::new("sessions-legacy");
        let workspace_id = WorkspaceId::new_v4();
        let session_id = SessionId::new_v4();
        // Old format: without linked_vaults and without the optional session fields.
        let raw = format!(
            r#"{{"version":1,"workspaces":[{{"id":"{workspace_id}","name":"orbit","path":"/srv/orbit","sessions":[{{"id":"{session_id}","title":"shell","kind":"Shell","cwd":"/srv/orbit","cols":80,"rows":24}}]}}]}}"#
        );
        write_private(&tmp.path().join(SESSIONS_FILE), &raw);

        let loaded = load_sessions(tmp.path());
        assert_eq!(loaded.version, 1);
        assert_eq!(loaded.workspaces.len(), 1);
        assert!(loaded.workspaces[0].linked_vaults.is_empty());
        let session = &loaded.workspaces[0].sessions[0];
        assert_eq!(session.id, session_id);
        assert_eq!(session.agent_kind, None);
        assert_eq!(session.conversation, None);
        assert_eq!(session.model, None);
        assert!(!session.skip_permissions);
    }

    #[test]
    fn queue_missing_file_loads_default_and_saves() {
        let tmp = TempState::new("queue-missing");

        let loaded = load_queue(tmp.path());
        save_queue(tmp.path(), &loaded).unwrap();
        assert_private_mode(&tmp.path().join(QUEUE_FILE));

        // What was written reloads and writes back the same.
        let reloaded = load_queue(tmp.path());
        let other = TempState::new("queue-missing-copy");
        save_queue(other.path(), &reloaded).unwrap();
        let first: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(tmp.path().join(QUEUE_FILE)).unwrap())
                .unwrap();
        let second: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(other.path().join(QUEUE_FILE)).unwrap())
                .unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn queue_roundtrip_preserves_tasks_and_received_requests() {
        let tmp = TempState::new("queue-roundtrip");
        let workspace_id = WorkspaceId::new_v4();
        let raw = format!(
            r#"{{"queue":{{"tasks":[[{{"id":3,"workspace":"{workspace_id}","text":"run the tests"}},"waiting"]],"next_id":3}},"received":[["dev-1","req-1"],["dev-1","req-2"]]}}"#
        );
        write_private(&tmp.path().join(QUEUE_FILE), &raw);

        let loaded = load_queue(tmp.path());
        save_queue(tmp.path(), &loaded).unwrap();

        let saved: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(tmp.path().join(QUEUE_FILE)).unwrap())
                .unwrap();
        assert_eq!(saved["queue"]["next_id"], 3);
        assert_eq!(saved["queue"]["tasks"][0][0]["text"], "run the tests");
        assert_eq!(saved["queue"]["tasks"][0][1], "waiting");
        assert_eq!(
            saved["received"],
            serde_json::json!([["dev-1", "req-1"], ["dev-1", "req-2"]])
        );
    }

    #[test]
    fn corrupt_queue_file_is_moved_aside_and_loads_default() {
        let tmp = TempState::new("queue-corrupt");
        let path = tmp.path().join(QUEUE_FILE);
        write_private(&path, "{ broken queue");

        let loaded = load_queue(tmp.path());

        // The unreadable file is kept aside, not deleted or overwritten by the next save.
        assert!(!path.exists());
        let aside = tmp.path().join(format!("{QUEUE_FILE}.bad"));
        assert_eq!(fs::read_to_string(&aside).unwrap(), "{ broken queue");

        save_queue(tmp.path(), &loaded).unwrap();
        assert!(path.exists());
        assert_eq!(fs::read_to_string(&aside).unwrap(), "{ broken queue");
    }

    #[test]
    fn scrollbacks_roundtrip_and_sessions_outside_keep_are_pruned() {
        let tmp = TempState::new("scrollback");
        let kept = SessionId::new_v4();
        let dropped = SessionId::new_v4();

        assert_eq!(load_scrollback(tmp.path(), kept), None);

        save_scrollbacks(
            tmp.path(),
            &[
                (kept, "screen that stays".to_string()),
                (dropped, "screen that goes".to_string()),
            ],
            &[kept, dropped],
        );
        assert_eq!(
            load_scrollback(tmp.path(), kept).as_deref(),
            Some("screen that stays")
        );
        assert_eq!(
            load_scrollback(tmp.path(), dropped).as_deref(),
            Some("screen that goes")
        );

        // Overwrites the saved screen and deletes the one of whoever is no longer alive.
        save_scrollbacks(tmp.path(), &[(kept, "new screen".to_string())], &[kept]);
        assert_eq!(
            load_scrollback(tmp.path(), kept).as_deref(),
            Some("new screen")
        );
        assert_eq!(load_scrollback(tmp.path(), dropped), None);
    }
}
