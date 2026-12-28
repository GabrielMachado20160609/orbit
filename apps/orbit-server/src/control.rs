//! Local control over a Unix socket (`$RUNTIME_DIRECTORY/orbit-server.sock`, permission 0600).
//!
//! The `pair`, `devices`, `revoke`, `status` and `log` subcommands talk to the running server over
//! this local socket (same user only). No TCP port is opened.

use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use orbit_remote_client::PairedDevice;
use qrcode::{Color as QrColor, EcLevel, QrCode};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::watch;

use crate::security::AccessLogTail;

/// Request sent by the local CLI to the `orbit-server run` daemon.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum ControlRequest {
    Pair,
    Devices,
    Revoke {
        device_id: String,
    },
    Status,
    Log {
        lines: usize,
        /// `log --follow`: after the last `lines`, the server keeps the connection open and sends
        /// one `Log` response per batch of new `access.log` lines, until the client disconnects or
        /// the server stops. Absent (old client) means `false`, a single response; an old server
        /// ignores the field and replies only once.
        #[serde(default)]
        follow: bool,
    },
}

/// Response returned by the `orbit-server run` daemon to the local CLI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControlResponse {
    Pair {
        code: String,
        pairing_url: String,
        expires_at: DateTime<Utc>,
    },
    Devices {
        devices: Vec<PairedDevice>,
        connected: Vec<String>,
    },
    Ok {
        message: String,
    },
    Status {
        server_name: String,
        relay_url: String,
        desktop_id: String,
        connected_to_relay: bool,
        workspaces: usize,
        sessions: usize,
        connected_devices: usize,
        uptime_secs: u64,
        #[serde(default)]
        queue_waiting: usize,
        /// Why the request queue stopped (`asked`, `restored`, `interrupted`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        queue_pause: Option<String>,
        /// Version of the running server, which may differ from the one of the installed file.
        /// `apply-update` waits for it. Not part of `status --json`, whose fields are fixed.
        #[serde(default)]
        version: String,
    },
    Log {
        lines: Vec<String>,
    },
    Error {
        message: String,
    },
}

/// Version of the JSON schema emitted by `orbit-server status --json`.
///
/// The schema is stable within a version: new fields only come with a bump here, and no field
/// carries a secret (no key, token, pairing code or credential). Scripts should check this number
/// before trusting the other fields.
pub const STATUS_JSON_SCHEMA_VERSION: u32 = 1;

/// Output of `orbit-server status --json`: the same data as the text status, with the same field
/// names as the control response.
///
/// `relay_url` is sanitized (no userinfo, query or fragment, where a token could be embedded in the
/// configuration by mistake) and `queue_pause` is always present (`null` when the queue is not
/// paused), so that the set of fields does not vary between runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusReport {
    pub schema_version: u32,
    pub server_name: String,
    pub relay_url: String,
    pub desktop_id: String,
    pub connected_to_relay: bool,
    pub workspaces: usize,
    pub sessions: usize,
    pub connected_devices: usize,
    pub queue_waiting: usize,
    pub queue_pause: Option<String>,
    pub uptime_secs: u64,
}

impl StatusReport {
    /// Converts the status control response; `None` for any other response (the caller treats it as
    /// unexpected, without dumping the content).
    pub fn from_response(resp: &ControlResponse) -> Option<Self> {
        match resp {
            ControlResponse::Status {
                server_name,
                relay_url,
                desktop_id,
                connected_to_relay,
                workspaces,
                sessions,
                connected_devices,
                uptime_secs,
                queue_waiting,
                queue_pause,
                version: _,
            } => Some(Self {
                schema_version: STATUS_JSON_SCHEMA_VERSION,
                server_name: server_name.clone(),
                relay_url: sanitize_relay_url(relay_url),
                desktop_id: desktop_id.clone(),
                connected_to_relay: *connected_to_relay,
                workspaces: *workspaces,
                sessions: *sessions,
                connected_devices: *connected_devices,
                queue_waiting: *queue_waiting,
                queue_pause: queue_pause.clone(),
                uptime_secs: *uptime_secs,
            }),
            _ => None,
        }
    }

    /// Serializes the report as a single JSON object (pretty-printed).
    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|e| format!("Failed to generate JSON: {e}"))
    }
}

/// Error output of `orbit-server status --json`: stdout is still a parseable JSON object even when
/// the server does not answer; the process still exits with a non-zero code and the message also
/// goes to stderr.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusErrorReport {
    pub schema_version: u32,
    pub error: String,
}

