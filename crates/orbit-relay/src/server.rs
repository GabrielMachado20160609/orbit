//! Axum HTTP + WebSocket router and connection handlers for Orbit Relay.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Request, State};
use axum::http::header::{HeaderValue, CACHE_CONTROL};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use futures_util::stream::SplitStream;
use futures_util::{SinkExt, StreamExt};
use orbit_core::remote::PROTOCOL_VERSION;
use orbit_remote_client::crypto::{
    decode_key_b64, derive_identity_id, encode_key_b64, random_nonce_32, verify_auth_proof,
    EphemeralKeypair, PeerRole,
};
use orbit_remote_client::wire::{
    relay_error_codes, DesktopToRelay, DeviceToRelay, RelayToDesktop, RelayToDevice,
};
use serde::Serialize;
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tower_http::services::{ServeDir, ServeFile};
use tracing::{debug, info, warn};

use crate::config::RelayConfig;
use crate::push::{self, PushOutcome};
use crate::rate_limit::TokenBucket;
use crate::state::{OutboundSignal, RawFrameTap, RelayState};

const AUTH_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    version: &'static str,
    protocol_version: u32,
}

/// Paths belonging to the mutable PWA shell that browsers (especially iOS Safari
/// standalone PWAs) must always revalidate so updates take effect immediately.
fn should_revalidate_static(path: &str) -> bool {
    if path == "/" || path == "/index.html" || path == "/sw.js" || path == "/manifest.webmanifest" {
        return true;
    }
    if path.starts_with("/vendor/") || path.starts_with("/fonts/") {
        return false;
    }
    path.ends_with(".js") || path.ends_with(".css") || path.ends_with(".html")
}

async fn pwa_cache_control(req: Request, next: Next) -> Response {
    let revalidate = should_revalidate_static(req.uri().path());
    let mut resp = next.run(req).await;
    if revalidate && !resp.headers().contains_key(CACHE_CONTROL) {
        resp.headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    }
    resp
}

/// Builds the Axum [`Router`] for the Orbit Relay.
pub fn build_router(state: Arc<RelayState>) -> Router {
    let web_dir = state.config.web_dir.clone();
    let index_file = web_dir.join("index.html");
    let static_service = ServeDir::new(web_dir).fallback(ServeFile::new(index_file));

    Router::new()
        .route("/healthz", get(healthz))
        .route("/api/version", get(crate::version::api_version))
        .route("/push/public-key", get(push_public_key))
        .route("/ws/desktop", get(ws_desktop_upgrade))
        .route("/ws/device", get(ws_device_upgrade))
        .fallback_service(static_service)
        .layer(middleware::from_fn(pwa_cache_control))
        .with_state(state)
}

/// Running relay server bound to a local TCP listener (useful for both the
/// production binary and ephemeral-port integration tests).
pub struct RelayServer {
    pub local_addr: std::net::SocketAddr,
    pub state: Arc<RelayState>,
    router: Router,
    listener: TcpListener,
}

impl RelayServer {
    /// Binds to `config.bind` (supports `127.0.0.1:0` for ephemeral test ports).
    ///
    /// When `config.public_url` is empty, it is filled automatically with
    /// `http://{local_addr}`.
    pub async fn bind(
        mut config: RelayConfig,
        raw_frame_tap: Option<RawFrameTap>,
    ) -> std::io::Result<Self> {
        let listener = TcpListener::bind(&config.bind).await?;
        let local_addr = listener.local_addr()?;
        if config.public_url.trim().is_empty() {
            config.public_url = format!("http://{local_addr}");
        }
        let state = RelayState::new(config, raw_frame_tap);
        let router = build_router(state.clone());
        Ok(Self {
            local_addr,
            state,
            router,
            listener,
        })
    }

    /// Serves requests until `shutdown` resolves.
    pub async fn serve_with_shutdown<F>(self, shutdown: F) -> std::io::Result<()>
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        info!(addr = %self.local_addr, "orbit-relay listening");
        axum::serve(self.listener, self.router)
            .with_graceful_shutdown(shutdown)
            .await
    }
}

