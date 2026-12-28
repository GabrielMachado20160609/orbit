//! In-memory state for Orbit Relay.
//!
//! No message payloads or session histories are persisted to disk. The relay
//! tracks only live WebSocket connections, ephemeral single-use pairing codes,
//! and the authorized `device_id` sets pushed by each connected desktop.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use orbit_remote_client::wire::{
    build_pairing_url, relay_error_codes, PushSubscription, RelayEnvelope, RelayToDesktop,
    RelayToDevice,
};
use rand::rngs::OsRng;
use rand::RngCore;
use tokio::sync::mpsc;

use crate::config::RelayConfig;
use crate::push::{self, PushRateLimiter, Vapid};
use crate::version::ReleaseCheck;

const PAIR_CODE_ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const PAIR_CODE_LEN: usize = 8;
const MAX_STORED_PAIR_CODES: usize = 1024;
const MAX_PUSH_SUBSCRIPTIONS: usize = 4096;
/// Maximum devices addressed by one `NotifyPush`.
pub const MAX_NOTIFY_DEVICES: usize = 32;

/// Optional debug tap called with every serialized envelope frame forwarded by
/// the relay (used in integration tests to verify zero plaintext visibility).
pub type RawFrameTap = Arc<dyn Fn(&str) + Send + Sync>;

/// Outbound signal sent to a live WebSocket writer task.
#[derive(Debug, Clone)]
pub enum OutboundSignal {
    Text(String),
    Close,
}

#[derive(Debug, Clone)]
struct PeerConn {
    conn_id: u64,
    tx: mpsc::UnboundedSender<OutboundSignal>,
}

struct DesktopEntry {
    conn_id: u64,
    public_key_b64: String,
    tx: mpsc::UnboundedSender<OutboundSignal>,
    authorized_devices: HashSet<String>,
    connected_devices: HashMap<String, PeerConn>,
    pending_pair_devices: HashMap<String, PeerConn>,
}

struct PairingRecord {
    desktop_id: String,
    expires_at: DateTime<Utc>,
    used: bool,
    failed_attempts: u32,
}

#[derive(Default)]
struct InnerState {
    desktops: HashMap<String, DesktopEntry>,
    pairing_codes: HashMap<String, PairingRecord>,
    /// Web Push subscriptions by (desktop_id, device_id). In memory only.
    push_subs: HashMap<(String, String), PushSubscription>,
    push_limiter: PushRateLimiter,
}

/// Shared in-memory relay state.
pub struct RelayState {
    pub config: RelayConfig,
    next_conn_id: AtomicU64,
    inner: Mutex<InnerState>,
    pub vapid: Vapid,
    pub push_http: reqwest::Client,
    pub(crate) release_check: ReleaseCheck,
    raw_frame_tap: Option<RawFrameTap>,
}

impl RelayState {
    pub fn new(config: RelayConfig, raw_frame_tap: Option<RawFrameTap>) -> Arc<Self> {
        let vapid = Vapid::from_config(
            config.vapid_private_key.as_ref().map(|k| k.expose()),
            config.vapid_subject.as_deref(),
        );
        Arc::new(Self {
            config,
            vapid,
            push_http: push::build_http_client(),
            release_check: ReleaseCheck::default(),
            next_conn_id: AtomicU64::new(1),
            inner: Mutex::new(InnerState::default()),
            raw_frame_tap,
        })
    }

