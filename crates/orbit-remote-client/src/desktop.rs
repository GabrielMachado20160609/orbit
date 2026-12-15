//! Desktop-side Orbit Remote client handle.
//!
//! Connects outbound to the Orbit Relay (`/ws/desktop`), proves possession of
//! its static X25519 identity, manages single-use pairing offers, maintains
//! per-device E2EE sessions, and exposes an ergonomic async API for the Orbit
//! desktop application.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures_util::{SinkExt, StreamExt};
use orbit_core::remote::RemoteMessage;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message as WsMessage;

use zeroize::Zeroizing;

use crate::crypto::{
    decode_key_b64, derive_identity_id, encode_key_b64, generate_pairing_secret,
    normalize_pair_code, verify_pairing_proof, DesktopIdentity, E2eeSession, EphemeralKeypair,
    PeerRole,
};
use crate::wire::{
    append_pairing_secret, parse_pairing_url, to_ws_endpoint, DesktopToRelay, PushReason,
    RelayEnvelope, RelayToDesktop,
};
use crate::ClientError;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Metadata for a paired mobile device.
///
/// Designed to be persisted on disk by the Orbit desktop application via `serde`
/// and passed back into [`DesktopHandle::connect`] on restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedDevice {
    pub device_id: String,
    pub public_key_b64: String,
    pub name: String,
    pub paired_at: DateTime<Utc>,
}

/// Single-use pairing offer returned by [`DesktopHandle::request_pairing`].
///
/// `pairing_url` already carries the desktop-local pairing secret in its
/// fragment (`&ps=...`): show it only as a QR code on the desktop screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingOffer {
    pub code: String,
    pub pairing_url: String,
    pub expires_at: DateTime<Utc>,
}

/// Asynchronous events emitted by [`DesktopHandle`] to the desktop application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopEvent {
    /// A new mobile device completed pairing and was added to the authorized list.
    DevicePaired(PairedDevice),
    /// An authorized mobile device established an encrypted session.
    DeviceConnected { device_id: String },
    /// A previously connected mobile device disconnected.
    DeviceDisconnected { device_id: String },
    /// An authenticated, decrypted application message arrived from a device.
    MessageReceived {
        device_id: String,
        message: RemoteMessage,
    },
    /// Non-fatal relay or cryptographic error notification.
    Error(String),
    /// The outbound WebSocket connection to the relay closed.
    Disconnected,
}

enum DesktopCommand {
    RequestPairing {
        reply: oneshot::Sender<Result<PairingOffer, ClientError>>,
    },
    CancelPairing {
        code: String,
    },
    Send {
        device_id: String,
        message: RemoteMessage,
        reply: oneshot::Sender<Result<(), ClientError>>,
    },
    RevokeDevice {
        device_id: String,
        reply: oneshot::Sender<Result<(), ClientError>>,
    },
    ListPairedDevices {
        reply: oneshot::Sender<Vec<PairedDevice>>,
    },
    NotifyPush {
        device_ids: Vec<String>,
        reason: PushReason,
        reply: oneshot::Sender<Result<(), ClientError>>,
    },
    Close {
        reply: oneshot::Sender<Result<(), ClientError>>,
    },
}

/// Handle to an active outbound desktop connection to an Orbit Relay.
#[derive(Clone)]
pub struct DesktopHandle {
    desktop_id: String,
    cmd_tx: mpsc::UnboundedSender<DesktopCommand>,
}