async fn healthz() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
        protocol_version: PROTOCOL_VERSION,
    })
}

#[derive(Serialize)]
struct PushKeyResponse {
    public_key: String,
}

/// Public VAPID key the PWA passes to `pushManager.subscribe`.
async fn push_public_key(State(state): State<Arc<RelayState>>) -> impl IntoResponse {
    (
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        Json(PushKeyResponse {
            public_key: state.vapid.public_key_b64().to_string(),
        }),
    )
}

/// Sends the content-free pushes for a desktop `NotifyPush` and reports the
/// number accepted by push services back to the desktop.
fn spawn_notify_push(
    state: Arc<RelayState>,
    desktop_id: String,
    targets: Vec<(String, orbit_remote_client::wire::PushSubscription)>,
    reply: mpsc::UnboundedSender<OutboundSignal>,
) {
    tokio::spawn(async move {
        let now = chrono::Utc::now().timestamp();
        let sends = targets
            .iter()
            .map(|(_, sub)| push::send_push(&state.push_http, &state.vapid, &sub.endpoint, now));
        let outcomes = futures_util::future::join_all(sends).await;
        let mut delivered = 0u32;
        for ((device_id, sub), outcome) in targets.iter().zip(outcomes) {
            match outcome {
                PushOutcome::Delivered => delivered += 1,
                PushOutcome::Gone => {
                    state.drop_push_if_endpoint(&desktop_id, device_id, &sub.endpoint)
                }
                PushOutcome::Failed => {}
            }
        }
        if let Ok(txt) = serde_json::to_string(&RelayToDesktop::NotifyPushResult { delivered }) {
            let _ = reply.send(OutboundSignal::Text(txt));
        }
    });
}

async fn ws_desktop_upgrade(
    ws: WebSocketUpgrade,
    State(state): State<Arc<RelayState>>,
) -> impl IntoResponse {
    let max_frame = state.config.max_frame_bytes;
    ws.max_frame_size(max_frame)
        .max_message_size(max_frame)
        .on_upgrade(move |socket| handle_desktop_socket(socket, state))
}

async fn ws_device_upgrade(
    ws: WebSocketUpgrade,
    State(state): State<Arc<RelayState>>,
) -> impl IntoResponse {
    let max_frame = state.config.max_frame_bytes;
    ws.max_frame_size(max_frame)
        .max_message_size(max_frame)
        .on_upgrade(move |socket| handle_device_socket(socket, state))
}

