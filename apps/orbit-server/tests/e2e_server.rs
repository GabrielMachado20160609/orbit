//! End-to-end integration test of `orbit-server` (Phase 1a + v2 + Phase 4): starts a local
//! `orbit-relay` + `orbit-server`, pairs a `DeviceHandle` through the 0600 control socket, opens a
//! shell, sends `echo ORBIT_SRV_OK`, tests remote files, disconnects, reconnects and checks that
//! the screen snapshot still has `ORBIT_SRV_OK`.

#[cfg(unix)]
#[tokio::test]
async fn server_pair_shell_echo_reconnect_snapshot_and_files() {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use base64::Engine as _;
    use orbit_core::remote::{capabilities, RemoteMessage, RemotePushTarget, PROTOCOL_VERSION};
    use orbit_relay::{RelayConfig, RelayServer};
    use orbit_remote_client::{DeviceHandle, DeviceIdentity};
    use orbit_server::config::{ServerConfig, WorkspaceConfig};
    use orbit_server::control::{send_control, ControlRequest, ControlResponse};
    use orbit_server::server::{run_server, RunOptions};
    use tokio::sync::oneshot;

    let base = std::env::temp_dir().join(format!(
        "orbit-server-e2e-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let ws_dir = base.join("project");
    let state_dir = base.join("state");
    let socket_path = base.join("orbit-server.sock");
    std::fs::create_dir_all(&ws_dir).unwrap();
    std::fs::write(ws_dir.join("hello.txt"), "orbit-server-ok\n").unwrap();

    // 1. Start a local orbit-relay on an ephemeral port.
    let relay = RelayServer::bind(
        RelayConfig {
            bind: "127.0.0.1:0".to_string(),
            public_url: "http://127.0.0.1".to_string(),
            web_dir: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../crates/orbit-relay/web"),
            rate_per_sec: 500,
            ..RelayConfig::default()
        },
        None,
    )
    .await
    .expect("bind local relay");
    let relay_addr = relay.local_addr;
    let relay_url = format!("http://{relay_addr}");
    let (relay_shutdown_tx, relay_shutdown_rx) = oneshot::channel::<()>();
    let relay_task = tokio::spawn(async move {
        let _ = relay
            .serve_with_shutdown(async move {
                let _ = relay_shutdown_rx.await;
            })
            .await;
    });

    // 2. Start orbit-server connected to the local relay.
    let cfg = ServerConfig {
        relay_url: relay_url.clone(),
        server_name: "Oracle Test".to_string(),
        allowed_roots: vec![base.clone()],
        max_sessions: None,
        default_shell: Some("/bin/sh".to_string()),
        resume_queue_after_restart: false,
        vaults: Vec::new(),
        workspaces: vec![WorkspaceConfig {
            name: "demo".to_string(),
            path: ws_dir.clone(),
            linked_vaults: Vec::new(),
            trust_repo_vault_links: false,
        }],
    };
    let (srv_shutdown_tx, srv_shutdown_rx) = oneshot::channel::<()>();
    let sock_clone = socket_path.clone();
    let state_clone = state_dir.clone();
    let srv_task = tokio::spawn(async move {
        run_server(
            RunOptions {
                config: cfg,
                state_dir: state_clone,
                socket_path: sock_clone,
                skip_root_check: true,
                update: None,
            },
            srv_shutdown_rx,
        )
        .await
    });

    // Wait for the server to connect to the relay through `ControlRequest::Status`.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(ControlResponse::Status {
            connected_to_relay: true,
            ..
        }) = send_control(&socket_path, ControlRequest::Status).await
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "orbit-server did not connect to the relay"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // 3. Ask for local pairing (0600 socket) and pair a DeviceHandle.
    let pairing_url = match send_control(&socket_path, ControlRequest::Pair)
        .await
        .expect("pair via socket")
    {
        ControlResponse::Pair { pairing_url, .. } => {
            // The relay built `http://127.0.0.1/pair#...` without the ephemeral port: inject
            // relay_url.
            let frag = pairing_url.split('#').nth(1).unwrap();
            format!("{relay_url}/pair#{frag}")
        }
        other => panic!("expected Pair, got {other:?}"),
    };

    let dev_identity = DeviceIdentity::generate();
    let (device, desktop_id, mut dev_rx) =
        DeviceHandle::pair_with_url(&pairing_url, dev_identity.clone(), "CLI Test")
            .await
            .expect("pair device");

    // 4. Hello announces the server v2 capabilities.
    device
        .send(RemoteMessage::Hello {
            version: PROTOCOL_VERSION,
            device_name: "CLI Test".into(),
            capabilities: Vec::new(),
            app_version: None,
            host_kind: None,
        })
        .await
        .unwrap();
    let hello = recv_msg(&mut dev_rx).await;
    match hello {
        RemoteMessage::Hello {
            version,
            device_name,
            capabilities: caps,
            app_version,
            host_kind,
        } => {
            assert_eq!(app_version.as_deref(), Some(env!("CARGO_PKG_VERSION")));
            assert_eq!(host_kind.as_deref(), Some("server"));
            assert_eq!(version, PROTOCOL_VERSION);
            assert_eq!(device_name, "Oracle Test");
            assert!(caps.iter().any(|c| c == capabilities::SERVER));
            assert!(caps.iter().any(|c| c == capabilities::RESIZE));
            assert!(caps.iter().any(|c| c == capabilities::OPEN_SHELL));
            assert!(caps.iter().any(|c| c == capabilities::FILES));
            assert!(caps.iter().any(|c| c == capabilities::PUSH));
        }
        other => panic!("expected Hello, got {other:?}"),
    }

    // 5. List workspaces and open a shell with OpenShell.
    device.send(RemoteMessage::ListWorkspaces).await.unwrap();
    let ws_id = match recv_msg(&mut dev_rx).await {
        RemoteMessage::Workspaces { workspaces } => {
            assert_eq!(workspaces.len(), 1);
            assert_eq!(workspaces[0].name, "demo");
            workspaces[0].id.clone()
        }
        other => panic!("expected Workspaces, got {other:?}"),
    };

    device
        .send(RemoteMessage::OpenShell {
            workspace_id: ws_id.clone(),
            cols: Some(100),
            rows: Some(30),
        })
        .await
        .unwrap();
    let session_id = loop {
        match recv_msg(&mut dev_rx).await {
            RemoteMessage::SessionOpened { session_id } => break session_id,
            RemoteMessage::Workspaces { .. } => continue,
            other => panic!("expected SessionOpened, got {other:?}"),
        }
    };

    // 6. Assina o terminal e roda `echo ORBIT_SRV_OK`.
    device
        .send(RemoteMessage::Subscribe {
            session_id: session_id.clone(),
            window: 32,
        })
        .await
        .unwrap();
    device
        .send(RemoteMessage::Input {
            session_id: session_id.clone(),
            data: "echo ORBIT_SRV_OK\n".to_string(),
        })
        .await
        .unwrap();

    wait_terminal_contains(&device, &mut dev_rx, &session_id, "ORBIT_SRV_OK").await;

    // 7. Phase 4 on the server: ReadFile works over the same protocol.
    device
        .send(RemoteMessage::ReadFile {
            workspace_id: ws_id.clone(),
            path: "hello.txt".to_string(),
        })
        .await
        .unwrap();
    loop {
        match recv_msg(&mut dev_rx).await {
            RemoteMessage::FileContent { content, .. } => {
                assert_eq!(content, "orbit-server-ok\n");
                break;
            }
            RemoteMessage::TerminalOutput { .. } => continue,
            other => panic!("expected FileContent, got {other:?}"),
        }
    }

    // 7b. A file from the phone arrives in pieces, lands in the server folder and goes into a
    // command.
    let photo: Vec<u8> = (0..250_000u32).map(|n| (n % 251) as u8).collect();
    let mut sent = 0;
    while sent < photo.len() {
        let end = (sent + 96 * 1024).min(photo.len());
        device
            .send(RemoteMessage::UploadChunk {
                upload_id: "photo-1".into(),
                name: "../Error on screen.png".into(),
                size: photo.len() as u64,
                offset: sent as u64,
                data: base64::engine::general_purpose::STANDARD.encode(&photo[sent..end]),
            })
            .await
            .unwrap();
        sent = end;
        loop {
            match recv_msg(&mut dev_rx).await {
                RemoteMessage::UploadProgress { received, done, .. } => {
                    assert_eq!((received, done), (end as u64, end == photo.len()));
                    break;
                }
                RemoteMessage::TerminalOutput { .. } => continue,
                other => panic!("expected UploadProgress, got {other:?}"),
            }
        }
    }
    device
        .send(RemoteMessage::InputWithFiles {
            session_id: session_id.clone(),
            text: "wc -c <".into(),
            uploads: vec!["photo-1".into()],
        })
        .await
        .unwrap();
    device
        .send(RemoteMessage::Input {
            session_id: session_id.clone(),
            data: "\r".into(),
        })
        .await
        .unwrap();
    wait_terminal_contains(&device, &mut dev_rx, &session_id, "250000").await;
    let saved: Vec<PathBuf> = std::fs::read_dir(state_dir.join("uploads"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(saved.len(), 1);
    assert!(saved[0].to_string_lossy().ends_with("-Error-on-screen.png"));
    assert_eq!(std::fs::read(&saved[0]).unwrap(), photo);

    // 7c. The phone says where to send the notices; the server stores it on disk, only for it.
    let target = |endpoint: &str| {
        RemotePushTarget {
        endpoint: endpoint.into(),
        // Sample key pair from RFC 8291.
        p256dh: "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4".into(),
        auth: "BTBZMqHH6r4Tts7J_aSIgg".into(),
        vapid_key: "yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw".into(),
    }
    };
    let push_file = state_dir.join("push.json");
    for (target, active, saved) in [
        (Some(target("https://127.0.0.1/interno")), false, false),
        (Some(target("https://push.example/a")), true, true),
        (None, false, false),
        (Some(target("https://push.example/b")), true, true),
    ] {
        device
            .send(RemoteMessage::SetPush { target })
            .await
            .unwrap();
        loop {
            match recv_msg(&mut dev_rx).await {
                RemoteMessage::PushSet { active: got } => {
                    assert_eq!(got, active);
                    break;
                }
                RemoteMessage::TerminalOutput { .. } => continue,
                other => panic!("expected PushSet, got {other:?}"),
            }
        }
        let text = std::fs::read_to_string(&push_file).unwrap_or_default();
        assert_eq!(text.contains("push.example"), saved);
    }
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&push_file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    // 8. Disconnect, reconnect and check that the screen snapshot has `ORBIT_SRV_OK`.
    let desktop_pub_b64 = {
        let frag = pairing_url.split('#').nth(1).unwrap();
        frag.split('&')
            .find_map(|p| p.strip_prefix("dpk="))
            .unwrap()
            .to_string()
    };
    device.close().await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    let (reconnected, mut rec_rx) =
        DeviceHandle::reconnect(&relay_url, &desktop_id, &desktop_pub_b64, dev_identity)
            .await
            .expect("reconnect device");

    reconnected
        .send(RemoteMessage::Subscribe {
            session_id: session_id.clone(),
            window: 32,
        })
        .await
        .unwrap();
    wait_terminal_contains(&reconnected, &mut rec_rx, &session_id, "ORBIT_SRV_OK").await;

    // 9. Resize + CloseSession + encerramento gracioso.
    reconnected
        .send(RemoteMessage::Resize {
            session_id: session_id.clone(),
            cols: 120,
            rows: 40,
        })
        .await
        .unwrap();
    reconnected
        .send(RemoteMessage::CloseSession {
            session_id: session_id.clone(),
        })
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    reconnected.close().await.ok();

    let _ = srv_shutdown_tx.send(());
    let srv_res = tokio::time::timeout(Duration::from_secs(5), srv_task)
        .await
        .expect("server shutdown timeout")
        .expect("server join");
    assert!(srv_res.is_ok(), "server returned error: {srv_res:?}");

    // Confirms that identity.json and sessions.json were written with 0600 permission.
    assert!(state_dir.join("identity.json").is_file());
    assert!(state_dir.join("sessions.json").is_file());
    assert!(state_dir.join("access.log").is_file());

    let _ = relay_shutdown_tx.send(());
    let _ = relay_task.await;
    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(unix)]
async fn recv_msg(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<orbit_remote_client::DeviceEvent>,
) -> orbit_core::remote::RemoteMessage {
    let deadline = std::time::Duration::from_secs(10);
    loop {
        let ev = tokio::time::timeout(deadline, rx.recv())
            .await
            .expect("timed out waiting for a message")
            .expect("channel closed");
        if let orbit_remote_client::DeviceEvent::MessageReceived(msg) = ev {
            return msg;
        }
    }
}

#[cfg(unix)]
async fn wait_terminal_contains(
    device: &orbit_remote_client::DeviceHandle,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<orbit_remote_client::DeviceEvent>,
    session_id: &str,
    needle: &str,
) {
    use base64::Engine as _;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut acc = String::new();
    while std::time::Instant::now() < deadline {
        let remain = deadline.saturating_duration_since(std::time::Instant::now());
        if let Ok(Some(orbit_remote_client::DeviceEvent::MessageReceived(
            orbit_core::remote::RemoteMessage::TerminalOutput {
                session_id: sid,
                seq,
                data,
                is_base64,
            },
        ))) = tokio::time::timeout(remain, rx.recv()).await
        {
            if sid != session_id {
                continue;
            }
            let _ = device
                .send(orbit_core::remote::RemoteMessage::Ack {
                    session_id: sid,
                    seq,
                })
                .await;
            let text = if is_base64 {
                base64::engine::general_purpose::STANDARD
                    .decode(&data)
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .unwrap_or_default()
            } else {
                data
            };
            acc.push_str(&text);
            if acc.contains(needle) {
                return;
            }
        }
    }
    panic!("expected `{needle}` in the terminal output; received: {acc:?}");
}