impl DesktopHandle {
    /// Connects to the relay at `relay_url` (`http(s)://` or `ws(s)://`),
    /// authenticates using `identity`, registers the persisted `paired_devices`,
    /// and returns `(DesktopHandle, event_receiver)`.
    pub async fn connect(
        relay_url: impl AsRef<str>,
        identity: DesktopIdentity,
        paired_devices: Vec<PairedDevice>,
    ) -> Result<(Self, mpsc::UnboundedReceiver<DesktopEvent>), ClientError> {
        let ws_url = to_ws_endpoint(relay_url.as_ref(), "/ws/desktop")?;
        let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await?;

        let authorized_ids: Vec<String> =
            paired_devices.iter().map(|d| d.device_id.clone()).collect();

        send_desktop_msg(
            &mut ws,
            &DesktopToRelay::Register {
                public_key: identity.public_key_b64(),
                authorized_devices: authorized_ids,
            },
        )
        .await?;

        // Step 1: wait for Challenge.
        let (relay_eph_b64, nonce_b64) = match recv_desktop_msg(&mut ws, HANDSHAKE_TIMEOUT).await? {
            RelayToDesktop::Challenge {
                relay_ephemeral_key,
                nonce,
            } => (relay_ephemeral_key, nonce),
            RelayToDesktop::Error { code, message } => {
                return Err(ClientError::RelayError { code, message });
            }
            other => {
                return Err(ClientError::UnexpectedMessage(format!(
                    "expected Challenge, got {other:?}"
                )));
            }
        };

        let relay_eph_pub = decode_key_b64(&relay_eph_b64)?;
        let nonce = decode_key_b64(&nonce_b64)?;
        let proof = identity.prove_relay_challenge(&relay_eph_pub, &nonce, PeerRole::Desktop)?;

        send_desktop_msg(
            &mut ws,
            &DesktopToRelay::AuthProof {
                proof: encode_key_b64(&proof),
            },
        )
        .await?;

        // Step 2: wait for Registered.
        match recv_desktop_msg(&mut ws, HANDSHAKE_TIMEOUT).await? {
            RelayToDesktop::Registered { desktop_id } => {
                if desktop_id != identity.id() {
                    return Err(ClientError::UnexpectedMessage(format!(
                        "relay returned mismatched desktop_id {desktop_id}"
                    )));
                }
            }
            RelayToDesktop::Error { code, message } => {
                return Err(ClientError::RelayError { code, message });
            }
            other => {
                return Err(ClientError::UnexpectedMessage(format!(
                    "expected Registered, got {other:?}"
                )));
            }
        }

        let desktop_id = identity.id().to_string();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (event_tx, event_rx) = mpsc::unbounded_channel();

        let paired_map: HashMap<String, PairedDevice> = paired_devices
            .into_iter()
            .map(|d| (d.device_id.clone(), d))
            .collect();

        tokio::spawn(desktop_loop(ws, identity, paired_map, cmd_rx, event_tx));

        Ok((Self { desktop_id, cmd_tx }, event_rx))
    }

    /// Returns this desktop's derived public identifier.
    pub fn desktop_id(&self) -> &str {
        &self.desktop_id
    }

    /// Requests a fresh single-use pairing code and QR URL from the relay.
    pub async fn request_pairing(&self) -> Result<PairingOffer, ClientError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(DesktopCommand::RequestPairing { reply })
            .map_err(|_| ClientError::Closed)?;
        rx.await.map_err(|_| ClientError::Closed)?
    }

    /// Forgets the local secret of a pending pairing offer so any later
    /// `PairRequest` for `code` is rejected (the relay code itself simply expires).
    pub fn cancel_pairing(&self, code: &str) {
        let _ = self.cmd_tx.send(DesktopCommand::CancelPairing {
            code: code.to_string(),
        });
    }

    /// Encrypts and sends a [`RemoteMessage`] to a connected mobile device.
    pub async fn send(&self, device_id: &str, message: RemoteMessage) -> Result<(), ClientError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(DesktopCommand::Send {
                device_id: device_id.to_string(),
                message,
                reply,
            })
            .map_err(|_| ClientError::Closed)?;
        rx.await.map_err(|_| ClientError::Closed)?
    }

    /// Revokes a paired device: removes it from the authorized list, drops its
    /// E2EE session, and instructs the relay to sever any active connection.
    pub async fn revoke_device(&self, device_id: &str) -> Result<(), ClientError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(DesktopCommand::RevokeDevice {
                device_id: device_id.to_string(),
                reply,
            })
            .map_err(|_| ClientError::Closed)?;
        rx.await.map_err(|_| ClientError::Closed)?
    }

    /// Asks the relay to send a content-free Web Push wake-up to `device_ids`.
    /// Resolves once the request was written to the relay; the relay applies
    /// its own per-device rate limit and silently skips devices without a
    /// push subscription.
    pub async fn notify_push(
        &self,
        device_ids: Vec<String>,
        reason: PushReason,
    ) -> Result<(), ClientError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(DesktopCommand::NotifyPush {
                device_ids,
                reason,
                reply,
            })
            .map_err(|_| ClientError::Closed)?;
        rx.await.map_err(|_| ClientError::Closed)?
    }

    /// Returns a snapshot of the currently authorized paired devices suitable
    /// for persisting to disk via `serde`.
    pub async fn paired_devices(&self) -> Vec<PairedDevice> {
        let (reply, rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(DesktopCommand::ListPairedDevices { reply })
            .is_err()
        {
            return Vec::new();
        }
        rx.await.unwrap_or_default()
    }

    /// Gracefully closes the outbound relay connection.
    pub async fn close(&self) -> Result<(), ClientError> {
        let (reply, rx) = oneshot::channel();
        self.cmd_tx
            .send(DesktopCommand::Close { reply })
            .map_err(|_| ClientError::Closed)?;
        rx.await.map_err(|_| ClientError::Closed)?
    }
}

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn send_desktop_msg(ws: &mut WsStream, msg: &DesktopToRelay) -> Result<(), ClientError> {
    let text = serde_json::to_string(msg)?;
    ws.send(WsMessage::Text(text.into())).await?;
    Ok(())
}