async fn handle_desktop_socket(mut socket: WebSocket, state: Arc<RelayState>) {
    let max_frame = state.config.max_frame_bytes;

    // Step 1: Receive Register
    let (public_key_b64, authorized_devices) =
        match recv_text_timeout(&mut socket, AUTH_HANDSHAKE_TIMEOUT, max_frame).await {
            Ok(txt) => match serde_json::from_str::<DesktopToRelay>(&txt) {
                Ok(DesktopToRelay::Register {
                    public_key,
                    authorized_devices,
                }) => (public_key, authorized_devices),
                _ => {
                    send_desktop_err_and_close(
                        &mut socket,
                        relay_error_codes::INVALID_MESSAGE,
                        "expected register message",
                    )
                    .await;
                    return;
                }
            },
            Err(err_code) => {
                send_desktop_err_and_close(&mut socket, err_code, "handshake failed").await;
                return;
            }
        };

    let desktop_pub = match decode_key_b64(&public_key_b64) {
        Ok(pk) => pk,
        Err(e) => {
            send_desktop_err_and_close(
                &mut socket,
                relay_error_codes::INVALID_MESSAGE,
                &format!("invalid desktop public key: {e}"),
            )
            .await;
            return;
        }
    };
    let desktop_id = derive_identity_id(&desktop_pub);
    let canonical_pub_b64 = encode_key_b64(&desktop_pub);

    // Step 2: Challenge
    let relay_eph = EphemeralKeypair::generate();
    let nonce = random_nonce_32();
    let challenge = RelayToDesktop::Challenge {
        relay_ephemeral_key: relay_eph.public_key_b64(),
        nonce: encode_key_b64(&nonce),
    };
    if send_ws_json(&mut socket, &challenge).await.is_err() {
        return;
    }

    // Step 3: Verify AuthProof
    let proof_b64 = match recv_text_timeout(&mut socket, AUTH_HANDSHAKE_TIMEOUT, max_frame).await {
        Ok(txt) => match serde_json::from_str::<DesktopToRelay>(&txt) {
            Ok(DesktopToRelay::AuthProof { proof }) => proof,
            _ => {
                send_desktop_err_and_close(
                    &mut socket,
                    relay_error_codes::AUTH_FAILED,
                    "expected auth_proof",
                )
                .await;
                return;
            }
        },
        Err(err_code) => {
            send_desktop_err_and_close(&mut socket, err_code, "auth timeout or invalid frame")
                .await;
            return;
        }
    };

    let proof_bytes = match decode_key_b64(&proof_b64) {
        Ok(p) => p,
        Err(_) => {
            send_desktop_err_and_close(
                &mut socket,
                relay_error_codes::AUTH_FAILED,
                "malformed auth proof",
            )
            .await;
            return;
        }
    };

    if verify_auth_proof(
        relay_eph.secret_bytes(),
        &relay_eph.public_key_bytes(),
        &desktop_pub,
        &nonce,
        PeerRole::Desktop,
        &proof_bytes,
    )
    .is_err()
    {
        send_desktop_err_and_close(
            &mut socket,
            relay_error_codes::AUTH_FAILED,
            "invalid proof of possession",
        )
        .await;
        return;
    }

    // Step 4: Register live desktop
    let conn_id = state.next_conn_id();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<OutboundSignal>();
    state.register_desktop(
        desktop_id.clone(),
        canonical_pub_b64,
        authorized_devices,
        conn_id,
        out_tx.clone(),
    );

    if send_ws_json(
        &mut socket,
        &RelayToDesktop::Registered {
            desktop_id: desktop_id.clone(),
        },
    )
    .await
    .is_err()
    {
        state.unregister_desktop(&desktop_id, conn_id);
        return;
    }

    debug!(desktop_id = %desktop_id, conn_id, "desktop authenticated");

    let (mut ws_sink, mut ws_stream) = socket.split();
    let mut bucket = TokenBucket::new(state.config.rate_per_sec);
    let mut ping_interval = tokio::time::interval(state.config.ping_interval);
    ping_interval.tick().await;
    let mut last_activity = Instant::now();

    loop {
        let throttle = bucket.delay();
        tokio::select! {
            _ = ping_interval.tick() => {
                if last_activity.elapsed() > state.config.ping_timeout {
                    warn!(desktop_id = %desktop_id, "desktop ping timeout");
                    let _ = ws_sink.close().await;
                    break;
                }
                if ws_sink.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
            outbound = out_rx.recv() => {
                match outbound {
                    Some(OutboundSignal::Text(txt)) => {
                        if ws_sink.send(Message::Text(txt.into())).await.is_err() {
                            break;
                        }
                    }
                    Some(OutboundSignal::Close) | None => {
                        let _ = ws_sink.close().await;
                        break;
                    }
                }
            }
            incoming = next_within_rate(&mut ws_stream, throttle) => {
                match incoming {
                    Some(Ok(Message::Text(txt))) => {
                        last_activity = Instant::now();
                        if txt.len() > max_frame {
                            let _ = send_sink_json(&mut ws_sink, &RelayToDesktop::Error {
                                code: relay_error_codes::FRAME_TOO_LARGE.to_string(),
                                message: "frame exceeds maximum allowed size".to_string(),
                            }).await;
                            let _ = ws_sink.close().await;
                            break;
                        }
                        bucket.consume();
                        let msg: DesktopToRelay = match serde_json::from_str(&txt) {
                            Ok(m) => m,
                            Err(e) => {
                                let _ = send_sink_json(&mut ws_sink, &RelayToDesktop::Error {
                                    code: relay_error_codes::INVALID_MESSAGE.to_string(),
                                    message: format!("invalid message: {e}"),
                                }).await;
                                continue;
                            }
                        };
                        match msg {
                            DesktopToRelay::RequestPairing => {
                                match state.create_pairing_code(&desktop_id, conn_id) {
                                    Ok((code, pairing_url, expires_at)) => {
                                        let _ = send_sink_json(&mut ws_sink, &RelayToDesktop::PairingCreated {
                                            code,
                                            pairing_url,
                                            expires_at,
                                        }).await;
                                    }
                                    Err((code, message)) => {
                                        let _ = send_sink_json(&mut ws_sink, &RelayToDesktop::Error {
                                            code: code.to_string(),
                                            message,
                                        }).await;
                                    }
                                }
                            }
                            DesktopToRelay::PairApprove { device_id, desktop_ephemeral_key } => {
                                state.approve_pair(&desktop_id, conn_id, device_id, desktop_ephemeral_key);
                            }
                            DesktopToRelay::PairReject { device_id, reason } => {
                                state.reject_pair(&desktop_id, conn_id, &device_id, reason);
                            }
                            DesktopToRelay::SessionReady { device_id, desktop_ephemeral_key } => {
                                state.session_ready(&desktop_id, conn_id, device_id, desktop_ephemeral_key);
                            }
                            DesktopToRelay::SyncAuthorizedDevices { device_ids } => {
                                state.sync_authorized_devices(&desktop_id, conn_id, device_ids);
                            }
                            DesktopToRelay::RevokeDevice { device_id } => {
                                state.revoke_device(&desktop_id, conn_id, &device_id);
                            }
                            DesktopToRelay::NotifyPush { device_ids, reason } => {
                                match state.prepare_notify_push(&desktop_id, conn_id, &device_ids) {
                                    Ok(targets) => {
                                        debug!(desktop_id = %desktop_id, ?reason, targets = targets.len(), "notify push");
                                        spawn_notify_push(state.clone(), desktop_id.clone(), targets, out_tx.clone());
                                    }
                                    Err((code, message)) => {
                                        let _ = send_sink_json(&mut ws_sink, &RelayToDesktop::Error {
                                            code: code.to_string(),
                                            message,
                                        }).await;
                                    }
                                }
                            }
                            DesktopToRelay::Envelope(env) => {
                                if let Err((code, message)) = state.route_desktop_to_device(&desktop_id, conn_id, env) {
                                    let _ = send_sink_json(&mut ws_sink, &RelayToDesktop::Error {
                                        code: code.to_string(),
                                        message,
                                    }).await;
                                }
                            }
                            DesktopToRelay::Register { .. } | DesktopToRelay::AuthProof { .. } => {
                                let _ = send_sink_json(&mut ws_sink, &RelayToDesktop::Error {
                                    code: relay_error_codes::INVALID_MESSAGE.to_string(),
                                    message: "already registered".to_string(),
                                }).await;
                            }
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        last_activity = Instant::now();
                        if ws_sink.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Pong(_))) => {
                        last_activity = Instant::now();
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(Message::Binary(_))) => {
                        let _ = send_sink_json(&mut ws_sink, &RelayToDesktop::Error {
                            code: relay_error_codes::INVALID_MESSAGE.to_string(),
                            message: "binary frames are not supported".to_string(),
                        }).await;
                    }
                }
            }
        }
    }

    state.unregister_desktop(&desktop_id, conn_id);
    debug!(desktop_id = %desktop_id, conn_id, "desktop disconnected");
}

enum DeviceAuthMode {
    Pair {
        code: String,
        device_public_key_b64: String,
        device_ephemeral_key_b64: String,
        device_name: String,
        /// Opaque device proof; only the desktop can verify it.
        pairing_proof: String,
    },
    Reconnect {
        desktop_id: String,
        device_ephemeral_key_b64: String,
    },
}

async fn handle_device_socket(mut socket: WebSocket, state: Arc<RelayState>) {
    let max_frame = state.config.max_frame_bytes;

    // Step 1: Receive Pair or Reconnect
    let (mode, device_pub) =
        match recv_text_timeout(&mut socket, AUTH_HANDSHAKE_TIMEOUT, max_frame).await {
            Ok(txt) => match serde_json::from_str::<DeviceToRelay>(&txt) {
                Ok(DeviceToRelay::Pair {
                    code,
                    device_public_key,
                    device_ephemeral_key,
                    device_name,
                    pairing_proof,
                }) => {
                    let pub_bytes = match decode_key_b64(&device_public_key) {
                        Ok(pk) => pk,
                        Err(e) => {
                            send_device_err_and_close(
                                &mut socket,
                                relay_error_codes::INVALID_MESSAGE,
                                &format!("invalid device public key: {e}"),
                            )
                            .await;
                            return;
                        }
                    };
                    if decode_key_b64(&device_ephemeral_key).is_err() {
                        send_device_err_and_close(
                            &mut socket,
                            relay_error_codes::INVALID_MESSAGE,
                            "invalid device ephemeral key",
                        )
                        .await;
                        return;
                    }
                    if let Err((err_code, msg)) = state.validate_pairing_code(&code) {
                        send_device_err_and_close(&mut socket, err_code, &msg).await;
                        return;
                    }
                    (
                        DeviceAuthMode::Pair {
                            code,
                            device_public_key_b64: encode_key_b64(&pub_bytes),
                            device_ephemeral_key_b64: device_ephemeral_key,
                            device_name,
                            pairing_proof,
                        },
                        pub_bytes,
                    )
                }
                Ok(DeviceToRelay::Reconnect {
                    desktop_id,
                    device_public_key,
                    device_ephemeral_key,
                }) => {
                    let pub_bytes = match decode_key_b64(&device_public_key) {
                        Ok(pk) => pk,
                        Err(e) => {
                            send_device_err_and_close(
                                &mut socket,
                                relay_error_codes::INVALID_MESSAGE,
                                &format!("invalid device public key: {e}"),
                            )
                            .await;
                            return;
                        }
                    };
                    if decode_key_b64(&device_ephemeral_key).is_err() {
                        send_device_err_and_close(
                            &mut socket,
                            relay_error_codes::INVALID_MESSAGE,
                            "invalid device ephemeral key",
                        )
                        .await;
                        return;
                    }
                    let device_id = derive_identity_id(&pub_bytes);
                    if let Err((err_code, msg)) =
                        state.validate_device_reconnect(&desktop_id, &device_id)
                    {
                        send_device_err_and_close(&mut socket, err_code, &msg).await;
                        return;
                    }
                    (
                        DeviceAuthMode::Reconnect {
                            desktop_id,
                            device_ephemeral_key_b64: device_ephemeral_key,
                        },
                        pub_bytes,
                    )
                }
                _ => {
                    send_device_err_and_close(
                        &mut socket,
                        relay_error_codes::INVALID_MESSAGE,
                        "expected pair or reconnect message",
                    )
                    .await;
                    return;
                }
            },
            Err(err_code) => {
                send_device_err_and_close(&mut socket, err_code, "handshake failed").await;
                return;
            }
        };

    let device_id = derive_identity_id(&device_pub);

    // Step 2: Issue proof-of-possession challenge
    let relay_eph = EphemeralKeypair::generate();
    let nonce = random_nonce_32();
    let challenge = RelayToDevice::Challenge {
        relay_ephemeral_key: relay_eph.public_key_b64(),
        nonce: encode_key_b64(&nonce),
    };
    if send_ws_json(&mut socket, &challenge).await.is_err() {
        return;
    }

    // Step 3: Receive and verify AuthProof
    let proof_b64 = match recv_text_timeout(&mut socket, AUTH_HANDSHAKE_TIMEOUT, max_frame).await {
        Ok(txt) => match serde_json::from_str::<DeviceToRelay>(&txt) {
            Ok(DeviceToRelay::AuthProof { proof }) => proof,
            _ => {
                if let DeviceAuthMode::Pair { ref code, .. } = mode {
                    state.record_pair_failure(code);
                }
                send_device_err_and_close(
                    &mut socket,
                    relay_error_codes::AUTH_FAILED,
                    "expected auth_proof",
                )
                .await;
                return;
            }
        },
        Err(err_code) => {
            if let DeviceAuthMode::Pair { ref code, .. } = mode {
                state.record_pair_failure(code);
            }
            send_device_err_and_close(&mut socket, err_code, "auth timeout or invalid frame").await;
            return;
        }
    };

    let proof_bytes = match decode_key_b64(&proof_b64) {
        Ok(p) => p,
        Err(_) => {
            if let DeviceAuthMode::Pair { ref code, .. } = mode {
                state.record_pair_failure(code);
            }
            send_device_err_and_close(
                &mut socket,
                relay_error_codes::AUTH_FAILED,
                "malformed auth proof",
            )
            .await;
            return;
        }
    };

    if verify_auth_proof(
        relay_eph.secret_bytes(),
        &relay_eph.public_key_bytes(),
        &device_pub,
        &nonce,
        PeerRole::Device,
        &proof_bytes,
    )
    .is_err()
    {
        if let DeviceAuthMode::Pair { ref code, .. } = mode {
            state.record_pair_failure(code);
        }
        send_device_err_and_close(
            &mut socket,
            relay_error_codes::AUTH_FAILED,
            "invalid proof of possession",
        )
        .await;
        return;
    }

    // Step 4: Attach to desktop (pair or reconnect)
    let conn_id = state.next_conn_id();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<OutboundSignal>();

    let desktop_id = match mode {
        DeviceAuthMode::Pair {
            code,
            device_public_key_b64,
            device_ephemeral_key_b64,
            device_name,
            pairing_proof,
        } => match state.consume_pairing_code_and_notify(
            &code,
            device_id.clone(),
            device_public_key_b64,
            device_ephemeral_key_b64,
            device_name,
            pairing_proof,
            conn_id,
            out_tx.clone(),
        ) {
            Ok(desk_id) => desk_id,
            Err((err_code, msg)) => {
                send_device_err_and_close(&mut socket, err_code, &msg).await;
                return;
            }
        },
        DeviceAuthMode::Reconnect {
            desktop_id,
            device_ephemeral_key_b64,
        } => match state.attach_reconnected_device(
            &desktop_id,
            device_id.clone(),
            device_ephemeral_key_b64,
            conn_id,
            out_tx.clone(),
        ) {
            Ok(()) => desktop_id,
            Err((err_code, msg)) => {
                send_device_err_and_close(&mut socket, err_code, &msg).await;
                return;
            }
        },
    };

    debug!(device_id = %device_id, desktop_id = %desktop_id, conn_id, "device authenticated");

    let (mut ws_sink, mut ws_stream) = socket.split();
    let mut bucket = TokenBucket::new(state.config.rate_per_sec);
    let mut ping_interval = tokio::time::interval(state.config.ping_interval);
    ping_interval.tick().await;
    let mut last_activity = Instant::now();

    loop {
        let throttle = bucket.delay();
        tokio::select! {
            _ = ping_interval.tick() => {
                if last_activity.elapsed() > state.config.ping_timeout {
                    warn!(device_id = %device_id, "device ping timeout");
                    let _ = ws_sink.close().await;
                    break;
                }
                if ws_sink.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
            outbound = out_rx.recv() => {
                match outbound {
                    Some(OutboundSignal::Text(txt)) => {
                        if ws_sink.send(Message::Text(txt.into())).await.is_err() {
                            break;
                        }
                    }
                    Some(OutboundSignal::Close) | None => {
                        let _ = ws_sink.close().await;
                        break;
                    }
                }
            }
            incoming = next_within_rate(&mut ws_stream, throttle) => {
                match incoming {
                    Some(Ok(Message::Text(txt))) => {
                        last_activity = Instant::now();
                        if txt.len() > max_frame {
                            let _ = send_sink_json(&mut ws_sink, &RelayToDevice::Error {
                                code: relay_error_codes::FRAME_TOO_LARGE.to_string(),
                                message: "frame exceeds maximum allowed size".to_string(),
                            }).await;
                            let _ = ws_sink.close().await;
                            break;
                        }
                        bucket.consume();
                        let msg: DeviceToRelay = match serde_json::from_str(&txt) {
                            Ok(m) => m,
                            Err(e) => {
                                let _ = send_sink_json(&mut ws_sink, &RelayToDevice::Error {
                                    code: relay_error_codes::INVALID_MESSAGE.to_string(),
                                    message: format!("invalid message: {e}"),
                                }).await;
                                continue;
                            }
                        };
                        match msg {
                            DeviceToRelay::Envelope(env) => {
                                if let Err((code, message)) = state.route_device_to_desktop(
                                    &desktop_id,
                                    &device_id,
                                    conn_id,
                                    env,
                                ) {
                                    let _ = send_sink_json(&mut ws_sink, &RelayToDevice::Error {
                                        code: code.to_string(),
                                        message,
                                    }).await;
                                }
                            }
                            DeviceToRelay::RegisterPush { subscription } => {
                                let allow_insecure = state.config.push_allow_insecure_endpoints;
                                let result = subscription
                                    .validate(allow_insecure)
                                    .map_err(|e| (relay_error_codes::INVALID_MESSAGE, e.to_string()))
                                    .and_then(|()| {
                                        if !allow_insecure && push::is_internal_host(&subscription.endpoint) {
                                            Err((relay_error_codes::INVALID_MESSAGE, "push endpoint host not allowed".to_string()))
                                        } else {
                                            state.register_push(&desktop_id, &device_id, conn_id, subscription)
                                        }
                                    });
                                let _ = match result {
                                    Ok(()) => send_sink_json(&mut ws_sink, &RelayToDevice::PushRegistered).await,
                                    Err((code, message)) => send_sink_json(&mut ws_sink, &RelayToDevice::Error {
                                        code: code.to_string(),
                                        message,
                                    }).await,
                                };
                            }
                            DeviceToRelay::UnregisterPush => {
                                state.unregister_push(&desktop_id, &device_id);
                            }
                            DeviceToRelay::Pair { .. }
                            | DeviceToRelay::Reconnect { .. }
                            | DeviceToRelay::AuthProof { .. } => {
                                let _ = send_sink_json(&mut ws_sink, &RelayToDevice::Error {
                                    code: relay_error_codes::INVALID_MESSAGE.to_string(),
                                    message: "already authenticated".to_string(),
                                }).await;
                            }
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        last_activity = Instant::now();
                        if ws_sink.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Pong(_))) => {
                        last_activity = Instant::now();
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(Message::Binary(_))) => {
                        let _ = send_sink_json(&mut ws_sink, &RelayToDevice::Error {
                            code: relay_error_codes::INVALID_MESSAGE.to_string(),
                            message: "binary frames are not supported".to_string(),
                        }).await;
                    }
                }
            }
        }
    }

    state.unregister_device(&desktop_id, &device_id, conn_id);
    debug!(device_id = %device_id, desktop_id = %desktop_id, conn_id, "device disconnected");
}

/// Next frame of an authenticated peer, read only once the rate limit allows it.
///
/// Over the limit the frame waits in the socket and TCP slows the sender down. Dropping it
/// would leave a hole in the terminal output that the other side never gets past.
async fn next_within_rate(
    stream: &mut SplitStream<WebSocket>,
    throttle: Duration,
) -> Option<Result<Message, axum::Error>> {
    if !throttle.is_zero() {
        tokio::time::sleep(throttle).await;
    }
    stream.next().await
}

async fn recv_text_timeout(
    socket: &mut WebSocket,
    timeout: Duration,
    max_frame: usize,
) -> Result<String, &'static str> {
    tokio::time::timeout(timeout, async {
        while let Some(item) = socket.recv().await {
            match item {
                Ok(Message::Text(txt)) => {
                    if txt.len() > max_frame {
                        return Err(relay_error_codes::FRAME_TOO_LARGE);
                    }
                    return Ok(txt.to_string());
                }
                Ok(Message::Ping(p)) => {
                    let _ = socket.send(Message::Pong(p)).await;
                }
                Ok(Message::Pong(_)) => {}
                Ok(Message::Close(_)) | Err(_) => return Err(relay_error_codes::INVALID_MESSAGE),
                Ok(Message::Binary(_)) => return Err(relay_error_codes::INVALID_MESSAGE),
            }
        }
        Err(relay_error_codes::INVALID_MESSAGE)
    })
    .await
    .map_err(|_| relay_error_codes::AUTH_FAILED)?
}

async fn send_ws_json<T: Serialize>(socket: &mut WebSocket, msg: &T) -> Result<(), ()> {
    let txt = serde_json::to_string(msg).map_err(|_| ())?;
    socket.send(Message::Text(txt.into())).await.map_err(|_| ())
}

async fn send_sink_json<T: Serialize>(
    sink: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    msg: &T,
) -> Result<(), ()> {
    let txt = serde_json::to_string(msg).map_err(|_| ())?;
    sink.send(Message::Text(txt.into())).await.map_err(|_| ())
}

async fn send_desktop_err_and_close(socket: &mut WebSocket, code: &str, message: &str) {
    let _ = send_ws_json(
        socket,
        &RelayToDesktop::Error {
            code: code.to_string(),
            message: message.to_string(),
        },
    )
    .await;
    let _ = socket.close().await;
}

async fn send_device_err_and_close(socket: &mut WebSocket, code: &str, message: &str) {
    let _ = send_ws_json(
        socket,
        &RelayToDevice::Error {
            code: code.to_string(),
            message: message.to_string(),
        },
    )
    .await;
    let _ = socket.close().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn revalidation_targets_only_mutable_pwa_shell() {
        assert!(should_revalidate_static("/"));
        assert!(should_revalidate_static("/index.html"));
        assert!(should_revalidate_static("/sw.js"));
        assert!(should_revalidate_static("/app.js"));
        assert!(should_revalidate_static("/ui.js"));
        assert!(should_revalidate_static("/manifest.webmanifest"));
        assert!(!should_revalidate_static("/vendor/noble-crypto.js"));
        assert!(!should_revalidate_static(
            "/fonts/inter-latin-wght-normal.woff2"
        ));
        assert!(!should_revalidate_static("/icon.svg"));
        assert!(!should_revalidate_static("/healthz"));
    }

    #[tokio::test]
    async fn pwa_shell_serves_no_cache_header() {
        let config = RelayConfig {
            bind: "127.0.0.1:0".into(),
            web_dir: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web"),
            ..RelayConfig::default()
        };
        let server = RelayServer::bind(config, None).await.expect("bind relay");
        let addr = server.local_addr;
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let handle = tokio::spawn(async move {
            let _ = server
                .serve_with_shutdown(async move {
                    let _ = rx.await;
                })
                .await;
        });

        let client = reqwest::Client::new();
        for path in [
            "/",
            "/index.html",
            "/sw.js",
            "/app.js",
            "/manifest.webmanifest",
        ] {
            let resp = client
                .get(format!("http://{addr}{path}"))
                .send()
                .await
                .expect("http get");
            assert_eq!(resp.status(), reqwest::StatusCode::OK, "path {path}");
            assert_eq!(
                resp.headers()
                    .get(reqwest::header::CACHE_CONTROL)
                    .and_then(|v| v.to_str().ok()),
                Some("no-cache"),
                "expected no-cache on {path}"
            );
        }

        let icon = client
            .get(format!("http://{addr}/icon.svg"))
            .send()
            .await
            .expect("get icon");
        assert_eq!(icon.status(), reqwest::StatusCode::OK);
        assert!(icon.headers().get(reqwest::header::CACHE_CONTROL).is_none());

        let _ = tx.send(());
        let _ = handle.await;
    }
}