/// Serializes `message` in the `status --json` error format.
pub fn status_error_json(message: &str) -> String {
    let report = StatusErrorReport {
        schema_version: STATUS_JSON_SCHEMA_VERSION,
        error: message.to_string(),
    };
    // Serializing two strings does not fail; the fallback keeps stdout parseable.
    serde_json::to_string_pretty(&report)
        .unwrap_or_else(|_| "{\"schema_version\":1,\"error\":\"unknown error\"}".to_string())
}

/// Removes from the relay URL the parts that may carry a credential: userinfo
/// (`https://user:password@host`), query (`?token=...`) and fragment. Scheme, host, port and path
/// stay, as in the text status.
pub fn sanitize_relay_url(url: &str) -> String {
    let trimmed = url.trim();
    let end = trimmed.find(['?', '#']).unwrap_or(trimmed.len());
    let base = &trimmed[..end];
    let Some(scheme_end) = base.find("://") else {
        return base.to_string();
    };
    let (scheme, rest) = base.split_at(scheme_end + 3);
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let (authority, path) = rest.split_at(authority_end);
    let host = match authority.rfind('@') {
        Some(at) => &authority[at + 1..],
        None => authority,
    };
    format!("{scheme}{host}{path}")
}

/// Arguments accepted after `orbit-server status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusArgs {
    pub json: bool,
    pub socket_path: Option<PathBuf>,
}

/// Reads the arguments after `status`: `--json` and `--socket PATH`, in any order. An unknown
/// argument or `--socket` without a value is an error, so that a typo does not silently become a
/// text status.
pub fn parse_status_args(args: &[String]) -> Result<StatusArgs, String> {
    let mut parsed = StatusArgs {
        json: false,
        socket_path: None,
    };
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--json" => parsed.json = true,
            "--socket" => {
                let value = iter
                    .next()
                    .filter(|v| !v.starts_with("--"))
                    .ok_or_else(|| {
                        "Usage: orbit-server status [--json] [--socket PATH]".to_string()
                    })?;
                parsed.socket_path = Some(PathBuf::from(value));
            }
            other => {
                return Err(format!(
                    "Unknown argument for status: {other}. \
                     Usage: orbit-server status [--json] [--socket PATH]"
                ));
            }
        }
    }
    Ok(parsed)
}

/// Default initial lines of `log` (the server caps at 500).
pub const LOG_DEFAULT_LINES: usize = 50;
/// Cap of initial `log` lines, applied by the server.
pub const LOG_MAX_LINES: usize = 500;

const LOG_USAGE: &str = "Usage: orbit-server log [--lines N] [--follow] [--socket PATH]";

/// Arguments accepted after `orbit-server log`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogArgs {
    pub lines: usize,
    pub follow: bool,
    pub socket_path: Option<PathBuf>,
}

/// Reads the arguments after `log`: `--lines N`, `--follow`/`-f` and `--socket PATH`, in any order.
/// An unknown argument, or `--lines` without a value or not numeric, is a usage error (before, an
/// invalid `--lines` silently fell back to 50 and a typo in `--follow` followed nothing). `--lines
/// 0 --follow` shows only the new lines.
pub fn parse_log_args(args: &[String]) -> Result<LogArgs, String> {
    let mut parsed = LogArgs {
        lines: LOG_DEFAULT_LINES,
        follow: false,
        socket_path: None,
    };
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--follow" | "-f" => parsed.follow = true,
            "--lines" => {
                let value = iter.next().ok_or_else(|| LOG_USAGE.to_string())?;
                parsed.lines = value
                    .parse::<usize>()
                    .map_err(|_| format!("--lines expects an integer: {value}. {LOG_USAGE}"))?;
            }
            "--socket" => {
                let value = iter
                    .next()
                    .filter(|v| !v.starts_with("--"))
                    .ok_or_else(|| LOG_USAGE.to_string())?;
                parsed.socket_path = Some(PathBuf::from(value));
            }
            other => {
                return Err(format!("Unknown argument for log: {other}. {LOG_USAGE}"));
            }
        }
    }
    Ok(parsed)
}