async fn recv_desktop_msg(
    ws: &mut WsStream,
    timeout: Duration,
) -> Result<RelayToDesktop, ClientError> {
    tokio::time::timeout(timeout, async {
        while let Some(frame) = ws.next().await {
            match frame? {
                WsMessage::Text(txt) => {
                    let parsed: RelayToDesktop = serde_json::from_str(&txt)?;
                    return Ok(parsed);
                }
                WsMessage::Ping(payload) => {
                    let _ = ws.send(WsMessage::Pong(payload)).await;
                }
                WsMessage::Pong(_) => {}
                WsMessage::Close(_) => return Err(ClientError::Closed),
                WsMessage::Binary(_) | WsMessage::Frame(_) => {
                    return Err(ClientError::UnexpectedMessage(
                        "unexpected binary frame from relay".to_string(),
                    ));
                }
            }
        }
        Err(ClientError::Closed)
    })
    .await
    .map_err(|_| ClientError::Timeout)?
}

async fn desktop_loop(
    mut ws: WsStream,
    identity: DesktopIdentity,
    mut paired_devices: HashMap<String, PairedDevice>,
    mut cmd_rx: mpsc::UnboundedReceiver<DesktopCommand>,
    event_tx: mpsc::UnboundedSender<DesktopEvent>,
) {
    let mut sessions: HashMap<String, E2eeSession> = HashMap::new();
    // Requests awaiting `PairingCreated`, each with its locally generated secret.
    let mut pending_pairings: VecDeque<(PairingReply, Zeroizing<[u8; 32]>)> = VecDeque::new();
    // Live offers keyed by normalized code. Secrets never leave this process
    // except inside the QR URL fragment shown to the user.
    let mut offers: HashMap<String, LocalOffer> = HashMap::new();
    let mut offer_expiry = tokio::time::interval(Duration::from_secs(1));

    loop {
        tokio::select! {
            _ = offer_expiry.tick() => prune_expired_offers(&mut offers),
            cmd = cmd_rx.recv() => {
                let Some(cmd) = cmd else {
                    let _ = ws.close(None).await;
                    break;
                };
                match cmd {
                    DesktopCommand::RequestPairing { reply } => {
                        match send_desktop_msg(&mut ws, &DesktopToRelay::RequestPairing).await {
                            Ok(()) => pending_pairings.push_back((reply, generate_pairing_secret())),
                            Err(err) => {
                                let _ = reply.send(Err(err));
                                break;
                            }
                        }
                    }
                    DesktopCommand::CancelPairing { code } => {
                        offers.remove(&normalize_pair_code(&code));
                    }
                    DesktopCommand::Send { device_id, message, reply } => {
                        let result = match sessions.get_mut(&device_id) {
                            Some(session) => match session.encrypt_message(&message) {
                                Ok(ciphertext) => {
                                    let env = RelayEnvelope {
                                        from: identity.id().to_string(),
                                        to: device_id,
                                        ciphertext,
                                    };
                                    send_desktop_msg(&mut ws, &DesktopToRelay::Envelope(env)).await
                                }
                                Err(e) => Err(ClientError::Crypto(e)),
                            },
                            None => Err(ClientError::DeviceNotConnected(device_id)),
                        };
                        let _ = reply.send(result);
                    }
                    DesktopCommand::RevokeDevice { device_id, reply } => {
                        paired_devices.remove(&device_id);
                        sessions.remove(&device_id);
                        let res = send_desktop_msg(&mut ws, &DesktopToRelay::RevokeDevice { device_id }).await;
                        let _ = reply.send(res);
                    }
                    DesktopCommand::ListPairedDevices { reply } => {
                        let mut list: Vec<PairedDevice> = paired_devices.values().cloned().collect();
                        list.sort_by(|a, b| a.paired_at.cmp(&b.paired_at).then_with(|| a.device_id.cmp(&b.device_id)));
                        let _ = reply.send(list);
                    }
                    DesktopCommand::NotifyPush { device_ids, reason, reply } => {
                        let res = send_desktop_msg(
                            &mut ws,
                            &DesktopToRelay::NotifyPush { device_ids, reason },
                        ).await;
                        let _ = reply.send(res);
                    }
                    DesktopCommand::Close { reply } => {
                        let res = ws.close(None).await.map_err(ClientError::from);
                        let _ = reply.send(res);
                        break;
                    }
                }
            }
            ws_item = ws.next() => {
                match ws_item {
                    Some(Ok(WsMessage::Text(txt))) => {
                        let msg: RelayToDesktop = match serde_json::from_str(&txt) {
                            Ok(m) => m,
                            Err(e) => {
                                let _ = event_tx.send(DesktopEvent::Error(format!("invalid relay frame: {e}")));
                                continue;
                            }
                        };
                        match msg {
                            RelayToDesktop::PairingCreated { code, pairing_url, expires_at } => {
                                let Some((tx, secret)) = pending_pairings.pop_front() else {
                                    continue;
                                };
                                prune_expired_offers(&mut offers);
                                // Validate the QR URL embeds our exact static public key
                                // and was not pre-seeded with a relay-chosen secret.
                                let res = match parse_pairing_url(&pairing_url) {
                                    Ok(parsed) if parsed.pairing_secret_b64.is_some() => {
                                        Err(ClientError::UnexpectedMessage(
                                            "relay returned pairing URL that already carries a pairing secret".to_string(),
                                        ))
                                    }
                                    Ok(parsed) if parsed.desktop_public_key_b64 == identity.public_key_b64()
                                        && normalize_pair_code(&parsed.code) == normalize_pair_code(&code) =>
                                    {
                                        let url = append_pairing_secret(&pairing_url, &encode_key_b64(&secret));
                                        offers.insert(normalize_pair_code(&code), LocalOffer { secret, expires_at });
                                        Ok(PairingOffer { code, pairing_url: url, expires_at })
                                    }
                                    Ok(_) => Err(ClientError::UnexpectedMessage(
                                        "relay returned pairing URL with mismatched desktop public key or code".to_string(),
                                    )),
                                    Err(e) => Err(ClientError::Url(e)),
                                };
                                let _ = tx.send(res);
                            }
                            RelayToDesktop::PairRequest {
                                device_id,
                                device_public_key,
                                device_ephemeral_key,
                                device_name,
                                code,
                                pairing_proof,
                            } => {
                                let verified = verify_local_offer(
                                    &mut offers,
                                    &identity,
                                    &code,
                                    &device_public_key,
                                    &device_ephemeral_key,
                                    &pairing_proof,
                                );
                                match verified.and_then(|()| handle_pair_request(
                                    &identity,
                                    &device_id,
                                    &device_public_key,
                                    &device_ephemeral_key,
                                    device_name,
                                )) {
                                    Ok((paired, session, desktop_eph_b64)) => {
                                        paired_devices.insert(device_id.clone(), paired.clone());
                                        sessions.insert(device_id.clone(), session);
                                        if send_desktop_msg(
                                            &mut ws,
                                            &DesktopToRelay::PairApprove {
                                                device_id: device_id.clone(),
                                                desktop_ephemeral_key: desktop_eph_b64,
                                            },
                                        ).await.is_err() {
                                            break;
                                        }
                                        let _ = event_tx.send(DesktopEvent::DevicePaired(paired));
                                        let _ = event_tx.send(DesktopEvent::DeviceConnected { device_id });
                                    }
                                    Err(reason) => {
                                        let _ = send_desktop_msg(
                                            &mut ws,
                                            &DesktopToRelay::PairReject {
                                                device_id,
                                                reason: reason.clone(),
                                            },
                                        ).await;
                                        let _ = event_tx.send(DesktopEvent::Error(reason));
                                    }
                                }
                            }
                            RelayToDesktop::DeviceConnected { device_id, device_ephemeral_key } => {
                                let Some(paired) = paired_devices.get(&device_id) else {
                                    let _ = send_desktop_msg(
                                        &mut ws,
                                        &DesktopToRelay::RevokeDevice { device_id },
                                    ).await;
                                    continue;
                                };
                                match establish_desktop_session(
                                    &identity,
                                    &paired.public_key_b64,
                                    &device_ephemeral_key,
                                ) {
                                    Ok((session, desktop_eph_b64)) => {
                                        sessions.insert(device_id.clone(), session);
                                        if send_desktop_msg(
                                            &mut ws,
                                            &DesktopToRelay::SessionReady {
                                                device_id: device_id.clone(),
                                                desktop_ephemeral_key: desktop_eph_b64,
                                            },
                                        ).await.is_err() {
                                            break;
                                        }
                                        let _ = event_tx.send(DesktopEvent::DeviceConnected { device_id });
                                    }
                                    Err(err) => {
                                        let _ = event_tx.send(DesktopEvent::Error(err));
                                    }
                                }
                            }
                            RelayToDesktop::DeviceDisconnected { device_id } => {
                                sessions.remove(&device_id);
                                let _ = event_tx.send(DesktopEvent::DeviceDisconnected { device_id });
                            }
                            RelayToDesktop::Envelope(env) => {
                                match sessions.get_mut(&env.from) {
                                    Some(session) => match session.decrypt_message(&env.ciphertext) {
                                        Ok(message) => {
                                            let _ = event_tx.send(DesktopEvent::MessageReceived {
                                                device_id: env.from,
                                                message,
                                            });
                                        }
                                        Err(e) => {
                                            let _ = event_tx.send(DesktopEvent::Error(format!(
                                                "failed to decrypt envelope from {}: {e}",
                                                env.from
                                            )));
                                        }
                                    },
                                    None => {
                                        let _ = event_tx.send(DesktopEvent::Error(format!(
                                            "received envelope from unknown/disconnected device {}",
                                            env.from
                                        )));
                                    }
                                }
                            }
                            RelayToDesktop::Error { code, message } => {
                                if let Some((tx, _secret)) = pending_pairings.pop_front() {
                                    let _ = tx.send(Err(ClientError::RelayError {
                                        code: code.clone(),
                                        message: message.clone(),
                                    }));
                                }
                                let _ = event_tx.send(DesktopEvent::Error(format!("{code}: {message}")));
                            }
                            RelayToDesktop::Challenge { .. }
                            | RelayToDesktop::Registered { .. }
                            | RelayToDesktop::NotifyPushResult { .. } => {}
                        }
                    }
                    Some(Ok(WsMessage::Ping(payload))) => {
                        if ws.send(WsMessage::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Pong(_))) => {}
                    Some(Ok(WsMessage::Close(_))) | None => break,
                    Some(Ok(WsMessage::Binary(_))) | Some(Ok(WsMessage::Frame(_))) => {}
                    Some(Err(e)) => {
                        let _ = event_tx.send(DesktopEvent::Error(format!("websocket error: {e}")));
                        break;
                    }
                }
            }
        }
    }

    offers.clear();
    while let Some((tx, _secret)) = pending_pairings.pop_front() {
        let _ = tx.send(Err(ClientError::Closed));
    }
    let _ = event_tx.send(DesktopEvent::Disconnected);
}

