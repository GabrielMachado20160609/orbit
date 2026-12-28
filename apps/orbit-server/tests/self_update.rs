//! End-to-end Linux integration tests for `orbit-server` remote self-update.
//!
//! Uses a custom harness (`harness = false`) so this test binary can act both as the test runner
//! and as the real `orbit-server` executable that replaces itself via `exec()` in place. A test-
//! only `UpdateOptions` feeds a local signed release directory (`orbit_update::testing`) — no
//! environment variable backdoors exist in release builds.

#[cfg(not(target_os = "linux"))]
fn main() {
    println!("self_update integration tests run on Linux only");
}

#[cfg(target_os = "linux")]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version") => linux::cmd_version(),
        Some("check-config") => linux::cmd_check_config(&args[1..]),
        Some("serve") => linux::cmd_serve(&args[1..]),
        _ => linux::run_tests(),
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use base64::Engine as _;
    use orbit_core::remote::{
        capabilities, error_codes, RemoteMessage, SelfUpdatePhase, SelfUpdateStatus,
        PROTOCOL_VERSION,
    };
    use orbit_relay::{RelayConfig, RelayServer};
    use orbit_remote_client::{DeviceEvent, DeviceHandle, DeviceIdentity};
    use orbit_server::config::{check_config, ServerConfig};
    use orbit_server::control::{send_control, ControlRequest, ControlResponse};
    use orbit_server::self_update::{self, UpdateOptions};
    use orbit_server::server::{run_server, wait_for_shutdown_signal, RunOptions, RunOutcome};
    use orbit_update::testing::{updater_from_dir, Signer, TempDir};
    use orbit_update::AssetTarget;
    use tokio::sync::oneshot;

    const SLOT_LEN: usize = 48;

    /// Fixed-length identity embedded in this test binary. Copies patch these 48 bytes in-place to
    /// impersonate newer versions or faulty binaries while staying valid ELF executables.
    #[used]
    static IDENTITY_SLOT: [u8; SLOT_LEN] =
        *b"ORBIT_SELF_UPDATE_SLOT:0.104.0:normal\0\0\0\0\0\0\0\0\0\0\0";

    fn slot_prefix() -> String {
        // Split so the full prefix does not appear as a second literal in the binary.
        format!("{}{}", "ORBIT_SELF_UPDATE_", "SLOT:")
    }

    fn current_identity() -> (String, String) {
        // Read through black_box so the compiler loads the bytes from memory instead of folding
        // the static initializer.
        let slot: &[u8; SLOT_LEN] = std::hint::black_box(&IDENTITY_SLOT);
        let text = std::str::from_utf8(slot)
            .expect("valid utf-8 identity slot")
            .trim_end_matches('\0');
        let prefix = slot_prefix();
        let rest = text
            .strip_prefix(&prefix)
            .expect("identity slot starts with prefix");
        let (version, mode) = rest
            .split_once(':')
            .expect("identity slot has version:mode");
        (version.to_string(), mode.to_string())
    }

    fn make_slot(version: &str, mode: &str) -> [u8; SLOT_LEN] {
        let mut buf = [0u8; SLOT_LEN];
        let text = format!("{}{version}:{mode}", slot_prefix());
        assert!(text.len() <= SLOT_LEN, "slot too long: {text}");
        buf[..text.len()].copy_from_slice(text.as_bytes());
        buf
    }

    fn base_binary() -> Vec<u8> {
        // Debug test binaries with full DWARF info can exceed the 256 MiB download cap; stripping
        // debug sections keeps a valid native ELF with IDENTITY_SLOT intact and speeds up hashing.
        static BASE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        BASE.get_or_init(|| {
            let tmp = TempDir::new();
            let copy = tmp.path().join("base-bin");
            fs::copy(std::env::current_exe().unwrap(), &copy).unwrap();
            let _ = Command::new("strip")
                .args(["--strip-debug"])
                .arg(&copy)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            fs::read(&copy).unwrap()
        })
        .clone()
    }

    fn patched_binary(version: &str, mode: &str) -> Vec<u8> {
        let mut bytes = base_binary();
        let needle = make_slot("0.104.0", "normal");
        let replacement = make_slot(version, mode);
        let positions: Vec<usize> = bytes
            .windows(SLOT_LEN)
            .enumerate()
            .filter_map(|(idx, window)| (window == needle).then_some(idx))
            .collect();
        assert_eq!(
            positions.len(),
            1,
            "expected exactly one identity slot in test binary, found {}",
            positions.len()
        );
        let pos = positions[0];
        bytes[pos..pos + SLOT_LEN].copy_from_slice(&replacement);
        bytes
    }

    pub fn cmd_version() {
        let (version, mode) = current_identity();
        if mode == "bad_version" {
            println!("broken-binary 0.0.0");
            std::process::exit(1);
        }
        println!("orbit-server {version}");
    }

    pub fn cmd_check_config(args: &[String]) {
        let config_path = flag_value(args, "--config")
            .map(PathBuf::from)
            .expect("missing --config");
        if check_config(&config_path).is_err() {
            std::process::exit(1);
        }
    }

    pub fn cmd_serve(args: &[String]) {
        let (version, mode) = current_identity();
        let config_path = PathBuf::from(flag_value(args, "--config").expect("missing --config"));
        let state_dir =
            PathBuf::from(flag_value(args, "--state-dir").expect("missing --state-dir"));
        let socket_path = PathBuf::from(flag_value(args, "--socket").expect("missing --socket"));
        let releases_dir =
            PathBuf::from(flag_value(args, "--releases").expect("missing --releases"));

        let exe = std::env::current_exe().expect("current_exe");
        let boot = match self_update::boot(&state_dir, &exe, &version) {
            Some(boot) => boot,
            None => {
                let err = self_update::exec_again(&exe);
                eprintln!("rollback exec failed: {err}");
                std::process::exit(75);
            }
        };

        if mode == "crash" {
            // Simulate a broken new binary crashing after boot before confirming.
            std::process::exit(1);
        }

        let updater = if releases_dir.join("key.asc").is_file() {
            updater_from_dir(&releases_dir)
        } else {
            Signer::generate().updater_without_releases()
        };
        let config = ServerConfig::load(&config_path).expect("load server config");
        let update = UpdateOptions {
            exe: exe.clone(),
            config_path,
            allowed: !orbit_update::remote_update_disabled(),
            container: false,
            helper: None,
            target: AssetTarget::server(),
            current_version: version,
            updater,
            boot,
        };

        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let outcome = rt.block_on(async move {
            let (tx, rx) = oneshot::channel();
            tokio::spawn(async move {
                wait_for_shutdown_signal().await;
                let _ = tx.send(());
            });
            run_server(
                RunOptions {
                    config,
                    state_dir,
                    socket_path,
                    skip_root_check: true,
                    update: Some(update),
                },
                rx,
            )
            .await
            .expect("run_server failed")
        });

        if outcome == RunOutcome::Restart {
            let err = self_update::exec_again(&exe);
            eprintln!("restart exec failed: {err}");
            std::process::exit(75);
        }
    }

    fn flag_value(args: &[String], flag: &str) -> Option<String> {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .cloned()
    }

    struct ChildGuard(Option<Child>);

    impl ChildGuard {
        fn new(child: Child) -> Self {
            Self(Some(child))
        }

        fn id(&self) -> u32 {
            self.0.as_ref().unwrap().id()
        }

        fn try_wait(&mut self) -> Option<std::process::ExitStatus> {
            self.0.as_mut().unwrap().try_wait().unwrap()
        }

        fn wait(&mut self) -> std::process::ExitStatus {
            self.0.as_mut().unwrap().wait().unwrap()
        }

        fn stop(&mut self) {
            if let Some(mut child) = self.0.take() {
                if child.try_wait().ok().flatten().is_none() {
                    let pid = child.id() as i32;
                    let _ = rustix::process::kill_process(
                        rustix::process::Pid::from_raw(pid).unwrap(),
                        rustix::process::Signal::TERM,
                    );
                    let deadline = Instant::now() + Duration::from_secs(5);
                    while Instant::now() < deadline {
                        if child.try_wait().ok().flatten().is_some() {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
    }

    impl Drop for ChildGuard {
        fn drop(&mut self) {
            self.stop();
        }
    }

    struct Harness {
        _dir: TempDir,
        bin_path: PathBuf,
        config_path: PathBuf,
        state_dir: PathBuf,
        socket_path: PathBuf,
        releases_dir: PathBuf,
        relay_url: String,
        relay_shutdown: Option<oneshot::Sender<()>>,
        relay_task: Option<tokio::task::JoinHandle<()>>,
    }

    impl Harness {
        async fn new() -> Self {
            let dir = TempDir::new();
            let bin_dir = dir.path().join("bin");
            let ws_dir = dir.path().join("project");
            let state_dir = dir.path().join("state");
            let releases_dir = dir.path().join("releases");
            fs::create_dir_all(&bin_dir).unwrap();
            fs::create_dir_all(&ws_dir).unwrap();
            fs::create_dir_all(&state_dir).unwrap();
            fs::create_dir_all(&releases_dir).unwrap();

            let bin_path = bin_dir.join("orbit-server");
            fs::write(&bin_path, base_binary()).unwrap();
            fs::set_permissions(&bin_path, fs::Permissions::from_mode(0o755)).unwrap();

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
            .expect("bind local relay");
            let relay_url = format!("http://{}", relay.local_addr);
            let (relay_shutdown_tx, relay_shutdown_rx) = oneshot::channel::<()>();
            let relay_task = tokio::spawn(async move {
                let _ = relay
                    .serve_with_shutdown(async move {
                        let _ = relay_shutdown_rx.await;
                    })
                    .await;
            });

            let config_path = dir.path().join("config.toml");
            let config_toml = format!(
                "relay_url = {:?}\n\
                 server_name = \"Self-Update Test\"\n\
                 allowed_roots = [{:?}]\n\
                 default_shell = \"/bin/sh\"\n\n\
                 [[workspace]]\n\
                 name = \"demo\"\n\
                 path = {:?}\n",
                relay_url,
                dir.path(),
                ws_dir,
            );
            fs::write(&config_path, config_toml).unwrap();

            let socket_path = dir.path().join("orbit-server.sock");
            Self {
                _dir: dir,
                bin_path,
                config_path,
                state_dir,
                socket_path,
                releases_dir,
                relay_url,
                relay_shutdown: Some(relay_shutdown_tx),
                relay_task: Some(relay_task),
            }
        }

        fn publish_release(&self, version: &str, mode: &str) -> Vec<u8> {
            let target = AssetTarget::server().expect("linux server target");
            let binary = patched_binary(version, mode);
            let signer = Signer::generate();
            signer
                .release(version, target, &binary)
                .write_to(&self.releases_dir);
            binary
        }

        fn spawn_server(&self, extra_env: &[(&str, &str)]) -> ChildGuard {
            let mut cmd = Command::new(&self.bin_path);
            cmd.arg("serve")
                .arg("--config")
                .arg(&self.config_path)
                .arg("--state-dir")
                .arg(&self.state_dir)
                .arg("--socket")
                .arg(&self.socket_path)
                .arg("--releases")
                .arg(&self.releases_dir)
                .env_remove(orbit_update::DISABLE_CHECK_ENV)
                .env_remove(orbit_update::DISABLE_REMOTE_ENV)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::inherit());
            for (k, v) in extra_env {
                cmd.env(k, v);
            }
            ChildGuard::new(cmd.spawn().expect("spawn test server"))
        }

        async fn wait_status(&self, expected_version: &str) {
            let deadline = Instant::now() + Duration::from_secs(15);
            while Instant::now() < deadline {
                if let Ok(ControlResponse::Status {
                    connected_to_relay: true,
                    version,
                    ..
                }) = send_control(&self.socket_path, ControlRequest::Status).await
                {
                    if version == expected_version {
                        return;
                    }
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("timed out waiting for server version {expected_version}");
        }

        async fn pair(
            &self,
        ) -> (
            DeviceHandle,
            String,
            String,
            DeviceIdentity,
            tokio::sync::mpsc::UnboundedReceiver<DeviceEvent>,
        ) {
            let pairing_url = match send_control(&self.socket_path, ControlRequest::Pair)
                .await
                .expect("pair via control socket")
            {
                ControlResponse::Pair { pairing_url, .. } => {
                    let frag = pairing_url.split('#').nth(1).unwrap();
                    format!("{}/pair#{frag}", self.relay_url)
                }
                other => panic!("expected Pair, got {other:?}"),
            };
            let desktop_pub_b64 = pairing_url
                .split('#')
                .nth(1)
                .unwrap()
                .split('&')
                .find_map(|p| p.strip_prefix("dpk="))
                .unwrap()
                .to_string();
            let identity = DeviceIdentity::generate();
            let (device, desktop_id, rx) =
                DeviceHandle::pair_with_url(&pairing_url, identity.clone(), "Phone Test")
                    .await
                    .expect("pair device");
            (device, desktop_id, desktop_pub_b64, identity, rx)
        }

        async fn shutdown(mut self) {
            if let Some(tx) = self.relay_shutdown.take() {
                let _ = tx.send(());
            }
            if let Some(task) = self.relay_task.take() {
                let _ = task.await;
            }
        }
    }

    async fn recv_msg(rx: &mut tokio::sync::mpsc::UnboundedReceiver<DeviceEvent>) -> RemoteMessage {
        let deadline = Duration::from_secs(15);
        loop {
            let ev = tokio::time::timeout(deadline, rx.recv())
                .await
                .expect("timeout waiting for RemoteMessage")
                .expect("device channel closed");
            if let DeviceEvent::MessageReceived(msg) = ev {
                return msg;
            }
        }
    }

    async fn send_hello(
        device: &DeviceHandle,
        rx: &mut tokio::sync::mpsc::UnboundedReceiver<DeviceEvent>,
    ) -> (Option<String>, Vec<String>) {
        device
            .send(RemoteMessage::Hello {
                version: PROTOCOL_VERSION,
                device_name: "Phone Test".into(),
                capabilities: Vec::new(),
                app_version: None,
                host_kind: None,
            })
            .await
            .unwrap();
        match recv_msg(rx).await {
            RemoteMessage::Hello {
                app_version,
                capabilities,
                ..
            } => (app_version, capabilities),
            other => panic!("expected Hello, got {other:?}"),
        }
    }

    async fn wait_self_update_phase(
        rx: &mut tokio::sync::mpsc::UnboundedReceiver<DeviceEvent>,
        predicate: impl Fn(&SelfUpdateStatus) -> bool,
    ) -> SelfUpdateStatus {
        // Verifying hashes the whole debug test binary, which is slow on a loaded machine.
        let deadline = Instant::now() + Duration::from_secs(90);
        let mut seen = Vec::new();
        while Instant::now() < deadline {
            let remain = deadline.saturating_duration_since(Instant::now());
            match tokio::time::timeout(remain, rx.recv()).await {
                Ok(Some(DeviceEvent::MessageReceived(RemoteMessage::SelfUpdate { status }))) => {
                    if predicate(&status) {
                        return status;
                    }
                    seen.push(status.phase);
                }
                Ok(Some(_)) => continue,
                Ok(None) => break,
                Err(_) => break,
            }
        }
        panic!("timed out waiting for self-update phase; saw {seen:?}");
    }

    async fn wait_terminal_contains(
        device: &DeviceHandle,
        rx: &mut tokio::sync::mpsc::UnboundedReceiver<DeviceEvent>,
        session_id: &str,
        needle: &str,
    ) {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut acc = String::new();
        while Instant::now() < deadline {
            let remain = deadline.saturating_duration_since(Instant::now());
            if let Ok(Some(DeviceEvent::MessageReceived(RemoteMessage::TerminalOutput {
                session_id: sid,
                seq,
                data,
                is_base64,
            }))) = tokio::time::timeout(remain, rx.recv()).await
            {
                if sid != session_id {
                    continue;
                }
                let _ = device
                    .send(RemoteMessage::Ack {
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
        panic!("expected `{needle}` in terminal output; got {acc:?}");
    }

    /// Full in-place update of a real Linux process:
    /// same PID after exec(), new version on control socket & Hello, session restored, socket
    /// recreated, and `update-pending.json` cleared once relay reconnects.
    async fn test_in_place_update_same_pid_restores_session_and_socket() {
        let harness = Harness::new().await;
        harness.publish_release("0.105.0", "normal");

        let mut child = harness.spawn_server(&[]);
        let original_pid = child.id();
        harness.wait_status("0.104.0").await;

        let (device, desktop_id, desktop_pub_b64, identity, mut rx) = harness.pair().await;
        let (app_version, caps) = send_hello(&device, &mut rx).await;
        assert_eq!(app_version.as_deref(), Some("0.104.0"));
        assert!(caps.iter().any(|c| c == capabilities::REMOTE_UPDATE));

        // Open a shell session and write a marker so we can verify session restoration after exec.
        device.send(RemoteMessage::ListWorkspaces).await.unwrap();
        let ws_id = match recv_msg(&mut rx).await {
            RemoteMessage::Workspaces { workspaces } => workspaces[0].id.clone(),
            other => panic!("expected Workspaces, got {other:?}"),
        };
        device
            .send(RemoteMessage::OpenShell {
                workspace_id: ws_id,
                cols: Some(100),
                rows: Some(30),
            })
            .await
            .unwrap();
        let session_id = loop {
            match recv_msg(&mut rx).await {
                RemoteMessage::SessionOpened { session_id } => break session_id,
                RemoteMessage::Workspaces { .. } => continue,
                other => panic!("expected SessionOpened, got {other:?}"),
            }
        };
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
                data: "echo ORBIT_SURVIVED_EXEC\n".into(),
            })
            .await
            .unwrap();
        wait_terminal_contains(&device, &mut rx, &session_id, "ORBIT_SURVIVED_EXEC").await;

        // Check and start the update.
        device.send(RemoteMessage::CheckSelfUpdate).await.unwrap();
        let available =
            wait_self_update_phase(&mut rx, |s| s.phase == SelfUpdatePhase::Available).await;
        assert_eq!(available.current_version, "0.104.0");
        assert_eq!(available.target_version.as_deref(), Some("0.105.0"));

        device
            .send(RemoteMessage::StartSelfUpdate {
                interrupt_sessions: true,
            })
            .await
            .unwrap();
        let restarting =
            wait_self_update_phase(&mut rx, |s| s.phase == SelfUpdatePhase::Restarting).await;
        assert_eq!(restarting.target_version.as_deref(), Some("0.105.0"));

        // Wait for the updated binary to come up on the recreated control socket.
        harness.wait_status("0.105.0").await;

        // Same PID: exec() replaced the process image in place without exiting.
        assert!(
            child.try_wait().is_none(),
            "server child exited instead of exec()-ing in place"
        );
        assert_eq!(child.id(), original_pid);
        assert!(Path::new(&format!("/proc/{original_pid}")).exists());

        // Pending marker must be cleared once the new version confirms by connecting to the relay.
        let deadline = Instant::now() + Duration::from_secs(5);
        while harness.state_dir.join("update-pending.json").exists() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            !harness.state_dir.join("update-pending.json").exists(),
            "update-pending.json was not cleared after relay connection"
        );
        assert!(harness
            .bin_path
            .with_file_name("orbit-server.previous")
            .is_file());

        // Reconnect and verify Hello reports 0.105.0 and the previous session was restored.
        device.close().await.ok();
        let (reconnected, mut rec_rx) =
            DeviceHandle::reconnect(&harness.relay_url, &desktop_id, &desktop_pub_b64, identity)
                .await
                .expect("reconnect after update");
        let (new_version, new_caps) = send_hello(&reconnected, &mut rec_rx).await;
        assert_eq!(new_version.as_deref(), Some("0.105.0"));
        assert!(new_caps.iter().any(|c| c == capabilities::REMOTE_UPDATE));

        reconnected
            .send(RemoteMessage::ListWorkspaces)
            .await
            .unwrap();
        let restored_sessions = match recv_msg(&mut rec_rx).await {
            RemoteMessage::Workspaces { workspaces } => workspaces[0].sessions.clone(),
            other => panic!("expected Workspaces, got {other:?}"),
        };
        assert!(
            restored_sessions.iter().any(|s| s.id == session_id),
            "expected session {session_id} to be restored; got {restored_sessions:?}"
        );
        reconnected
            .send(RemoteMessage::Subscribe {
                session_id: session_id.clone(),
                window: 32,
            })
            .await
            .unwrap();
        wait_terminal_contains(
            &reconnected,
            &mut rec_rx,
            &session_id,
            "ORBIT_SURVIVED_EXEC",
        )
        .await;

        reconnected.close().await.ok();
        child.stop();
        harness.shutdown().await;
    }

    /// A binary that fails `--version` is rejected during preflight and never replaces the
    /// installed executable.
    async fn test_preflight_failure_never_installs_binary() {
        let harness = Harness::new().await;
        harness.publish_release("0.105.0", "bad_version");
        let original_bytes = fs::read(&harness.bin_path).unwrap();

        let mut child = harness.spawn_server(&[]);
        harness.wait_status("0.104.0").await;

        let (device, _, _, _, mut rx) = harness.pair().await;
        send_hello(&device, &mut rx).await;

        device.send(RemoteMessage::CheckSelfUpdate).await.unwrap();
        wait_self_update_phase(&mut rx, |s| s.phase == SelfUpdatePhase::Available).await;

        device
            .send(RemoteMessage::StartSelfUpdate {
                interrupt_sessions: true,
            })
            .await
            .unwrap();
        let failed = wait_self_update_phase(&mut rx, |s| {
            matches!(s.phase, SelfUpdatePhase::Failed { .. })
        })
        .await;
        assert_eq!(
            failed.phase,
            SelfUpdatePhase::Failed {
                code: "install".into()
            }
        );

        // Installed binary is untouched and the original server keeps running.
        assert_eq!(fs::read(&harness.bin_path).unwrap(), original_bytes);
        assert!(!harness.state_dir.join("update-pending.json").exists());
        assert!(!harness
            .bin_path
            .with_file_name("orbit-server.previous")
            .exists());
        harness.wait_status("0.104.0").await;

        device.close().await.ok();
        child.stop();
        harness.shutdown().await;
    }

    /// A binary that passes `--version` and `check-config` but crashes after boot rolls back to
    /// the previous version on the third unconfirmed boot and reports `rolled_back`.
    async fn test_crashing_update_rolls_back_and_reports_rolled_back() {
        let harness = Harness::new().await;
        harness.publish_release("0.105.0", "crash");
        let original_bytes = fs::read(&harness.bin_path).unwrap();

        let mut child = harness.spawn_server(&[]);
        harness.wait_status("0.104.0").await;

        let (device, desktop_id, desktop_pub_b64, identity, mut rx) = harness.pair().await;
        send_hello(&device, &mut rx).await;

        device.send(RemoteMessage::CheckSelfUpdate).await.unwrap();
        wait_self_update_phase(&mut rx, |s| s.phase == SelfUpdatePhase::Available).await;

        device
            .send(RemoteMessage::StartSelfUpdate {
                interrupt_sessions: true,
            })
            .await
            .unwrap();
        wait_self_update_phase(&mut rx, |s| s.phase == SelfUpdatePhase::Restarting).await;
        device.close().await.ok();

        // Boot 1 (via exec() from 0.104.0): 0.105.0 boots and crashes immediately.
        let status1 = child.wait();
        assert!(!status1.success(), "expected crashing 0.105.0 on boot 1");

        // Boot 2 (simulated supervisor restart): 0.105.0 crashes again.
        let mut child2 = harness.spawn_server(&[]);
        let status2 = child2.wait();
        assert!(!status2.success(), "expected crashing 0.105.0 on boot 2");

        // Boot 3: boot() hits MAX_UNCONFIRMED_BOOTS, restores 0.104.0 and exec()s it in place.
        let mut child3 = harness.spawn_server(&[]);
        harness.wait_status("0.104.0").await;
        assert_eq!(fs::read(&harness.bin_path).unwrap(), original_bytes);

        let (reconnected, mut rec_rx) =
            DeviceHandle::reconnect(&harness.relay_url, &desktop_id, &desktop_pub_b64, identity)
                .await
                .expect("reconnect after rollback");
        let (version, _) = send_hello(&reconnected, &mut rec_rx).await;
        assert_eq!(version.as_deref(), Some("0.104.0"));

        reconnected
            .send(RemoteMessage::CheckSelfUpdate)
            .await
            .unwrap();
        let rolled_back = wait_self_update_phase(&mut rec_rx, |s| {
            matches!(s.phase, SelfUpdatePhase::Failed { .. })
        })
        .await;
        assert_eq!(
            rolled_back.phase,
            SelfUpdatePhase::Failed {
                code: "rolled_back".into()
            }
        );

        reconnected.close().await.ok();
        child3.stop();
        harness.shutdown().await;
    }

    /// Either opt-out variable removes the `remote_update` capability and refuses requests.
    async fn test_opt_out_hides_capability_and_refuses_update() {
        for var in [
            orbit_update::DISABLE_REMOTE_ENV,
            orbit_update::DISABLE_CHECK_ENV,
        ] {
            let harness = Harness::new().await;
            let mut child = harness.spawn_server(&[(var, "1")]);
            harness.wait_status("0.104.0").await;

            let (device, _, _, _, mut rx) = harness.pair().await;
            let (_, caps) = send_hello(&device, &mut rx).await;
            assert!(
                !caps.iter().any(|c| c == capabilities::REMOTE_UPDATE),
                "{var} must hide remote_update capability"
            );

            device.send(RemoteMessage::CheckSelfUpdate).await.unwrap();
            match recv_msg(&mut rx).await {
                RemoteMessage::Error { code, .. } => {
                    assert_eq!(code, error_codes::REMOTE_UPDATE_DISABLED, "{var}");
                }
                other => panic!("{var}: expected disabled error, got {other:?}"),
            }

            device.close().await.ok();
            child.stop();
            harness.shutdown().await;
        }
    }

    pub fn run_tests() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            println!("running test_in_place_update_same_pid_restores_session_and_socket ...");
            test_in_place_update_same_pid_restores_session_and_socket().await;
            println!("ok");

            println!("running test_preflight_failure_never_installs_binary ...");
            test_preflight_failure_never_installs_binary().await;
            println!("ok");

            println!("running test_crashing_update_rolls_back_and_reports_rolled_back ...");
            test_crashing_update_rolls_back_and_reports_rolled_back().await;
            println!("ok");

            println!("running test_opt_out_hides_capability_and_refuses_update ...");
            test_opt_out_hides_capability_and_refuses_update().await;
            println!("ok");
        });
        println!("self_update integration tests: 4 passed; 0 failed");
    }
}
