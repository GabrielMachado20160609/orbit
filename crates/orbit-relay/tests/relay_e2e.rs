use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use orbit_core::remote::{
    RemoteAgentStatus, RemoteMessage, RemoteSessionKind, RemoteSessionSummary,
    RemoteWorkspaceSummary, PROTOCOL_VERSION,
};
use orbit_relay::{RawFrameTap, RelayConfig, RelayServer};
use orbit_remote_client::{
    relay_error_codes, ClientError, DesktopEvent, DesktopHandle, DesktopIdentity, DeviceEvent,
    DeviceHandle, DeviceIdentity, PairedDevice,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::oneshot;

struct TestRelay {
    base_url: String,
    tapped_frames: Arc<Mutex<Vec<String>>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl Drop for TestRelay {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

async fn spawn_test_relay(mut config: RelayConfig) -> TestRelay {
    config.bind = "127.0.0.1:0".to_string();
    config.public_url = String::new();
    config.web_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("web");

    let tapped_frames = Arc::new(Mutex::new(Vec::<String>::new()));
    let tap_clone = tapped_frames.clone();
    let tap: RawFrameTap = Arc::new(move |raw: &str| {
        tap_clone.lock().unwrap().push(raw.to_string());
    });

    let server = RelayServer::bind(config, Some(tap))
        .await
        .expect("bind test relay on 127.0.0.1:0");
    let base_url = format!("http://{}", server.local_addr);
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

    tokio::spawn(async move {
        let _ = server
            .serve_with_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await;
    });

    TestRelay {
        base_url,
        tapped_frames,
        shutdown_tx: Some(shutdown_tx),
    }
}

async fn next_desktop_event(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<DesktopEvent>,
) -> DesktopEvent {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("timed out waiting for DesktopEvent")
        .expect("DesktopEvent channel closed unexpectedly")
}

async fn next_device_event(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<DeviceEvent>,
) -> DeviceEvent {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("timed out waiting for DeviceEvent")
        .expect("DeviceEvent channel closed unexpectedly")
}

async fn http_get(addr: &str, path: &str) -> String {
    let host_port = addr.strip_prefix("http://").unwrap_or(addr);
    let mut stream = TcpStream::connect(host_port).await.unwrap();
    let req = format!("GET {path} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut resp = String::new();
    stream.read_to_string(&mut resp).await.unwrap();
    resp
}

#[tokio::test]
async fn end_to_end_pair_exchange_reconnect_revoke_and_zero_plaintext_in_relay() {
    let relay = spawn_test_relay(RelayConfig::default()).await;

    // 1. Verify /healthz and the installed web client shell.
    let health = http_get(&relay.base_url, "/healthz").await;
    assert!(health.starts_with("HTTP/1.1 200 OK"), "health: {health}");
    assert!(health.contains("\"status\":\"ok\""));

    let index = http_get(&relay.base_url, "/").await;
    assert!(index.starts_with("HTTP/1.1 200 OK"), "index: {index}");
    assert!(index.contains("<title>Orbit Remote</title>"));
    assert!(index.contains("./app.js"));
    let manifest = http_get(&relay.base_url, "/manifest.webmanifest").await;
    assert!(
        manifest.starts_with("HTTP/1.1 200 OK"),
        "manifest: {manifest}"
    );
    assert!(manifest.contains("\"display\": \"standalone\""));

    // 2. Connect fake desktop.
    let desktop_identity = DesktopIdentity::generate();
    let (desktop, mut desktop_rx) =
        DesktopHandle::connect(&relay.base_url, desktop_identity.clone(), Vec::new())
            .await
            .expect("desktop connect");
    assert_eq!(desktop.desktop_id(), desktop_identity.id());

    // 3. Request single-use pairing code + QR URL.
    let offer = desktop.request_pairing().await.expect("request pairing");
    assert!(offer.pairing_url.contains("/pair#v=1&code="));
    assert!(offer
        .pairing_url
        .contains(&desktop_identity.public_key_b64()));

    // 4. Pair fake mobile device using the QR URL.
    let device_identity = DeviceIdentity::generate();
    let (device, paired_desktop_id, mut device_rx) =
        DeviceHandle::pair_with_url(&offer.pairing_url, device_identity.clone(), "iPhone Teste")
            .await
            .expect("device pair");
    assert_eq!(paired_desktop_id, desktop_identity.id());
    assert_eq!(device.device_id(), device_identity.id());

    // Desktop should observe DevicePaired + DeviceConnected.
    match next_desktop_event(&mut desktop_rx).await {
        DesktopEvent::DevicePaired(paired) => {
            assert_eq!(paired.device_id, device_identity.id());
            assert_eq!(paired.name, "iPhone Teste");
        }
        other => panic!("expected DevicePaired, got {other:?}"),
    }
    assert_eq!(
        next_desktop_event(&mut desktop_rx).await,
        DesktopEvent::DeviceConnected {
            device_id: device_identity.id().to_string()
        }
    );

    // 5. Reusing the already-consumed pairing code MUST fail.
    let rogue_identity = DeviceIdentity::generate();
    let reuse_err = DeviceHandle::pair_with_url(&offer.pairing_url, rogue_identity, "Rogue")
        .await
        .err()
        .expect("reusing pairing code must fail");
    match reuse_err {
        ClientError::RelayError { code, .. } => {
            assert_eq!(code, relay_error_codes::INVALID_PAIR_CODE);
        }
        other => panic!("expected INVALID_PAIR_CODE, got {other:?}"),
    }

    // 6. Exchange protocol messages in both directions with unique secret markers.
    let mobile_secret = "SECRET_MOBILE_PROMPT_MARKER_918273";
    let desktop_secret = "SECRET_DESKTOP_OUTPUT_MARKER_645321";

    let from_mobile = RemoteMessage::StartAgent {
        workspace_id: "ws-main".to_string(),
        prompt: mobile_secret.to_string(),
        provider: Some("claude".to_string()),
        skip_permissions: false,
        model: None,
        isolate: false,
    };
    device.send(from_mobile.clone()).await.expect("device send");

    match next_desktop_event(&mut desktop_rx).await {
        DesktopEvent::MessageReceived { device_id, message } => {
            assert_eq!(device_id, device_identity.id());
            assert_eq!(message, from_mobile);
        }
        other => panic!("expected MessageReceived on desktop, got {other:?}"),
    }

    let from_desktop = RemoteMessage::Workspaces {
        workspaces: vec![RemoteWorkspaceSummary {
            id: "ws-main".to_string(),
            name: desktop_secret.to_string(),
            path: "/home/node/workspace/orbit".to_string(),
            sessions: vec![RemoteSessionSummary {
                id: "sess-1".to_string(),
                title: "claude".to_string(),
                kind: RemoteSessionKind::Agent,
                status: RemoteAgentStatus::Running,
                finished: false,
            }],
            hidden: false,
        }],
    };
    desktop
        .send(device_identity.id(), from_desktop.clone())
        .await
        .expect("desktop send");

    match next_device_event(&mut device_rx).await {
        DeviceEvent::MessageReceived(msg) => assert_eq!(msg, from_desktop),
        other => panic!("expected MessageReceived on device, got {other:?}"),
    }

    // 7. Inspect raw frames tapped inside the relay: zero plaintext leakage!
    {
        let frames = relay.tapped_frames.lock().unwrap();
        assert!(
            frames.len() >= 2,
            "expected at least 2 tapped envelopes, got {}",
            frames.len()
        );
        for frame in frames.iter() {
            assert!(
                !frame.contains(mobile_secret),
                "relay saw mobile plaintext marker in frame: {frame}"
            );
            assert!(
                !frame.contains(desktop_secret),
                "relay saw desktop plaintext marker in frame: {frame}"
            );
            assert!(
                !frame.contains("start_agent"),
                "relay saw plaintext message type in frame: {frame}"
            );
        }
    }

    // 8. Persist paired devices list via serde, disconnect device, and reconnect.
    let persisted = desktop.paired_devices().await;
    assert_eq!(persisted.len(), 1);
    let persisted_json = serde_json::to_string(&persisted).unwrap();
    let restored_list: Vec<PairedDevice> = serde_json::from_str(&persisted_json).unwrap();
    assert_eq!(restored_list, persisted);

    device.close().await.expect("device close");
    assert_eq!(
        next_desktop_event(&mut desktop_rx).await,
        DesktopEvent::DeviceDisconnected {
            device_id: device_identity.id().to_string()
        }
    );

    let (reconnected, mut reconnected_rx) = DeviceHandle::reconnect(
        &relay.base_url,
        desktop_identity.id(),
        desktop_identity.public_key_b64(),
        device_identity.clone(),
    )
    .await
    .expect("device reconnect");

    assert_eq!(
        next_desktop_event(&mut desktop_rx).await,
        DesktopEvent::DeviceConnected {
            device_id: device_identity.id().to_string()
        }
    );

    // Exchange Ping/Pong over the fresh ephemeral session.
    reconnected
        .send(RemoteMessage::Hello {
            version: PROTOCOL_VERSION,
            device_name: "iPhone Teste".to_string(),
            capabilities: Vec::new(),
            app_version: None,
            host_kind: None,
        })
        .await
        .expect("send hello after reconnect");
    match next_desktop_event(&mut desktop_rx).await {
        DesktopEvent::MessageReceived { message, .. } => {
            assert_eq!(
                message,
                RemoteMessage::Hello {
                    version: PROTOCOL_VERSION,
                    device_name: "iPhone Teste".to_string(),
                    capabilities: Vec::new(),
                    app_version: None,
                    host_kind: None,
                }
            );
        }
        other => panic!("expected Hello after reconnect, got {other:?}"),
    }

    // 9. Revoke the device: relay drops its live connection and rejects future reconnects.
    desktop
        .revoke_device(device_identity.id())
        .await
        .expect("revoke device");
    assert!(desktop.paired_devices().await.is_empty());

    let revoked_ev = next_device_event(&mut reconnected_rx).await;
    assert!(
        matches!(revoked_ev, DeviceEvent::Revoked { .. }),
        "expected Revoked event on device, got {revoked_ev:?}"
    );

    let reconnect_err = DeviceHandle::reconnect(
        &relay.base_url,
        desktop_identity.id(),
        desktop_identity.public_key_b64(),
        device_identity,
    )
    .await
    .err()
    .expect("revoked device must not reconnect");
    match reconnect_err {
        ClientError::RelayError { code, .. } => {
            assert_eq!(code, relay_error_codes::UNAUTHORIZED);
        }
        other => panic!("expected UNAUTHORIZED after revoke, got {other:?}"),
    }

    desktop.close().await.expect("desktop close");
}

#[tokio::test]
async fn expired_pairing_code_is_rejected() {
    let config = RelayConfig {
        pair_ttl: Duration::from_millis(80),
        ..RelayConfig::default()
    };
    let relay = spawn_test_relay(config).await;

    let desktop_identity = DesktopIdentity::generate();
    let (desktop, _desktop_rx) =
        DesktopHandle::connect(&relay.base_url, desktop_identity, Vec::new())
            .await
            .expect("desktop connect");

    let offer = desktop.request_pairing().await.expect("request pairing");
    tokio::time::sleep(Duration::from_millis(150)).await;

    let device_identity = DeviceIdentity::generate();
    let err = DeviceHandle::pair_with_url(&offer.pairing_url, device_identity, "Late Phone")
        .await
        .err()
        .expect("expired pairing code must fail");
    match err {
        ClientError::RelayError { code, .. } => {
            assert_eq!(code, relay_error_codes::PAIR_CODE_EXPIRED);
        }
        other => panic!("expected PAIR_CODE_EXPIRED, got {other:?}"),
    }
}

#[tokio::test]
async fn max_devices_limit_rejects_extra_connection() {
    let config = RelayConfig {
        max_devices_per_desktop: 1,
        ..RelayConfig::default()
    };
    let relay = spawn_test_relay(config).await;

    let desktop_identity = DesktopIdentity::generate();
    let (desktop, mut desktop_rx) =
        DesktopHandle::connect(&relay.base_url, desktop_identity, Vec::new())
            .await
            .expect("desktop connect");

    let offer1 = desktop.request_pairing().await.expect("offer 1");
    let dev1_id = DeviceIdentity::generate();
    let (_dev1, _, _dev1_rx) = DeviceHandle::pair_with_url(&offer1.pairing_url, dev1_id, "Phone 1")
        .await
        .expect("pair phone 1");
    let _ = next_desktop_event(&mut desktop_rx).await; // DevicePaired
    let _ = next_desktop_event(&mut desktop_rx).await; // DeviceConnected

    let offer2 = desktop.request_pairing().await.expect("offer 2");
    let dev2_id = DeviceIdentity::generate();
    let err = DeviceHandle::pair_with_url(&offer2.pairing_url, dev2_id, "Phone 2")
        .await
        .err()
        .expect("2nd device must fail when max_devices_per_desktop=1");
    match err {
        ClientError::RelayError { code, .. } => {
            assert_eq!(code, relay_error_codes::MAX_DEVICES_REACHED);
        }
        other => panic!("expected MAX_DEVICES_REACHED, got {other:?}"),
    }
}

/// The largest file the desktop reads (256 KiB) does not fit the relay's frame once encrypted.
/// It must arrive cut, not close the desktop's connection.
#[tokio::test]
async fn a_large_file_does_not_take_the_desktop_offline() {
    let relay = spawn_test_relay(RelayConfig::default()).await;
    let (desktop, mut desktop_rx) =
        DesktopHandle::connect(&relay.base_url, DesktopIdentity::generate(), Vec::new())
            .await
            .expect("desktop connect");
    let offer = desktop.request_pairing().await.expect("offer");
    let phone = DeviceIdentity::generate();
    let (_device, _, mut device_rx) =
        DeviceHandle::pair_with_url(&offer.pairing_url, phone.clone(), "Phone")
            .await
            .expect("pair");
    let _ = next_desktop_event(&mut desktop_rx).await; // DevicePaired
    let _ = next_desktop_event(&mut desktop_rx).await; // DeviceConnected

    let file = RemoteMessage::FileContent {
        workspace_id: "ws".to_string(),
        path: "big.txt".to_string(),
        content: "0123456789abcde\n".repeat(16 * 1024),
        size: 256 * 1024,
        truncated: false,
        binary: false,
    };
    desktop.send(phone.id(), file).await.expect("send file");
    match next_device_event(&mut device_rx).await {
        DeviceEvent::MessageReceived(RemoteMessage::FileContent {
            content, truncated, ..
        }) => assert!(truncated && content.len() > 100_000),
        other => panic!("expected the file, got {other:?}"),
    }
    let pong = RemoteMessage::Pong { nonce: 1 };
    desktop
        .send(phone.id(), pong.clone())
        .await
        .expect("still connected");
    assert_eq!(
        next_device_event(&mut device_rx).await,
        DeviceEvent::MessageReceived(pong)
    );
}

#[tokio::test]
async fn pairing_without_or_with_wrong_secret_is_rejected_by_desktop() {
    use orbit_remote_client::{encode_key_b64, parse_pairing_url};

    let relay = spawn_test_relay(RelayConfig::default()).await;
    let desktop_identity = DesktopIdentity::generate();
    let (desktop, mut desktop_rx) =
        DesktopHandle::connect(&relay.base_url, desktop_identity.clone(), Vec::new())
            .await
            .expect("desktop connect");

    // The secret is only in the fragment and never appears in relay traffic.
    let offer = desktop.request_pairing().await.expect("offer");
    let parsed = parse_pairing_url(&offer.pairing_url).expect("parse offer url");
    let secret = parsed.pairing_secret_b64.clone().expect("offer carries ps");
    assert!(offer.pairing_url.ends_with(&format!("&ps={secret}")));
    assert!(relay
        .tapped_frames
        .lock()
        .unwrap()
        .iter()
        .all(|frame| !frame.contains(&secret)));

    let expect_rejected = |res: Result<(), ClientError>| match res.expect_err("must fail") {
        ClientError::RelayError { code, .. } => {
            assert_eq!(code, relay_error_codes::PAIR_REJECTED)
        }
        other => panic!("expected PAIR_REJECTED, got {other:?}"),
    };

    // 1. Valid code but no secret (e.g. relay-forged pairing without the QR).
    let res = DeviceHandle::pair(
        &parsed.relay_ws_url,
        &parsed.code,
        &parsed.desktop_public_key_b64,
        None,
        DeviceIdentity::generate(),
        "Sem segredo",
    )
    .await
    .map(|_| ());
    expect_rejected(res);
    match next_desktop_event(&mut desktop_rx).await {
        DesktopEvent::Error(msg) => assert!(msg.contains("pairing proof"), "{msg}"),
        other => panic!("expected Error event, got {other:?}"),
    }

    // 2. Fresh valid code but a wrong secret.
    let offer2 = desktop.request_pairing().await.expect("offer 2");
    let parsed2 = parse_pairing_url(&offer2.pairing_url).unwrap();
    let wrong = encode_key_b64(&[7u8; 32]);
    let res = DeviceHandle::pair(
        &parsed2.relay_ws_url,
        &parsed2.code,
        &parsed2.desktop_public_key_b64,
        Some(wrong.as_str()),
        DeviceIdentity::generate(),
        "Segredo errado",
    )
    .await
    .map(|_| ());
    expect_rejected(res);
    match next_desktop_event(&mut desktop_rx).await {
        DesktopEvent::Error(msg) => assert!(msg.contains("QR secret mismatch"), "{msg}"),
        other => panic!("expected Error event, got {other:?}"),
    }

    // 3. The secret of offer 1 cannot be replayed against offer 2's code
    //    (offer 2 was consumed anyway); a new offer with its real secret works.
    let offer3 = desktop.request_pairing().await.expect("offer 3");
    let parsed3 = parse_pairing_url(&offer3.pairing_url).unwrap();
    let res = DeviceHandle::pair(
        &parsed3.relay_ws_url,
        &parsed3.code,
        &parsed3.desktop_public_key_b64,
        Some(secret.as_str()),
        DeviceIdentity::generate(),
        "Segredo antigo",
    )
    .await
    .map(|_| ());
    expect_rejected(res);
    let _ = next_desktop_event(&mut desktop_rx).await;

    // 4. A cancelled offer is rejected even with its genuine QR URL.
    let cancelled = desktop.request_pairing().await.expect("offer to cancel");
    desktop.cancel_pairing(&cancelled.code);
    let res = DeviceHandle::pair_with_url(
        &cancelled.pairing_url,
        DeviceIdentity::generate(),
        "Cancelado",
    )
    .await
    .map(|_| ());
    expect_rejected(res);
    match next_desktop_event(&mut desktop_rx).await {
        DesktopEvent::Error(msg) => assert!(msg.contains("pending offer"), "{msg}"),
        other => panic!("expected Error event, got {other:?}"),
    }

    let offer4 = desktop.request_pairing().await.expect("offer 4");
    let (_dev, desk_id, _rx) =
        DeviceHandle::pair_with_url(&offer4.pairing_url, DeviceIdentity::generate(), "Ok")
            .await
            .expect("legit pairing still works");
    assert_eq!(desk_id, desktop_identity.id());
    assert!(desktop
        .paired_devices()
        .await
        .iter()
        .all(|d| d.name == "Ok"));
}

/// Over the rate limit the relay slows the sender down. A dropped envelope would leave a hole
/// in the terminal output, and the phone would never show anything after it.
#[tokio::test]
async fn output_over_the_rate_limit_arrives_whole_and_in_order() {
    let config = RelayConfig {
        rate_per_sec: 40, // burst of 80
        ..RelayConfig::default()
    };
    let relay = spawn_test_relay(config).await;
    let (desktop, mut desktop_rx) =
        DesktopHandle::connect(&relay.base_url, DesktopIdentity::generate(), Vec::new())
            .await
            .expect("desktop connect");
    let offer = desktop.request_pairing().await.expect("offer");
    let phone = DeviceIdentity::generate();
    let (device, _, mut device_rx) =
        DeviceHandle::pair_with_url(&offer.pairing_url, phone.clone(), "Phone")
            .await
            .expect("pair");
    let _ = next_desktop_event(&mut desktop_rx).await; // DevicePaired
    let _ = next_desktop_event(&mut desktop_rx).await; // DeviceConnected

    const TOTAL: u64 = 120;
    for seq in 1..=TOTAL {
        let chunk = RemoteMessage::TerminalOutput {
            session_id: "sess".to_string(),
            seq,
            data: format!("line {seq}\r\n"),
            is_base64: false,
        };
        desktop.send(phone.id(), chunk).await.expect("send output");
        device
            .send(RemoteMessage::Ack {
                session_id: "sess".to_string(),
                seq,
            })
            .await
            .expect("send ack");
    }

    for expected in 1..=TOTAL {
        match next_device_event(&mut device_rx).await {
            DeviceEvent::MessageReceived(RemoteMessage::TerminalOutput { seq, .. }) => {
                assert_eq!(seq, expected);
            }
            other => panic!("expected chunk {expected}, got {other:?}"),
        }
    }
    for expected in 1..=TOTAL {
        match next_desktop_event(&mut desktop_rx).await {
            DesktopEvent::MessageReceived {
                message: RemoteMessage::Ack { seq, .. },
                ..
            } => assert_eq!(seq, expected),
            other => panic!("expected ack {expected}, got {other:?}"),
        }
    }
}