type PairingReply = oneshot::Sender<Result<PairingOffer, ClientError>>;

/// A pairing offer issued by this desktop, holding the local secret.
struct LocalOffer {
    secret: Zeroizing<[u8; 32]>,
    expires_at: DateTime<Utc>,
}

fn prune_expired_offers(offers: &mut HashMap<String, LocalOffer>) {
    let now = Utc::now();
    offers.retain(|_, offer| offer.expires_at > now);
}

/// Verifies that a relay-forwarded `PairRequest` matches a pending offer of
/// this desktop and carries a valid `pairing_proof`. The offer (and its secret)
/// is consumed on every attempt, successful or not.
fn verify_local_offer(
    offers: &mut HashMap<String, LocalOffer>,
    identity: &DesktopIdentity,
    code: &str,
    device_public_key_b64: &str,
    device_ephemeral_key_b64: &str,
    pairing_proof_b64: &str,
) -> Result<(), String> {
    prune_expired_offers(offers);
    let offer = offers.remove(&normalize_pair_code(code)).ok_or_else(|| {
        "pairing code does not match any pending offer of this desktop".to_string()
    })?;
    if offer.expires_at <= Utc::now() {
        return Err("pairing offer expired".to_string());
    }
    let device_pub = decode_key_b64(device_public_key_b64)
        .map_err(|e| format!("invalid device public key: {e}"))?;
    let device_eph = decode_key_b64(device_ephemeral_key_b64)
        .map_err(|e| format!("invalid device ephemeral key: {e}"))?;
    let proof = decode_key_b64(pairing_proof_b64)
        .map_err(|_| "missing or malformed pairing proof".to_string())?;
    verify_pairing_proof(
        &offer.secret,
        &identity.public_key_bytes(),
        &device_pub,
        &device_eph,
        code,
        &proof,
    )
    .map_err(|_| "invalid pairing proof (QR secret mismatch)".to_string())
}

