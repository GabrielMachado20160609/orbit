//! CLI do `orbit-server` (argumentos lidos com `std::env::args`, sem `clap`).
//!
//! Subcomandos:
//! - `orbit-server run [--config PATH] [--state-dir PATH] [--socket PATH]`
//! - `orbit-server pair [--socket PATH]`
//! - `orbit-server devices [--socket PATH]`
//! - `orbit-server revoke <device_id> [--socket PATH]`
//! - `orbit-server status [--socket PATH]`
//! - `orbit-server log [--lines N] [--socket PATH]`

use std::path::PathBuf;

use orbit_server::config::{
    default_config_path, default_socket_path, default_state_dir, ServerConfig,
};
use orbit_server::control::{render_unicode_qr, send_control, ControlRequest, ControlResponse};
use orbit_server::server::{run_server, wait_for_shutdown_signal, RunOptions};
use tokio::sync::oneshot;
use tracing_subscriber::EnvFilter;

fn print_help() {
    println!(
        "orbit-server {} — servidor Linux sem janela do Orbit

USO:
  orbit-server run [--config PATH] [--state-dir PATH] [--socket PATH]
  orbit-server pair [--socket PATH]
  orbit-server devices [--socket PATH]
  orbit-server revoke <device_id> [--socket PATH]
  orbit-server status [--socket PATH]
  orbit-server log [--lines N] [--socket PATH]
  orbit-server --version | --help

VARIAVEIS:
  ORBIT_SERVER_CONFIG     Caminho do config.toml (padrao: ~/.config/orbit-server/config.toml)
  STATE_DIRECTORY         Diretorio de estado (padrao: ~/.local/state/orbit-server)
  RUNTIME_DIRECTORY       Diretorio do socket local orbit-server.sock (0600)",
        env!("CARGO_PKG_VERSION")
    );
}

fn flag_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        print_help();
        std::process::exit(1);
    };

    if matches!(cmd, "-h" | "--help" | "help") {
        print_help();
        return;
    }
    if matches!(cmd, "-V" | "--version" | "version") {
        println!("orbit-server {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    let socket_path = flag_value(&args, "--socket")
        .map(PathBuf::from)
        .unwrap_or_else(default_socket_path);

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

            match ServerConfig::load(&config_path) {
                Ok(config) => {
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
                            skip_root_check: false,
                        },
                        rx,
                    )
                    .await
                }
                Err(e) => Err(e),
            }
        }
        "pair" => match send_control(&socket_path, ControlRequest::Pair).await {
            Ok(ControlResponse::Pair {
                code,
                pairing_url,
                expires_at,
            }) => {
                if let Ok(qr) = render_unicode_qr(&pairing_url) {
                    println!("{qr}");
                }
                println!("Codigo: {code}");
                println!("Link:   {pairing_url}");
                println!("Expira: {}", expires_at.to_rfc3339());
                Ok(())
            }
            Ok(ControlResponse::Error { message }) => Err(message),
            Ok(other) => Err(format!("Resposta inesperada: {other:?}")),
            Err(e) => Err(e),
        },
        "devices" => match send_control(&socket_path, ControlRequest::Devices).await {
            Ok(ControlResponse::Devices { devices, connected }) => {
                if devices.is_empty() {
                    println!("Nenhum dispositivo pareado.");
                } else {
                    for d in devices {
                        let online = if connected.contains(&d.device_id) {
                            "online"
                        } else {
                            "offline"
                        };
                        println!(
                            "{}  [{}]  {}  (pareado em {})",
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
            Ok(other) => Err(format!("Resposta inesperada: {other:?}")),
            Err(e) => Err(e),
        },
        "revoke" => {
            let Some(device_id) = args.get(1).filter(|s| !s.starts_with('-')).cloned() else {
                eprintln!("Uso: orbit-server revoke <device_id>");
                std::process::exit(2);
            };
            match send_control(&socket_path, ControlRequest::Revoke { device_id }).await {
                Ok(ControlResponse::Ok { message }) => {
                    println!("{message}");
                    Ok(())
                }
                Ok(ControlResponse::Error { message }) => Err(message),
                Ok(other) => Err(format!("Resposta inesperada: {other:?}")),
                Err(e) => Err(e),
            }
        }
        "status" => match send_control(&socket_path, ControlRequest::Status).await {
            Ok(ControlResponse::Status {
                server_name,
                relay_url,
                desktop_id,
                connected_to_relay,
                workspaces,
                sessions,
                connected_devices,
                uptime_secs,
            }) => {
                println!("Servidor:     {server_name}");
                println!(
                    "Relay:        {relay_url} ({})",
                    if connected_to_relay {
                        "conectado"
                    } else {
                        "reconectando"
                    }
                );
                println!("ID:           {desktop_id}");
                println!("Workspaces:   {workspaces}");
                println!("Sessoes:      {sessions}");
                println!("Conectados:   {connected_devices}");
                println!("Uptime:       {uptime_secs}s");
                Ok(())
            }
            Ok(ControlResponse::Error { message }) => Err(message),
            Ok(other) => Err(format!("Resposta inesperada: {other:?}")),
            Err(e) => Err(e),
        },
        "log" => {
            let lines = flag_value(&args, "--lines")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(50);
            match send_control(&socket_path, ControlRequest::Log { lines }).await {
                Ok(ControlResponse::Log { lines }) => {
                    for line in lines {
                        println!("{line}");
                    }
                    Ok(())
                }
                Ok(ControlResponse::Error { message }) => Err(message),
                Ok(other) => Err(format!("Resposta inesperada: {other:?}")),
                Err(e) => Err(e),
            }
        }
        other => Err(format!(
            "Comando desconhecido: {other}. Use `orbit-server --help`."
        )),
    };

    if let Err(err) = result {
        eprintln!("orbit-server: {err}");
        std::process::exit(1);
    }
}
