//! `orbit-server` CLI (arguments read with `std::env::args`, without `clap`).
//!
//! Subcommands:
//! - `orbit-server run [--config PATH] [--state-dir PATH] [--socket PATH]`
//! - `orbit-server pair [--socket PATH]`
//! - `orbit-server devices [--socket PATH]`
//! - `orbit-server revoke <device_id> [--socket PATH]`
//! - `orbit-server status [--json] [--socket PATH]`
//! - `orbit-server check-config [--config PATH]`
//! - `orbit-server log [--lines N] [--follow] [--socket PATH]`

use std::path::PathBuf;

use orbit_server::config::{
    check_config, default_config_path, default_socket_path, default_state_dir,
    parse_check_config_args, ServerConfig,
};
use orbit_server::control::{
    follow_log, parse_log_args, parse_status_args, render_unicode_qr, sanitize_relay_url,
    send_control, status_error_json, ControlRequest, ControlResponse, StatusReport,
};
use orbit_server::self_update::{self, UpdateOptions};
use orbit_server::server::{run_server, wait_for_shutdown_signal, RunOptions, RunOutcome};
use orbit_server::update_helper;
use tokio::sync::oneshot;
use tracing_subscriber::EnvFilter;

/// Accepted commands, in the order of the general help.
const COMMANDS: &[&str] = &[
    "run",
    "pair",
    "devices",
    "revoke",
    "status",
    "check-config",
    "log",
];

fn general_help() -> String {
    format!(
        "orbit-server {} — headless Orbit server for Linux

USAGE:
  orbit-server run [--config PATH] [--state-dir PATH] [--socket PATH]
  orbit-server pair [--socket PATH]
  orbit-server devices [--socket PATH]
  orbit-server revoke <device_id> [--socket PATH]
  orbit-server status [--json] [--socket PATH]
  orbit-server check-config [--config PATH]
  orbit-server log [--lines N] [--follow] [--socket PATH]
  orbit-server --version | --help
  orbit-server help [command]

  `orbit-server <command> --help` (or `-h`) shows the usage and options of
  a command without running it.

VARIABLES:
  ORBIT_SERVER_CONFIG     Path to config.toml (default: ~/.config/orbit-server/config.toml)
  STATE_DIRECTORY         State directory (default: ~/.local/state/orbit-server)
  RUNTIME_DIRECTORY       Directory of the local socket orbit-server.sock (0600)",
        env!("CARGO_PKG_VERSION")
    )
}