fn handle_pair_request(
    identity: &DesktopIdentity,
    device_id: &str,
    device_public_key_b64: &str,
    device_ephemeral_key_b64: &str,
    device_name: String,
) -> Result<(PairedDevice, E2eeSession, String), String> {
    let device_pub = decode_key_b64(device_public_key_b64)
        .map_err(|e| format!("invalid device public key: {e}"))?;
    let derived_id = derive_identity_id(&device_pub);
    if derived_id != device_id {
        return Err(format!(
            "device_id mismatch: relay claimed {device_id}, derived {derived_id}"
        ));
    }

    let (session, desktop_eph_b64) =
        establish_desktop_session(identity, device_public_key_b64, device_ephemeral_key_b64)?;

    let paired = PairedDevice {
        device_id: derived_id,
        public_key_b64: encode_key_b64(&device_pub),
        name: if device_name.trim().is_empty() {
            "Mobile Device".to_string()
        } else {
            device_name
        },
        paired_at: Utc::now(),
    };
    Ok((paired, session, desktop_eph_b64))
}

fn establish_desktop_session(
    identity: &DesktopIdentity,
    device_public_key_b64: &str,
    device_ephemeral_key_b64: &str,
) -> Result<(E2eeSession, String), String> {
    let device_pub = decode_key_b64(device_public_key_b64)
        .map_err(|e| format!("invalid device public key: {e}"))?;
    let device_eph = decode_key_b64(device_ephemeral_key_b64)
        .map_err(|e| format!("invalid device ephemeral key: {e}"))?;

    let desktop_eph = EphemeralKeypair::generate();
    let session = E2eeSession::establish(
        PeerRole::Desktop,
        identity,
        &desktop_eph,
        &device_pub,
        &device_eph,
    )
    .map_err(|e| format!("E2EE session establishment failed: {e}"))?;

    Ok((session, desktop_eph.public_key_b64()))
}

#[cfg(test)]
mod tls_tests {
    use std::net::TcpListener;

    use tokio_tungstenite::tungstenite::error::UrlError;
    use tokio_tungstenite::tungstenite::Error as WsError;

    /// Um relay `wss://` precisa do TLS compilado. Sem ele, a conexao falhava antes de sair
    /// da maquina com "TLS support not compiled in". Aqui o servidor local aceita e fecha:
    /// o erro tem de vir do handshake TLS/rede, nunca da falta de suporte a TLS.
    #[tokio::test]
    async fn wss_relay_url_reaches_the_tls_handshake() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                drop(stream);
            }
        });

        let url = format!("wss://localhost:{port}/ws/desktop");
        let result = tokio_tungstenite::connect_async(&url).await;
        let _ = server.join();

        match result {
            Ok(_) => panic!("um servidor que fecha a conexao nao completa o handshake"),
            Err(WsError::Url(UrlError::TlsFeatureNotEnabled)) => {
                panic!("TLS nao compilado: relays wss:// nao funcionam")
            }
            Err(_) => {}
        }
    }
}