/// Renders a URL as a compact QR code of Unicode blocks (`▀`, `▄`, `█`, ` `) using the `qrcode`
/// crate already in `Cargo.lock`.
pub fn render_unicode_qr(text: &str) -> Result<String, String> {
    let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::M)
        .map_err(|e| format!("Failed to generate the QR code: {e}"))?;
    let width = code.width();
    let quiet = 2usize;
    let total = width + quiet * 2;
    let is_dark = |x: usize, y: usize| -> bool {
        if x < quiet || y < quiet || x >= width + quiet || y >= width + quiet {
            return false;
        }
        code[(x - quiet, y - quiet)] == QrColor::Dark
    };
    let mut out = String::new();
    let mut y = 0;
    while y < total {
        for x in 0..total {
            let top = is_dark(x, y);
            let bottom = if y + 1 < total {
                is_dark(x, y + 1)
            } else {
                false
            };
            let ch = match (top, bottom) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            };
            out.push(ch);
        }
        out.push('\n');
        y += 2;
    }
    Ok(out)
}

/// Sends a command over the local Unix socket and returns the response.
#[cfg(unix)]
pub async fn send_control(
    socket_path: &Path,
    req: ControlRequest,
) -> Result<ControlResponse, String> {
    use tokio::net::UnixStream;

    let stream = UnixStream::connect(socket_path).await.map_err(|e| {
        format!(
            "Could not connect to {} ({e}). Is `orbit-server run` running?",
            socket_path.display()
        )
    })?;
    let (reader, mut writer) = stream.into_split();
    let mut line = serde_json::to_string(&req).map_err(|e| e.to_string())?;
    line.push('\n');
    writer
        .write_all(line.as_bytes())
        .await
        .map_err(|e| format!("Failed to send the command: {e}"))?;
    writer.shutdown().await.ok();

    let mut buf = String::new();
    let mut br = BufReader::new(reader);
    br.read_line(&mut buf)
        .await
        .map_err(|e| format!("Failed to read the server response: {e}"))?;
    if buf.trim().is_empty() {
        return Err("The server closed the connection without replying.".to_string());
    }
    serde_json::from_str(&buf).map_err(|e| format!("Invalid server response: {e}"))
}

#[cfg(not(unix))]
pub async fn send_control(
    _socket_path: &Path,
    _req: ControlRequest,
) -> Result<ControlResponse, String> {
    Err("orbit-server is only supported on Linux/Unix.".to_string())
}

/// Read interval of `access.log` in `log --follow` (server side).
pub const LOG_FOLLOW_POLL: Duration = Duration::from_millis(250);

/// Extracts the lines of a `log --follow` stream response. An unexpected response is not dumped (it
/// could carry a pairing code).
fn log_lines_from_response(line: &str) -> Result<Vec<String>, String> {
    match serde_json::from_str::<ControlResponse>(line)
        .map_err(|e| format!("Invalid server response: {e}"))?
    {
        ControlResponse::Log { lines } => Ok(lines),
        ControlResponse::Error { message } => Err(message),
        _ => Err("Unexpected server response.".to_string()),
    }
}

/// `log --follow` (client side): asks for the last `lines` lines and prints new ones as they arrive
/// over the control socket, until Ctrl-C (clean exit, code 0), the server stops (connection closed
/// after the first response) or stdout closes (e.g. `| head`). The write half stays open: closing
/// it is what tells the server that the client left.
#[cfg(unix)]
pub async fn follow_log(socket_path: &Path, lines: usize) -> Result<(), String> {
    use std::io::Write as _;
    use tokio::net::UnixStream;

    let stream = UnixStream::connect(socket_path).await.map_err(|e| {
        format!(
            "Could not connect to {} ({e}). Is `orbit-server run` running?",
            socket_path.display()
        )
    })?;
    let (reader, mut writer) = stream.into_split();
    let mut request = serde_json::to_string(&ControlRequest::Log {
        lines,
        follow: true,
    })
    .map_err(|e| e.to_string())?;
    request.push('\n');
    writer
        .write_all(request.as_bytes())
        .await
        .map_err(|e| format!("Failed to send the command: {e}"))?;

    let mut br = BufReader::new(reader);
    let mut received_any = false;
    loop {
        let mut buf = String::new();
        let read = tokio::select! {
            _ = tokio::signal::ctrl_c() => return Ok(()),
            read = br.read_line(&mut buf) => read,
        };
        let read = read.map_err(|e| format!("Failed to read the server response: {e}"))?;
        if read == 0 {
            // The server stopped (or is old and replied only once): clean end after the first
            // response; with none, it is an error.
            return if received_any {
                Ok(())
            } else {
                Err("The server closed the connection without replying.".to_string())
            };
        }
        if buf.trim().is_empty() {
            continue;
        }
        received_any = true;
        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        for line in log_lines_from_response(&buf)? {
            match writeln!(out, "{line}") {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => return Ok(()),
                Err(e) => return Err(format!("Failed to write to stdout: {e}")),
            }
        }
        match out.flush() {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => return Ok(()),
            Err(e) => return Err(format!("Failed to write to stdout: {e}")),
        }
    }
}