/// Help of one command: usage, what it does and the options. `None` for an unknown command (the
/// caller turns it into a usage error).
fn command_help(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        "run" => {
            "orbit-server run — start the server (runs until Ctrl-C/SIGTERM)

USAGE:
  orbit-server run [--config PATH] [--state-dir PATH] [--socket PATH]

OPTIONS:
  --config PATH     config.toml (default: $ORBIT_SERVER_CONFIG or
                    ~/.config/orbit-server/config.toml)
  --state-dir PATH  State directory (default: $STATE_DIRECTORY or
                    ~/.local/state/orbit-server)
  --socket PATH     Local control socket (default: $RUNTIME_DIRECTORY/
                    orbit-server.sock, 0600)
  -h, --help        Show this help and exit (code 0)"
        }
        "pair" => {
            "orbit-server pair — create a pairing code and link for a device

USAGE:
  orbit-server pair [--socket PATH]

OPTIONS:
  --socket PATH  Socket of the running server (default:
                 $RUNTIME_DIRECTORY/orbit-server.sock)
  -h, --help     Show this help and exit (code 0)"
        }
        "devices" => {
            "orbit-server devices — list the paired devices (online/offline)

USAGE:
  orbit-server devices [--socket PATH]

OPTIONS:
  --socket PATH  Socket of the running server (default:
                 $RUNTIME_DIRECTORY/orbit-server.sock)
  -h, --help     Show this help and exit (code 0)"
        }
        "revoke" => {
            "orbit-server revoke — revoke a paired device right away

USAGE:
  orbit-server revoke <device_id> [--socket PATH]

ARGUMENTS:
  <device_id>    Id shown by `orbit-server devices`

OPTIONS:
  --socket PATH  Socket of the running server (default:
                 $RUNTIME_DIRECTORY/orbit-server.sock)
  -h, --help     Show this help and exit (code 0)"
        }
        "status" => {
            "orbit-server status — state of the running server

USAGE:
  orbit-server status [--json] [--socket PATH]

OPTIONS:
  --json         One JSON object (schema_version 1) instead of text, without
                 secrets; on error, {\"schema_version\": 1, \"error\": ...}
                 on stdout and a non-zero exit code
  --socket PATH  Socket of the running server (default:
                 $RUNTIME_DIRECTORY/orbit-server.sock)
  -h, --help     Show this help and exit (code 0)"
        }
        "check-config" => {
            "orbit-server check-config — validate config.toml without starting the server

USAGE:
  orbit-server check-config [--config PATH]

OPTIONS:
  --config PATH  config.toml to validate (default: $ORBIT_SERVER_CONFIG or
                 ~/.config/orbit-server/config.toml)
  -h, --help     Show this help and exit (code 0)

EXIT: 0 valid (warnings do not fail it), 1 invalid, 2 usage error.
Opens no socket, does not connect to the relay and creates no directory."
        }
        "log" => {
            "orbit-server log — last lines of the access log (access.log)

USAGE:
  orbit-server log [--lines N] [--follow] [--socket PATH]

OPTIONS:
  --lines N      Initial lines (default: 50, max: 500; 0 = none)
  --follow, -f   After the initial lines, keep printing new ones
                 (Ctrl-C exits cleanly, code 0)
  --socket PATH  Socket of the running server (default:
                 $RUNTIME_DIRECTORY/orbit-server.sock)
  -h, --help     Show this help and exit (code 0)"
        }
        "apply-update" => update_helper::HELP,
        _ => return None,
    })
}

fn unknown_command_error(cmd: &str) -> String {
    format!(
        "Unknown command: {cmd}. Usage: orbit-server <command> [--help] \
         (commands: {}). See `orbit-server --help`.",
        COMMANDS.join(", ")
    )
}

/// Resolves a help request before running any command: `None` = not a help request (normal flow);
/// `Some(Ok(text))` = print to stdout and exit with code 0; `Some(Err(error))` = usage error
/// (stderr, code 2). Accepted forms: `--help`/`-h`/`help` alone (general), `help <command>` and
/// `<command> --help`/`-h` anywhere after the command, so `run --help` does not start the server
/// and `status --help` does not try to connect to the socket.
fn resolve_help(args: &[String]) -> Option<Result<String, String>> {
    let first = args.first().map(String::as_str)?;
    match first {
        "-h" | "--help" | "help" => Some(match args.get(1).map(String::as_str) {
            None => Ok(general_help()),
            // `help --help`, `--help -h`: continua sendo a ajuda geral.
            Some("-h" | "--help" | "help") if args.len() == 2 => Ok(general_help()),
            Some(cmd) if args.len() == 2 => match command_help(cmd) {
                Some(help) => Ok(help.to_string()),
                None => Err(unknown_command_error(cmd)),
            },
            Some(_) => Err(format!(
                "Usage: orbit-server {first} [command]. See `orbit-server --help`."
            )),
        }),
        cmd if command_help(cmd).is_some() => args[1..]
            .iter()
            .any(|a| matches!(a.as_str(), "-h" | "--help"))
            .then(|| Ok(command_help(cmd).expect("known command").to_string())),
        _ => None,
    }
}

fn flag_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