    pub fn next_conn_id(&self) -> u64 {
        self.next_conn_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Registers an authenticated desktop connection, replacing any stale
    /// connection for the same `desktop_id`.
    pub fn register_desktop(
        &self,
        desktop_id: String,
        public_key_b64: String,
        authorized_devices: Vec<String>,
        conn_id: u64,
        tx: mpsc::UnboundedSender<OutboundSignal>,
    ) {
        let mut guard = self.inner.lock().expect("relay state lock poisoned");
        if let Some(old) = guard.desktops.remove(&desktop_id) {
            let _ = old.tx.send(OutboundSignal::Close);
            for (_, dev) in old
                .connected_devices
                .into_iter()
                .chain(old.pending_pair_devices)
            {
                send_device_msg(&dev.tx, &RelayToDevice::DesktopDisconnected);
                let _ = dev.tx.send(OutboundSignal::Close);
            }
        }
        guard.desktops.insert(
            desktop_id,
            DesktopEntry {
                conn_id,
                public_key_b64,
                tx,
                authorized_devices: authorized_devices.into_iter().collect(),
                connected_devices: HashMap::new(),
                pending_pair_devices: HashMap::new(),
            },
        );
    }

    /// Unregisters a desktop connection if `conn_id` matches the active entry.
    pub fn unregister_desktop(&self, desktop_id: &str, conn_id: u64) {
        let mut guard = self.inner.lock().expect("relay state lock poisoned");
        let is_same = guard
            .desktops
            .get(desktop_id)
            .is_some_and(|d| d.conn_id == conn_id);
        if !is_same {
            return;
        }
        if let Some(entry) = guard.desktops.remove(desktop_id) {
            for (_, dev) in entry
                .connected_devices
                .into_iter()
                .chain(entry.pending_pair_devices)
            {
                send_device_msg(&dev.tx, &RelayToDevice::DesktopDisconnected);
                let _ = dev.tx.send(OutboundSignal::Close);
            }
        }
        guard
            .pairing_codes
            .retain(|_, rec| rec.desktop_id != desktop_id);
    }

    /// Creates a fresh single-use pairing code for a connected desktop.
    pub fn create_pairing_code(
        &self,
        desktop_id: &str,
        conn_id: u64,
    ) -> Result<(String, String, DateTime<Utc>), (&'static str, String)> {
        let mut guard = self.inner.lock().expect("relay state lock poisoned");
        let public_key_b64 = match guard.desktops.get(desktop_id) {
            Some(d) if d.conn_id == conn_id => d.public_key_b64.clone(),
            _ => {
                return Err((
                    relay_error_codes::DESKTOP_OFFLINE,
                    "desktop is not registered".to_string(),
                ));
            }
        };

        let now = Utc::now();
        if guard.pairing_codes.len() >= MAX_STORED_PAIR_CODES {
            guard
                .pairing_codes
                .retain(|_, r| !r.used && r.expires_at > now);
        }

        let (formatted, normalized) = loop {
            let formatted = generate_pairing_code();
            let normalized = normalize_code(&formatted);
            if !guard.pairing_codes.contains_key(&normalized) {
                break (formatted, normalized);
            }
        };

        let ttl = ChronoDuration::from_std(self.config.pair_ttl)
            .unwrap_or_else(|_| ChronoDuration::seconds(300));
        let expires_at = now + ttl;

        guard.pairing_codes.insert(
            normalized,
            PairingRecord {
                desktop_id: desktop_id.to_string(),
                expires_at,
                used: false,
                failed_attempts: 0,
            },
        );

        let pairing_url = build_pairing_url(&self.config.public_url, &formatted, &public_key_b64);
        Ok((formatted, pairing_url, expires_at))
    }

    /// Pre-validates a pairing code before issuing the key-possession challenge.
    pub fn validate_pairing_code(&self, code: &str) -> Result<String, (&'static str, String)> {
        let guard = self.inner.lock().expect("relay state lock poisoned");
        self.validate_pairing_code_locked(&guard, code)
    }

    fn validate_pairing_code_locked(
        &self,
        state: &InnerState,
        code: &str,
    ) -> Result<String, (&'static str, String)> {
        let normalized = normalize_code(code);
        let Some(rec) = state.pairing_codes.get(&normalized) else {
            return Err((
                relay_error_codes::INVALID_PAIR_CODE,
                "invalid pairing code".to_string(),
            ));
        };
        if rec.used {
            return Err((
                relay_error_codes::INVALID_PAIR_CODE,
                "pairing code already used".to_string(),
            ));
        }
        if Utc::now() > rec.expires_at {
            return Err((
                relay_error_codes::PAIR_CODE_EXPIRED,
                "pairing code expired".to_string(),
            ));
        }
        if rec.failed_attempts >= self.config.max_pair_attempts {
            return Err((
                relay_error_codes::PAIR_TOO_MANY_ATTEMPTS,
                "pairing code locked after too many failed attempts".to_string(),
            ));
        }
        let Some(desktop) = state.desktops.get(&rec.desktop_id) else {
            return Err((
                relay_error_codes::DESKTOP_OFFLINE,
                "desktop is offline".to_string(),
            ));
        };
        let active_count = desktop.connected_devices.len() + desktop.pending_pair_devices.len();
        if active_count >= self.config.max_devices_per_desktop {
            return Err((
                relay_error_codes::MAX_DEVICES_REACHED,
                "desktop reached maximum concurrent devices".to_string(),
            ));
        }
        Ok(rec.desktop_id.clone())
    }

    /// Records a failed challenge attempt against a pairing code.
    pub fn record_pair_failure(&self, code: &str) {
        let mut guard = self.inner.lock().expect("relay state lock poisoned");
        let normalized = normalize_code(code);
        if let Some(rec) = guard.pairing_codes.get_mut(&normalized) {
            rec.failed_attempts = rec.failed_attempts.saturating_add(1);
        }
    }

    /// Atomically consumes a valid pairing code after the device proved key
    /// possession, queues the device as pending approval, and forwards
    /// `PairRequest` to the desktop. The desktop alone decides: it verifies the
    /// opaque `pairing_proof` against its local pairing secret before approving.
    #[allow(clippy::too_many_arguments)]
    pub fn consume_pairing_code_and_notify(
        &self,
        code: &str,
        device_id: String,
        device_public_key: String,
        device_ephemeral_key: String,
        device_name: String,
        pairing_proof: String,
        conn_id: u64,
        device_tx: mpsc::UnboundedSender<OutboundSignal>,
    ) -> Result<String, (&'static str, String)> {
        let mut guard = self.inner.lock().expect("relay state lock poisoned");
        let desktop_id = self.validate_pairing_code_locked(&guard, code)?;

        let normalized = normalize_code(code);
        if let Some(rec) = guard.pairing_codes.get_mut(&normalized) {
            rec.used = true;
        }

        let desktop = guard.desktops.get_mut(&desktop_id).ok_or((
            relay_error_codes::DESKTOP_OFFLINE,
            "desktop is offline".to_string(),
        ))?;

        if let Some(prev) = desktop.pending_pair_devices.insert(
            device_id.clone(),
            PeerConn {
                conn_id,
                tx: device_tx,
            },
        ) {
            let _ = prev.tx.send(OutboundSignal::Close);
        }

        send_desktop_msg(
            &desktop.tx,
            &RelayToDesktop::PairRequest {
                device_id,
                device_public_key,
                device_ephemeral_key,
                device_name,
                code: code.to_string(),
                pairing_proof,
            },
        );

        Ok(desktop_id)
    }

    /// Pre-validates that a reconnecting device is authorized for an online desktop.
    pub fn validate_device_reconnect(
        &self,
        desktop_id: &str,
        device_id: &str,
    ) -> Result<(), (&'static str, String)> {
        let guard = self.inner.lock().expect("relay state lock poisoned");
        self.validate_device_reconnect_locked(&guard, desktop_id, device_id)
    }

    fn validate_device_reconnect_locked(
        &self,
        state: &InnerState,
        desktop_id: &str,
        device_id: &str,
    ) -> Result<(), (&'static str, String)> {
        let Some(desktop) = state.desktops.get(desktop_id) else {
            return Err((
                relay_error_codes::DESKTOP_OFFLINE,
                "desktop is offline".to_string(),
            ));
        };
        if !desktop.authorized_devices.contains(device_id) {
            return Err((
                relay_error_codes::UNAUTHORIZED,
                "device is not authorized for this desktop".to_string(),
            ));
        }
        let already_connected = desktop.connected_devices.contains_key(device_id);
        let active_count = desktop.connected_devices.len() + desktop.pending_pair_devices.len();
        if !already_connected && active_count >= self.config.max_devices_per_desktop {
            return Err((
                relay_error_codes::MAX_DEVICES_REACHED,
                "desktop reached maximum concurrent devices".to_string(),
            ));
        }
        Ok(())
    }

    /// Registers an authenticated reconnecting device and notifies the desktop.
    pub fn attach_reconnected_device(
        &self,
        desktop_id: &str,
        device_id: String,
        device_ephemeral_key: String,
        conn_id: u64,
        device_tx: mpsc::UnboundedSender<OutboundSignal>,
    ) -> Result<(), (&'static str, String)> {
        let mut guard = self.inner.lock().expect("relay state lock poisoned");
        self.validate_device_reconnect_locked(&guard, desktop_id, &device_id)?;

        let desktop = guard.desktops.get_mut(desktop_id).ok_or((
            relay_error_codes::DESKTOP_OFFLINE,
            "desktop is offline".to_string(),
        ))?;

        if let Some(old) = desktop.connected_devices.insert(
            device_id.clone(),
            PeerConn {
                conn_id,
                tx: device_tx,
            },
        ) {
            let _ = old.tx.send(OutboundSignal::Close);
        }

        send_desktop_msg(
            &desktop.tx,
            &RelayToDesktop::DeviceConnected {
                device_id,
                device_ephemeral_key,
            },
        );
        Ok(())
    }

    /// Desktop approves a pending pairing request.
    pub fn approve_pair(
        &self,
        desktop_id: &str,
        conn_id: u64,
        device_id: String,
        desktop_ephemeral_key: String,
    ) {
        let mut guard = self.inner.lock().expect("relay state lock poisoned");
        let Some(desktop) = guard.desktops.get_mut(desktop_id) else {
            return;
        };
        if desktop.conn_id != conn_id {
            return;
        }
        let Some(pending) = desktop.pending_pair_devices.remove(&device_id) else {
            return;
        };

        desktop.authorized_devices.insert(device_id.clone());
        let tx = pending.tx.clone();
        if let Some(old) = desktop.connected_devices.insert(device_id.clone(), pending) {
            let _ = old.tx.send(OutboundSignal::Close);
        }

        send_device_msg(
            &tx,
            &RelayToDevice::Paired {
                desktop_id: desktop_id.to_string(),
                device_id,
                desktop_ephemeral_key,
            },
        );
    }

    /// Desktop rejects a pending pairing request.
    pub fn reject_pair(&self, desktop_id: &str, conn_id: u64, device_id: &str, reason: String) {
        let mut guard = self.inner.lock().expect("relay state lock poisoned");
        let Some(desktop) = guard.desktops.get_mut(desktop_id) else {
            return;
        };
        if desktop.conn_id != conn_id {
            return;
        }
        if let Some(pending) = desktop.pending_pair_devices.remove(device_id) {
            send_device_msg(
                &pending.tx,
                &RelayToDevice::Error {
                    code: relay_error_codes::PAIR_REJECTED.to_string(),
                    message: reason,
                },
            );
            let _ = pending.tx.send(OutboundSignal::Close);
        }
    }

    /// Desktop sends its ephemeral key for a reconnected device.
    pub fn session_ready(
        &self,
        desktop_id: &str,
        conn_id: u64,
        device_id: String,
        desktop_ephemeral_key: String,
    ) {
        let guard = self.inner.lock().expect("relay state lock poisoned");
        let Some(desktop) = guard.desktops.get(desktop_id) else {
            return;
        };
        if desktop.conn_id != conn_id {
            return;
        }
        if let Some(dev) = desktop.connected_devices.get(&device_id) {
            send_device_msg(
                &dev.tx,
                &RelayToDevice::Ready {
                    desktop_id: desktop_id.to_string(),
                    device_id,
                    desktop_ephemeral_key,
                },
            );
        }
    }

    /// Replaces the authorized device set for a desktop and disconnects any
    /// live device no longer authorized.
    pub fn sync_authorized_devices(&self, desktop_id: &str, conn_id: u64, device_ids: Vec<String>) {
        let mut guard = self.inner.lock().expect("relay state lock poisoned");
        let Some(desktop) = guard.desktops.get_mut(desktop_id) else {
            return;
        };
        if desktop.conn_id != conn_id {
            return;
        }
        let next: HashSet<String> = device_ids.into_iter().collect();
        let revoked_ids: Vec<String> = desktop
            .connected_devices
            .keys()
            .filter(|id| !next.contains(*id))
            .cloned()
            .collect();
        desktop.authorized_devices = next.clone();
        guard
            .push_subs
            .retain(|(d, dev), _| d != desktop_id || next.contains(dev));
        let Some(desktop) = guard.desktops.get_mut(desktop_id) else {
            return;
        };
        for id in revoked_ids {
            if let Some(dev) = desktop.connected_devices.remove(&id) {
                send_device_msg(
                    &dev.tx,
                    &RelayToDevice::Revoked {
                        reason: "device removed from authorized list".to_string(),
                    },
                );
                let _ = dev.tx.send(OutboundSignal::Close);
            }
        }
    }

    /// Revokes a single device and immediately terminates its active connection.
    pub fn revoke_device(&self, desktop_id: &str, conn_id: u64, device_id: &str) {
        let mut guard = self.inner.lock().expect("relay state lock poisoned");
        let Some(desktop) = guard.desktops.get_mut(desktop_id) else {
            return;
        };
        if desktop.conn_id != conn_id {
            return;
        }
        desktop.authorized_devices.remove(device_id);
        guard
            .push_subs
            .remove(&(desktop_id.to_string(), device_id.to_string()));
        let Some(desktop) = guard.desktops.get_mut(desktop_id) else {
            return;
        };

        if let Some(dev) = desktop.connected_devices.remove(device_id) {
            send_device_msg(
                &dev.tx,
                &RelayToDevice::Revoked {
                    reason: "revoked by desktop".to_string(),
                },
            );
            let _ = dev.tx.send(OutboundSignal::Close);
        }
        if let Some(pending) = desktop.pending_pair_devices.remove(device_id) {
            send_device_msg(
                &pending.tx,
                &RelayToDevice::Revoked {
                    reason: "revoked by desktop".to_string(),
                },
            );
            let _ = pending.tx.send(OutboundSignal::Close);
        }
    }

    /// Removes a disconnected device connection and notifies the desktop if it
    /// was an active session.
    pub fn unregister_device(&self, desktop_id: &str, device_id: &str, conn_id: u64) {
        let mut guard = self.inner.lock().expect("relay state lock poisoned");
        let Some(desktop) = guard.desktops.get_mut(desktop_id) else {
            return;
        };

        let removed_pending = desktop
            .pending_pair_devices
            .get(device_id)
            .is_some_and(|d| d.conn_id == conn_id);
        if removed_pending {
            desktop.pending_pair_devices.remove(device_id);
        }

        let removed_connected = desktop
            .connected_devices
            .get(device_id)
            .is_some_and(|d| d.conn_id == conn_id);
        if removed_connected {
            desktop.connected_devices.remove(device_id);
            send_desktop_msg(
                &desktop.tx,
                &RelayToDesktop::DeviceDisconnected {
                    device_id: device_id.to_string(),
                },
            );
        }
    }

    /// Stores the Web Push subscription of an authorized, connected device.
    pub fn register_push(
        &self,
        desktop_id: &str,
        device_id: &str,
        conn_id: u64,
        sub: PushSubscription,
    ) -> Result<(), (&'static str, String)> {
        let mut guard = self.inner.lock().expect("relay state lock poisoned");
        let desktop = guard.desktops.get(desktop_id).ok_or((
            relay_error_codes::DESKTOP_OFFLINE,
            "desktop is offline".to_string(),
        ))?;
        let live = desktop
            .connected_devices
            .get(device_id)
            .is_some_and(|d| d.conn_id == conn_id);
        if !live || !desktop.authorized_devices.contains(device_id) {
            return Err((
                relay_error_codes::UNAUTHORIZED,
                "device is not authorized".to_string(),
            ));
        }
        let key = (desktop_id.to_string(), device_id.to_string());
        if !guard.push_subs.contains_key(&key) && guard.push_subs.len() >= MAX_PUSH_SUBSCRIPTIONS {
            return Err((
                relay_error_codes::RATE_LIMITED,
                "too many push subscriptions".to_string(),
            ));
        }
        guard.push_subs.insert(key, sub);
        Ok(())
    }

    /// Removes a device's Web Push subscription.
    pub fn unregister_push(&self, desktop_id: &str, device_id: &str) {
        let mut guard = self.inner.lock().expect("relay state lock poisoned");
        guard
            .push_subs
            .remove(&(desktop_id.to_string(), device_id.to_string()));
        guard.push_limiter.forget(desktop_id, device_id);
    }

    /// Drops a subscription the push service reported as gone (only if it is
    /// still the same endpoint, so a fresh re-subscription is not lost).
    pub fn drop_push_if_endpoint(&self, desktop_id: &str, device_id: &str, endpoint: &str) {
        let mut guard = self.inner.lock().expect("relay state lock poisoned");
        let key = (desktop_id.to_string(), device_id.to_string());
        if guard
            .push_subs
            .get(&key)
            .is_some_and(|s| s.endpoint == endpoint)
        {
            guard.push_subs.remove(&key);
        }
    }

    /// Validates a desktop's `NotifyPush` request and returns the
    /// subscriptions to hit now (devices without a subscription or inside the
    /// per-device rate-limit window are silently skipped).
    pub fn prepare_notify_push(
        &self,
        desktop_id: &str,
        conn_id: u64,
        device_ids: &[String],
    ) -> Result<Vec<(String, PushSubscription)>, (&'static str, String)> {
        if device_ids.len() > MAX_NOTIFY_DEVICES {
            return Err((
                relay_error_codes::INVALID_MESSAGE,
                "too many device_ids".to_string(),
            ));
        }
        let mut guard = self.inner.lock().expect("relay state lock poisoned");
        let desktop = guard
            .desktops
            .get(desktop_id)
            .filter(|d| d.conn_id == conn_id)
            .ok_or((
                relay_error_codes::DESKTOP_OFFLINE,
                "desktop is offline".to_string(),
            ))?;
        if let Some(bad) = device_ids
            .iter()
            .find(|id| !desktop.authorized_devices.contains(*id))
        {
            let _ = bad;
            return Err((
                relay_error_codes::UNAUTHORIZED,
                "device is not authorized for this desktop".to_string(),
            ));
        }
        let now = std::time::Instant::now();
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for id in device_ids {
            if !seen.insert(id.as_str()) {
                continue;
            }
            let Some(sub) = guard
                .push_subs
                .get(&(desktop_id.to_string(), id.clone()))
                .cloned()
            else {
                continue;
            };
            if guard.push_limiter.allow(desktop_id, id, now) {
                out.push((id.clone(), sub));
            }
        }
        Ok(out)
    }

    /// Number of stored push subscriptions (diagnostics/tests).
    pub fn push_subscription_count(&self) -> usize {
        self.inner
            .lock()
            .expect("relay state lock poisoned")
            .push_subs
            .len()
    }

    /// Routes an opaque encrypted envelope from desktop to a connected device.
    pub fn route_desktop_to_device(
        &self,
        desktop_id: &str,
        conn_id: u64,
        envelope: RelayEnvelope,
    ) -> Result<(), (&'static str, String)> {
        if envelope.from != desktop_id {
            return Err((
                relay_error_codes::INVALID_MESSAGE,
                "envelope sender does not match authenticated desktop".to_string(),
            ));
        }

        let device_tx = {
            let guard = self.inner.lock().expect("relay state lock poisoned");
            let Some(desktop) = guard.desktops.get(desktop_id) else {
                return Err((
                    relay_error_codes::DESKTOP_OFFLINE,
                    "desktop is not registered".to_string(),
                ));
            };
            if desktop.conn_id != conn_id {
                return Err((
                    relay_error_codes::DESKTOP_OFFLINE,
                    "stale desktop connection".to_string(),
                ));
            }
            if !desktop.authorized_devices.contains(&envelope.to) {
                return Err((
                    relay_error_codes::UNAUTHORIZED,
                    "target device is not authorized".to_string(),
                ));
            }
            let Some(dev) = desktop.connected_devices.get(&envelope.to) else {
                return Err((
                    relay_error_codes::PEER_NOT_CONNECTED,
                    "target device is not connected".to_string(),
                ));
            };
            dev.tx.clone()
        };

        let wire = RelayToDevice::Envelope(envelope);
        if let Ok(json) = serde_json::to_string(&wire) {
            if let Some(tap) = &self.raw_frame_tap {
                tap(&json);
            }
            let _ = device_tx.send(OutboundSignal::Text(json));
        }
        Ok(())
    }

    /// Routes an opaque encrypted envelope from a connected device to its desktop.
    pub fn route_device_to_desktop(
        &self,
        desktop_id: &str,
        device_id: &str,
        conn_id: u64,
        envelope: RelayEnvelope,
    ) -> Result<(), (&'static str, String)> {
        if envelope.from != device_id || envelope.to != desktop_id {
            return Err((
                relay_error_codes::INVALID_MESSAGE,
                "envelope sender/recipient mismatch".to_string(),
            ));
        }

        let desktop_tx = {
            let guard = self.inner.lock().expect("relay state lock poisoned");
            let Some(desktop) = guard.desktops.get(desktop_id) else {
                return Err((
                    relay_error_codes::DESKTOP_OFFLINE,
                    "desktop is offline".to_string(),
                ));
            };
            if !desktop.authorized_devices.contains(device_id) {
                return Err((
                    relay_error_codes::UNAUTHORIZED,
                    "device is not authorized".to_string(),
                ));
            }
            let is_active = desktop
                .connected_devices
                .get(device_id)
                .is_some_and(|d| d.conn_id == conn_id);
            if !is_active {
                return Err((
                    relay_error_codes::UNAUTHORIZED,
                    "device session is not active".to_string(),
                ));
            }
            desktop.tx.clone()
        };

        let wire = RelayToDesktop::Envelope(envelope);
        if let Ok(json) = serde_json::to_string(&wire) {
            if let Some(tap) = &self.raw_frame_tap {
                tap(&json);
            }
            let _ = desktop_tx.send(OutboundSignal::Text(json));
        }
        Ok(())
    }
}

fn send_desktop_msg(tx: &mpsc::UnboundedSender<OutboundSignal>, msg: &RelayToDesktop) {
    if let Ok(json) = serde_json::to_string(msg) {
        let _ = tx.send(OutboundSignal::Text(json));
    }
}

fn send_device_msg(tx: &mpsc::UnboundedSender<OutboundSignal>, msg: &RelayToDevice) {
    if let Ok(json) = serde_json::to_string(msg) {
        let _ = tx.send(OutboundSignal::Text(json));
    }
}

fn generate_pairing_code() -> String {
    let mut random = [0u8; PAIR_CODE_LEN];
    OsRng.fill_bytes(&mut random);
    let mut raw = String::with_capacity(PAIR_CODE_LEN + 1);
    for (idx, b) in random.iter().enumerate() {
        if idx == 4 {
            raw.push('-');
        }
        let ch = PAIR_CODE_ALPHABET[(*b as usize) % PAIR_CODE_ALPHABET.len()] as char;
        raw.push(ch);
    }
    raw
}

fn normalize_code(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_code_format_and_normalization() {
        let code = generate_pairing_code();
        assert_eq!(code.len(), 9);
        assert_eq!(code.as_bytes()[4], b'-');
        let norm = normalize_code(&format!("  {}  ", code.to_lowercase()));
        assert_eq!(norm.len(), 8);
        assert!(norm.bytes().all(|b| PAIR_CODE_ALPHABET.contains(&b)));
    }
}