#[cfg(not(unix))]
pub async fn follow_log(_socket_path: &Path, _lines: usize) -> Result<(), String> {
    Err("orbit-server is only supported on Linux/Unix.".to_string())
}

/// `log --follow` (server side): sends the last `lines` lines of `access.log` at `log_path` and
/// then one batch per incremental read (`AccessLogTail`, with rotation/truncation), until the
/// client disconnects (EOF on the read half), the write fails or `stop` becomes `true` (server
/// shutdown). Runs in the connection task, outside the main loop, so it does not block the other
/// control commands.
pub async fn serve_log_follow<R, W>(
    mut reader: R,
    mut writer: W,
    log_path: &Path,
    lines: usize,
    poll_interval: Duration,
    mut stop: watch::Receiver<bool>,
) where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    async fn send<W: AsyncWrite + Unpin>(writer: &mut W, lines: Vec<String>) -> bool {
        let Ok(mut out) = serde_json::to_string(&ControlResponse::Log { lines }) else {
            return false;
        };
        out.push('\n');
        writer.write_all(out.as_bytes()).await.is_ok() && writer.flush().await.is_ok()
    }

    let (initial, mut tail) = AccessLogTail::open(log_path, lines.min(LOG_MAX_LINES));
    if !send(&mut writer, initial).await {
        return;
    }
    let mut probe = [0u8; 64];
    loop {
        tokio::select! {
            changed = stop.changed() => {
                if changed.is_err() || *stop.borrow() {
                    // Last batch (e.g. the `stop` line of the shutdown).
                    let new_lines = tail.poll();
                    if !new_lines.is_empty() {
                        send(&mut writer, new_lines).await;
                    }
                    return;
                }
            }
            _ = reader.read(&mut probe) => {
                // The client left (Ctrl-C closes the socket) or sent something outside the
                // protocol: stop following.
                return;
            }
            _ = tokio::time::sleep(poll_interval) => {
                let new_lines = tail.poll();
                if !new_lines.is_empty() && !send(&mut writer, new_lines).await {
                    return;
                }
            }
        }
    }
}