/// Socket path: `--socket PATH` when present with a value; without the flag (or without a value
/// after it) it falls back to the default. The default comes as a closure so it is only computed
/// when needed.
fn resolve_socket_path(args: &[String], default: impl FnOnce() -> PathBuf) -> PathBuf {
    flag_value(args, "--socket")
        .map(PathBuf::from)
        .unwrap_or_else(default)
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        println!("{}", general_help());
        std::process::exit(1);
    };

    // Help comes first: it does not run the command or touch the socket. A valid request exits with
    // code 0; `help <unknown>` is a usage error (code 2), like an unknown argument of
    // check-config/log.
    if let Some(help) = resolve_help(&args) {
        match help {
            Ok(text) => {
                println!("{text}");
                return;
            }
            Err(e) => {
                eprintln!("orbit-server: {e}");
                std::process::exit(2);
            }
        }
    }
    if matches!(cmd, "-V" | "--version" | "version") {
        println!("orbit-server {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    let socket_path = resolve_socket_path(&args, default_socket_path);

    let result: Result<(), String> = match cmd {
        "run" => {
            let env_filter = EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("orbit_server=info"));
            tracing_subscriber::fmt().with_env_filter(env_filter).init();

            let config_path = flag_value(&args, "--config")
                .map(PathBuf::from)
                .unwrap_or_else(default_config_path);
            let state_dir = flag_value(&args, "--state-dir")
                .map(PathBuf::from)
                .unwrap_or_else(default_state_dir);

            let run_result: Result<RunOutcome, String> = async {
                orbit_server::security::ensure_not_root()?;
                // Capture the executable path at boot: after an in-place rename, Linux reports
                // a path ending in " (deleted)".
                let exe = std::env::current_exe()
                    .map_err(|e| format!("failed to locate executable: {e}"))?;
                let boot = match self_update::boot(&state_dir, &exe, env!("CARGO_PKG_VERSION")) {
                    Some(boot) => boot,
                    None => {
                        eprintln!(
                            "orbit-server: new version failed to confirm; restoring previous binary"
                        );
                        let err = self_update::exec_again(&exe);
                        eprintln!("orbit-server: failed to exec previous binary: {err}");
                        std::process::exit(75);
                    }
                };
                let config = ServerConfig::load(&config_path)?;
                let update = UpdateOptions::new(exe.clone(), config_path, &state_dir, boot);
                let (tx, rx) = oneshot::channel();
                tokio::spawn(async move {
                    wait_for_shutdown_signal().await;
                    let _ = tx.send(());
                });
                let outcome = run_server(
                    RunOptions {
                        config,
                        state_dir,
                        socket_path,
                        skip_root_check: false,
                        update: Some(update),
                    },
                    rx,
                )
                .await?;
                if outcome == RunOutcome::Restart {
                    let err = self_update::exec_again(&exe);
                    eprintln!("orbit-server: failed to exec updated binary: {err}");
                    std::process::exit(75);
                }
                Ok(outcome)
            }
            .await;
            run_result.map(|_| ())
        }
        "apply-update" => update_helper::run().await,
        "pair" => match send_control(&socket_path, ControlRequest::Pair).await {
            Ok(ControlResponse::Pair {
                code,
                pairing_url,
                expires_at,
            }) => {
                if let Ok(qr) = render_unicode_qr(&pairing_url) {
                    println!("{qr}");
                }
                println!("Code: {code}");
                println!("Link:   {pairing_url}");
                println!("Expires: {}", expires_at.to_rfc3339());
                Ok(())
            }
            Ok(ControlResponse::Error { message }) => Err(message),
            Ok(other) => Err(format!("Unexpected response: {other:?}")),
            Err(e) => Err(e),
        },
        "devices" => match send_control(&socket_path, ControlRequest::Devices).await {
            Ok(ControlResponse::Devices { devices, connected }) => {
                if devices.is_empty() {
                    println!("No paired devices.");
                } else {
                    for d in devices {
                        let online = if connected.contains(&d.device_id) {
                            "online"
                        } else {
                            "offline"
                        };
                        println!(
                            "{}  [{}]  {}  (paired at {})",
                            d.device_id,
                            online,
                            d.name,
                            d.paired_at.to_rfc3339()
                        );
                    }
                }
                Ok(())
            }
            Ok(ControlResponse::Error { message }) => Err(message),
            Ok(other) => Err(format!("Unexpected response: {other:?}")),
            Err(e) => Err(e),
        },
        "revoke" => {
            let Some(device_id) = args.get(1).filter(|s| !s.starts_with('-')).cloned() else {
                eprintln!("Usage: orbit-server revoke <device_id>");
                std::process::exit(2);
            };
            match send_control(&socket_path, ControlRequest::Revoke { device_id }).await {
                Ok(ControlResponse::Ok { message }) => {
                    println!("{message}");
                    Ok(())
                }
                Ok(ControlResponse::Error { message }) => Err(message),
                Ok(other) => Err(format!("Unexpected response: {other:?}")),
                Err(e) => Err(e),
            }
        }
        "status" => match parse_status_args(&args[1..]) {
            // A usage error exits with code 2, as in check-config/log.
            Err(e) => {
                eprintln!("orbit-server: {e}");
                std::process::exit(2);
            }
            Ok(status_args) => {
                let socket = status_args.socket_path.as_deref().unwrap_or(&socket_path);
                match send_control(socket, ControlRequest::Status).await {
                    Ok(resp @ ControlResponse::Status { .. }) if status_args.json => {
                        match StatusReport::from_response(&resp) {
                            Some(report) => match report.to_json() {
                                Ok(json) => {
                                    println!("{json}");
                                    Ok(())
                                }
                                Err(e) => Err(e),
                            },
                            None => Err("Unexpected server response.".to_string()),
                        }
                    }
                    Ok(ControlResponse::Status {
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
                    }) => {
                        println!("Server:       {server_name}");
                        println!(
                            "Relay:        {relay_url} ({})",
                            if connected_to_relay {
                                "connected"
                            } else {
                                "reconnecting"
                            }
                        );
                        println!("ID:           {desktop_id}");
                        println!("Workspaces:   {workspaces}");
                        println!("Sessions:     {sessions}");
                        println!("Connected:    {connected_devices}");
                        let paused = match queue_pause.as_deref() {
                            None => "",
                            Some("restored") => ", paused since the restart",
                            Some("interrupted") => {
                                ", paused: an agent stopped in the middle of a request"
                            }
                            Some(_) => ", paused",
                        };
                        println!("Queue:        {queue_waiting} waiting{paused}");
                        println!("Uptime:       {uptime_secs}s");
                        Ok(())
                    }
                    Ok(ControlResponse::Error { message }) => {
                        if status_args.json {
                            println!("{}", status_error_json(&message));
                        }
                        Err(message)
                    }
                    Ok(other) => {
                        // In JSON mode do not dump the response: an unexpected response could carry
                        // a pairing code.
                        let message = if status_args.json {
                            "Unexpected server response.".to_string()
                        } else {
                            format!("Unexpected response: {other:?}")
                        };
                        if status_args.json {
                            println!("{}", status_error_json(&message));
                        }
                        Err(message)
                    }
                    Err(e) => {
                        if status_args.json {
                            println!("{}", status_error_json(&e));
                        }
                        Err(e)
                    }
                }
            }
        },
        "check-config" => {
            // Validates config.toml without starting the server: opens no socket, does not connect
            // to the relay and creates no directory. Exit codes: 0 valid (warnings do not fail it),
            // 1 invalid, 2 usage error.
            let check_args = match parse_check_config_args(&args[1..]) {
                Ok(parsed) => parsed,
                Err(e) => {
                    eprintln!("orbit-server: {e}");
                    std::process::exit(2);
                }
            };
            let config_path = check_args.config_path.unwrap_or_else(default_config_path);
            match check_config(&config_path) {
                Ok(report) => {
                    println!("Valid configuration: {}", report.config_path.display());
                    println!("Server:       {}", report.server_name);
                    // Sanitized: a token embedded in relay_url by mistake cannot show up in the
                    // output.
                    println!("Relay:        {}", sanitize_relay_url(&report.relay_url));
                    println!("allowed_roots ({}):", report.allowed_roots.len());
                    for root in &report.allowed_roots {
                        println!("  ok {}", root.display());
                    }
                    println!(
                        "Workspaces:   {}    Vaults: {}",
                        report.workspaces, report.vaults
                    );
                    for warning in &report.warnings {
                        eprintln!("warning: {warning}");
                    }
                    Ok(())
                }
                Err(problems) => {
                    eprintln!(
                        "Invalid configuration: {} ({} problem(s))",
                        config_path.display(),
                        problems.len()
                    );
                    for problem in &problems {
                        eprintln!("error: {problem}");
                    }
                    std::process::exit(1);
                }
            }
        }
        "log" => {
            // A usage error exits with code 2, as in check-config.
            let log_args = match parse_log_args(&args[1..]) {
                Ok(parsed) => parsed,
                Err(e) => {
                    eprintln!("orbit-server: {e}");
                    std::process::exit(2);
                }
            };
            let socket = log_args.socket_path.as_deref().unwrap_or(&socket_path);
            if log_args.follow {
                // Ctrl-C exits cleanly (code 0) inside follow_log.
                follow_log(socket, log_args.lines).await
            } else {
                match send_control(
                    socket,
                    ControlRequest::Log {
                        lines: log_args.lines,
                        follow: false,
                    },
                )
                .await
                {
                    Ok(ControlResponse::Log { lines }) => {
                        for line in lines {
                            println!("{line}");
                        }
                        Ok(())
                    }
                    Ok(ControlResponse::Error { message }) => Err(message),
                    Ok(other) => Err(format!("Unexpected response: {other:?}")),
                    Err(e) => Err(e),
                }
            }
        }
        other => {
            eprintln!("orbit-server: {}", unknown_command_error(other));
            std::process::exit(2);
        }
    };

    if let Err(err) = result {
        eprintln!("orbit-server: {err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    fn default_socket() -> PathBuf {
        PathBuf::from("/default/orbit-server.sock")
    }

    #[test]
    fn socket_flag_with_value_wins_over_default() {
        let args = args(&["status", "--socket", "/tmp/custom.sock"]);
        assert_eq!(
            resolve_socket_path(&args, default_socket),
            PathBuf::from("/tmp/custom.sock")
        );
    }

    #[test]
    fn socket_absent_falls_back_to_default() {
        let args = args(&["status"]);
        assert_eq!(
            resolve_socket_path(&args, default_socket),
            PathBuf::from("/default/orbit-server.sock")
        );
    }

    #[test]
    fn socket_without_value_falls_back_to_default() {
        // `--socket` as the last argument: there is no value after it.
        let args = args(&["status", "--socket"]);
        assert_eq!(
            resolve_socket_path(&args, default_socket),
            PathBuf::from("/default/orbit-server.sock")
        );
    }

    #[test]
    fn socket_equals_form_is_not_recognized() {
        // Current behavior (no fix): `--socket=PATH` does not match the `--socket` flag, so it
        // falls back to the default.
        let args = args(&["status", "--socket=/tmp/custom.sock"]);
        assert_eq!(
            resolve_socket_path(&args, default_socket),
            PathBuf::from("/default/orbit-server.sock")
        );
    }

    #[test]
    fn socket_value_can_be_another_flag() {
        // Current behavior (no fix): the next token is the value, even if it is another flag.
        let args = args(&["status", "--socket", "--json"]);
        assert_eq!(
            resolve_socket_path(&args, default_socket),
            PathBuf::from("--json")
        );
    }

    #[test]
    fn duplicated_socket_flag_first_occurrence_wins() {
        let args = args(&[
            "status",
            "--socket",
            "/tmp/first.sock",
            "--socket",
            "/tmp/second.sock",
        ]);
        assert_eq!(
            resolve_socket_path(&args, default_socket),
            PathBuf::from("/tmp/first.sock")
        );
    }

    #[test]
    fn unknown_command_error_names_the_command() {
        assert_eq!(
            unknown_command_error("restart"),
            "Unknown command: restart. Usage: orbit-server <command> [--help] \
             (commands: run, pair, devices, revoke, status, check-config, log). \
             See `orbit-server --help`."
        );
    }

    #[test]
    fn flag_before_command_is_treated_as_unknown_command() {
        // The command is always the first argument: a flag before it becomes the "command" and
        // falls into the unknown command error.
        let args = args(&["--socket", "/tmp/custom.sock", "status"]);
        let cmd = args.first().map(String::as_str).unwrap();
        assert_eq!(
            unknown_command_error(cmd),
            "Unknown command: --socket. Usage: orbit-server <command> [--help] \
             (commands: run, pair, devices, revoke, status, check-config, log). \
             See `orbit-server --help`."
        );
    }
    #[test]
    fn general_help_lists_every_command_and_per_command_help() {
        let help = general_help();
        for cmd in COMMANDS {
            assert!(
                help.contains(&format!("orbit-server {cmd}")),
                "{cmd}: {help}"
            );
        }
        assert!(help.contains("orbit-server help [command]"));
        assert!(help.contains("<command> --help"));
    }

    #[test]
    fn every_command_has_help_with_its_usage_and_options() {
        // (command, expected snippet besides the usage line)
        let expected = [
            ("run", "--state-dir PATH"),
            ("pair", "--socket PATH"),
            ("devices", "--socket PATH"),
            ("revoke", "<device_id>"),
            ("status", "--json"),
            ("check-config", "--config PATH"),
            ("log", "--follow"),
        ];
        assert_eq!(expected.len(), COMMANDS.len());
        for (cmd, needle) in expected {
            let help = command_help(cmd).unwrap_or_else(|| panic!("no help: {cmd}"));
            assert!(
                help.contains(&format!("orbit-server {cmd}")),
                "{cmd}: {help}"
            );
            assert!(help.contains("USAGE:"), "{cmd}: {help}");
            assert!(help.contains(needle), "{cmd}: {help}");
            assert!(help.contains("-h, --help"), "{cmd}: {help}");
        }
        assert!(command_help("restart").is_none());
    }

    #[test]
    fn command_help_flag_resolves_for_every_command() {
        for cmd in COMMANDS {
            for flag in ["--help", "-h"] {
                let resolved = resolve_help(&args(&[cmd, flag]))
                    .unwrap_or_else(|| panic!("{cmd} {flag} did not resolve"))
                    .unwrap_or_else(|e| panic!("{cmd} {flag}: {e}"));
                assert_eq!(resolved, command_help(cmd).unwrap(), "{cmd} {flag}");
            }
            // `help <command>` is the same help.
            let via_help = resolve_help(&args(&["help", cmd])).unwrap().unwrap();
            assert_eq!(via_help, command_help(cmd).unwrap(), "help {cmd}");
        }
    }

    #[test]
    fn help_flag_wins_over_other_arguments() {
        // Does not run: `run --help` does not start the server, `status --json --help` does not
        // connect to the socket, `revoke --help` does not ask for an id.
        for parts in [
            &["run", "--config", "/tmp/c.toml", "--help"][..],
            &["status", "--json", "--help"][..],
            &["check-config", "--help"][..],
            &["log", "--follow", "-h"][..],
            &["revoke", "--help"][..],
        ] {
            let resolved = resolve_help(&args(parts)).unwrap().unwrap();
            assert!(resolved.contains("USAGE:"), "{parts:?}: {resolved}");
        }
    }

    #[test]
    fn general_help_forms_resolve() {
        for parts in [
            &["--help"][..],
            &["-h"][..],
            &["help"][..],
            &["help", "--help"][..],
            &["help", "-h"][..],
            &["--help", "-h"][..],
        ] {
            assert_eq!(
                resolve_help(&args(parts)).unwrap().unwrap(),
                general_help(),
                "{parts:?}"
            );
        }
    }

    #[test]
    fn help_for_unknown_command_is_usage_error() {
        for parts in [&["help", "restart"][..], &["--help", "restart"][..]] {
            let err = resolve_help(&args(parts)).unwrap().unwrap_err();
            assert_eq!(err, unknown_command_error("restart"), "{parts:?}");
        }
        // An extra argument is also a usage error, not the general help.
        assert!(resolve_help(&args(&["help", "status", "extra"]))
            .unwrap()
            .is_err());
    }

    #[test]
    fn non_help_invocations_are_not_resolved_as_help() {
        for parts in [
            &["run"][..],
            &["status", "--json"][..],
            &["log", "--lines", "10"][..],
            &["apply-update"][..],
            &["restart"][..],
            &["restart", "--help"][..],
            &["--version"][..],
        ] {
            assert!(resolve_help(&args(parts)).is_none(), "{parts:?}");
        }
    }

    #[test]
    fn apply_update_help_resolves() {
        for parts in [
            &["apply-update", "--help"][..],
            &["apply-update", "-h"][..],
            &["help", "apply-update"][..],
        ] {
            let text = resolve_help(&args(parts)).unwrap().unwrap();
            assert_eq!(text, update_helper::HELP, "{parts:?}");
        }
    }
}
