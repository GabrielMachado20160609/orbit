//! CLI: `orbit-server --help`, `orbit-server help [command]` and `orbit-server <command> --help`
//! print help to stdout and exit with code 0 without running the command (no socket, no server
//! start); an unknown command is a usage error (code 2, on stderr).

use std::process::{Command, Output};

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_orbit-server"))
        .args(args)
        .output()
        .expect("run orbit-server")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

const COMMANDS: &[&str] = &[
    "run",
    "pair",
    "devices",
    "revoke",
    "status",
    "check-config",
    "log",
];

#[test]
fn general_help_exits_zero_and_lists_every_command() {
    for args in [&["--help"][..], &["-h"][..], &["help"][..]] {
        let output = run_cli(args);
        assert!(output.status.success(), "{args:?}: {}", stderr(&output));
        let text = stdout(&output);
        for cmd in COMMANDS {
            assert!(
                text.contains(&format!("orbit-server {cmd}")),
                "{args:?}: {text}"
            );
        }
        assert!(
            text.contains("orbit-server help [command]"),
            "{args:?}: {text}"
        );
    }
}

#[test]
fn every_command_help_exits_zero_without_executing() {
    // No server running: if `status`/`pair`/`log --help` tried the socket (or `run --help` started
    // the server), it would not exit with 0.
    for cmd in COMMANDS {
        for args in [vec![*cmd, "--help"], vec![*cmd, "-h"], vec!["help", *cmd]] {
            let output = run_cli(&args);
            assert!(output.status.success(), "{args:?}: {}", stderr(&output));
            let text = stdout(&output);
            assert!(
                text.contains(&format!("orbit-server {cmd}")),
                "{args:?}: {text}"
            );
            assert!(text.contains("USAGE:"), "{args:?}: {text}");
        }
    }
}

#[test]
fn command_help_shows_the_command_options() {
    let expected = [
        ("run", "--state-dir PATH"),
        ("pair", "--socket PATH"),
        ("devices", "--socket PATH"),
        ("revoke", "<device_id>"),
        ("status", "--json"),
        ("check-config", "--config PATH"),
        ("log", "--follow"),
    ];
    for (cmd, needle) in expected {
        let text = stdout(&run_cli(&[cmd, "--help"]));
        assert!(text.contains(needle), "{cmd}: {text}");
    }
}

#[test]
fn unknown_command_is_usage_error() {
    for args in [
        &["restart"][..],
        &["restart", "--help"][..],
        &["help", "restart"][..],
    ] {
        let output = run_cli(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        let err = stderr(&output);
        assert!(err.contains("Unknown command: restart"), "{args:?}: {err}");
        assert!(err.contains("orbit-server --help"), "{args:?}: {err}");
    }
}

#[test]
fn status_unknown_argument_is_usage_error() {
    // Consistent with check-config/log: an unknown argument exits 2.
    let output = run_cli(&["status", "--jsn"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("Usage: orbit-server status"));
}