/// Opens the Unix control socket at `socket_path` with `0600` permission (same user only).
#[cfg(unix)]
pub fn bind_control_socket(socket_path: &Path) -> Result<tokio::net::UnixListener, String> {
    use std::os::unix::fs::PermissionsExt;

    if let Some(parent) = socket_path.parent() {
        crate::config::ensure_private_dir(parent).map_err(|e| {
            format!(
                "Failed to create the socket folder {}: {e}",
                parent.display()
            )
        })?;
    }
    if socket_path.exists() {
        let _ = std::fs::remove_file(socket_path);
    }
    let listener = tokio::net::UnixListener::bind(socket_path)
        .map_err(|e| format!("Failed to open socket {}: {e}", socket_path.display()))?;
    std::fs::set_permissions(socket_path, std::fs::Permissions::from_mode(0o600)).map_err(|e| {
        format!(
            "Failed to set 0600 on socket {}: {e}",
            socket_path.display()
        )
    })?;
    Ok(listener)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    fn status_response(relay_url: &str, queue_pause: Option<&str>) -> ControlResponse {
        ControlResponse::Status {
            server_name: "test-server".to_string(),
            relay_url: relay_url.to_string(),
            desktop_id: "desktop-123".to_string(),
            connected_to_relay: true,
            workspaces: 2,
            sessions: 3,
            connected_devices: 1,
            uptime_secs: 42,
            queue_waiting: 5,
            queue_pause: queue_pause.map(str::to_string),
            version: "0.105.0".to_string(),
        }
    }

    #[test]
    fn parses_status_args() {
        assert_eq!(
            parse_status_args(&args(&[])).unwrap(),
            StatusArgs {
                json: false,
                socket_path: None
            }
        );
        assert_eq!(
            parse_status_args(&args(&["--json"])).unwrap(),
            StatusArgs {
                json: true,
                socket_path: None
            }
        );
        // --socket and --json in any order; the socket value is not mistaken for the flag.
        for parts in [
            vec!["--socket", "/tmp/orbit.sock", "--json"],
            vec!["--json", "--socket", "/tmp/orbit.sock"],
        ] {
            assert_eq!(
                parse_status_args(&args(&parts)).unwrap(),
                StatusArgs {
                    json: true,
                    socket_path: Some(PathBuf::from("/tmp/orbit.sock"))
                }
            );
        }
        assert!(parse_status_args(&args(&["--jsn"])).is_err());
        assert!(parse_status_args(&args(&["--socket"])).is_err());
        assert!(parse_status_args(&args(&["--socket", "--json"])).is_err());
    }

    #[test]
    fn status_json_has_stable_field_set_without_secrets() {
        // Even with a credential embedded in relay_url by mistake, none of it may show up in the
        // output.
        let resp = status_response(
            "https://secret-user:secret-password@relay.example.com:8443/relay?token=secret-token#frag",
            Some("restored"),
        );
        let report = StatusReport::from_response(&resp).unwrap();
        let json = report.to_json().unwrap();
        for secret in ["secret-password", "secret-token", "secret-user"] {
            assert!(
                !json.contains(secret),
                "secret leaked into the JSON: {json}"
            );
        }

        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        let object = value.as_object().unwrap();
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "connected_devices",
                "connected_to_relay",
                "desktop_id",
                "queue_pause",
                "queue_waiting",
                "relay_url",
                "schema_version",
                "server_name",
                "sessions",
                "uptime_secs",
                "workspaces",
            ]
        );
        // No field name suggests a secret: if such a field is ever added, this test forces a review
        // of the schema first.
        for key in object.keys() {
            for forbidden in [
                "token",
                "secret",
                "password",
                "credential",
                "pairing",
                "code",
                "key",
                "auth",
            ] {
                assert!(
                    !key.contains(forbidden),
                    "suspicious field in the schema: {key}"
                );
            }
        }
        assert_eq!(value["schema_version"], STATUS_JSON_SCHEMA_VERSION);
        assert_eq!(value["relay_url"], "https://relay.example.com:8443/relay");
        assert_eq!(value["queue_pause"], "restored");
        assert_eq!(value["connected_to_relay"], true);
        assert_eq!(value["uptime_secs"], 42);

        // Round-trip: the emitted JSON parses back into the same report.
        let parsed: StatusReport = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, report);
    }

    #[test]
    fn status_json_queue_pause_is_always_present() {
        let report =
            StatusReport::from_response(&status_response("https://relay.example.com", None))
                .unwrap();
        let value: serde_json::Value = serde_json::from_str(&report.to_json().unwrap()).unwrap();
        assert!(value.as_object().unwrap().contains_key("queue_pause"));
        assert!(value["queue_pause"].is_null());
    }

    #[test]
    fn status_report_rejects_other_responses() {
        assert!(StatusReport::from_response(&ControlResponse::Error {
            message: "failed".to_string()
        })
        .is_none());
        assert!(StatusReport::from_response(&ControlResponse::Log { lines: vec![] }).is_none());
    }

    #[test]
    fn sanitizes_relay_url() {
        assert_eq!(
            sanitize_relay_url("https://relay.example.com"),
            "https://relay.example.com"
        );
        assert_eq!(
            sanitize_relay_url("wss://relay.example.com:8443/relay"),
            "wss://relay.example.com:8443/relay"
        );
        assert_eq!(
            sanitize_relay_url("https://u:p@relay.example.com/?token=x"),
            "https://relay.example.com/"
        );
        assert_eq!(
            sanitize_relay_url("https://relay.example.com#token=x"),
            "https://relay.example.com"
        );
        assert_eq!(
            sanitize_relay_url("relay.example.com?token=x"),
            "relay.example.com"
        );
    }

    #[test]
    fn status_error_json_is_parseable() {
        let value: serde_json::Value =
            serde_json::from_str(&status_error_json("no server")).unwrap();
        let mut keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["error", "schema_version"]);
        assert_eq!(value["schema_version"], STATUS_JSON_SCHEMA_VERSION);
        assert_eq!(value["error"], "no server");
    }

    #[test]
    fn parses_log_args() {
        assert_eq!(
            parse_log_args(&args(&[])).unwrap(),
            LogArgs {
                lines: LOG_DEFAULT_LINES,
                follow: false,
                socket_path: None
            }
        );
        for parts in [
            vec!["--lines", "10", "--follow"],
            vec!["-f", "--lines", "10"],
            vec!["--follow", "--socket", "/tmp/orbit.sock", "--lines", "10"],
        ] {
            let parsed = parse_log_args(&args(&parts)).unwrap();
            assert_eq!(parsed.lines, 10);
            assert!(parsed.follow);
        }
        assert_eq!(
            parse_log_args(&args(&["--socket", "/tmp/orbit.sock"]))
                .unwrap()
                .socket_path,
            Some(PathBuf::from("/tmp/orbit.sock"))
        );
        // --lines 0 --follow: only new lines.
        assert_eq!(
            parse_log_args(&args(&["--lines", "0", "-f"]))
                .unwrap()
                .lines,
            0
        );
        // A usage error instead of a silent fallback.
        assert!(parse_log_args(&args(&["--folow"])).is_err());
        assert!(parse_log_args(&args(&["--lines"])).is_err());
        assert!(parse_log_args(&args(&["--lines", "abc"])).is_err());
        assert!(parse_log_args(&args(&["--lines", "-5"])).is_err());
        assert!(parse_log_args(&args(&["--lines", "--follow"])).is_err());
        assert!(parse_log_args(&args(&["--socket"])).is_err());
        assert!(parse_log_args(&args(&["--socket", "--follow"])).is_err());
    }

    #[test]
    fn log_request_follow_is_backward_compatible() {
        // An old client (without the field) is still valid on the new server.
        let old: ControlRequest = serde_json::from_str(r#"{"cmd":"log","lines":10}"#).unwrap();
        assert!(matches!(
            old,
            ControlRequest::Log {
                lines: 10,
                follow: false
            }
        ));
        let new = serde_json::to_string(&ControlRequest::Log {
            lines: 10,
            follow: true,
        })
        .unwrap();
        assert!(new.contains(r#""follow":true"#), "{new}");
    }

    #[test]
    fn log_follow_response_lines_are_extracted_without_dumping_others() {
        assert_eq!(
            log_lines_from_response(r#"{"type":"log","lines":["a","b"]}"#).unwrap(),
            ["a", "b"]
        );
        assert_eq!(
            log_lines_from_response(r#"{"type":"error","message":"failed"}"#).unwrap_err(),
            "failed"
        );
        // An unexpected response (e.g. pairing) is not echoed.
        let err = log_lines_from_response(
            r#"{"type":"pair","code":"AB12","pairing_url":"https://x","expires_at":"2026-12-25T00:00:00Z"}"#,
        )
        .unwrap_err();
        assert!(!err.contains("AB12"), "{err}");
        assert!(log_lines_from_response("not json").is_err());
    }

    #[tokio::test]
    async fn serve_log_follow_streams_initial_then_new_lines_until_disconnect() {
        use std::io::Write as _;

        let dir = std::env::temp_dir().join(format!("orbit-srv-follow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("access.log");
        std::fs::write(&path, "one\ntwo\n").unwrap();

        let (client, server) = tokio::io::duplex(4096);
        let (server_reader, server_writer) = tokio::io::split(server);
        let (stop_tx, stop_rx) = watch::channel(false);
        let serve_path = path.clone();
        let task = tokio::spawn(async move {
            serve_log_follow(
                server_reader,
                server_writer,
                &serve_path,
                1,
                Duration::from_millis(10),
                stop_rx,
            )
            .await;
        });

        let (client_reader, _client_writer) = tokio::io::split(client);
        let mut lines = BufReader::new(client_reader).lines();
        let initial = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(log_lines_from_response(&initial).unwrap(), ["two"]);

        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(file, "three").unwrap();
        drop(file);
        let next = tokio::time::timeout(Duration::from_secs(5), lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(log_lines_from_response(&next).unwrap(), ["three"]);

        // The client disconnects (Ctrl-C): the server task ends.
        drop(lines);
        drop(_client_writer);
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .unwrap()
            .unwrap();
        drop(stop_tx);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renders_unicode_qr_non_empty() {
        let qr = render_unicode_qr("https://relay.example.com/pair#v=1&code=AB12-CD34").unwrap();
        assert!(qr.contains('█') || qr.contains('▀') || qr.contains('▄'));
        assert!(qr.lines().count() > 10);
    }
}
