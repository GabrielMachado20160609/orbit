//! Controle local via socket Unix (`$RUNTIME_DIRECTORY/orbit-server.sock`, permissao 0600).
//!
//! Os subcomandos `pair`, `devices`, `revoke`, `status` e `log` falam com o servidor em
//! execucao por este socket local (somente o mesmo usuario). Nenhuma porta TCP e aberta.

use std::path::Path;

use chrono::{DateTime, Utc};
use orbit_remote_client::PairedDevice;
use qrcode::{Color as QrColor, EcLevel, QrCode};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Requisicao enviada pelo CLI local para o daemon `orbit-server run`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum ControlRequest {
    Pair,
    Devices,
    Revoke { device_id: String },
    Status,
    Log { lines: usize },
}

/// Resposta devolvida pelo daemon `orbit-server run` ao CLI local.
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
    },
    Log {
        lines: Vec<String>,
    },
    Error {
        message: String,
    },
}

/// Renderiza uma URL em QR code compacto de blocos Unicode (`▀`, `▄`, `█`, ` `) usando a crate
/// `qrcode` ja presente no `Cargo.lock`.
pub fn render_unicode_qr(text: &str) -> Result<String, String> {
    let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::M)
        .map_err(|e| format!("Falha ao gerar QR: {e}"))?;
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

/// Envia um comando pelo socket Unix local e devolve a resposta.
#[cfg(unix)]
pub async fn send_control(
    socket_path: &Path,
    req: ControlRequest,
) -> Result<ControlResponse, String> {
    use tokio::net::UnixStream;

    let stream = UnixStream::connect(socket_path).await.map_err(|e| {
        format!(
            "Nao foi possivel conectar em {} ({e}). O `orbit-server run` esta rodando?",
            socket_path.display()
        )
    })?;
    let (reader, mut writer) = stream.into_split();
    let mut line = serde_json::to_string(&req).map_err(|e| e.to_string())?;
    line.push('\n');
    writer
        .write_all(line.as_bytes())
        .await
        .map_err(|e| format!("Falha ao enviar comando: {e}"))?;
    writer.shutdown().await.ok();

    let mut buf = String::new();
    let mut br = BufReader::new(reader);
    br.read_line(&mut buf)
        .await
        .map_err(|e| format!("Falha ao ler resposta do servidor: {e}"))?;
    if buf.trim().is_empty() {
        return Err("Servidor encerrou a conexao sem responder.".to_string());
    }
    serde_json::from_str(&buf).map_err(|e| format!("Resposta invalida do servidor: {e}"))
}

#[cfg(not(unix))]
pub async fn send_control(
    _socket_path: &Path,
    _req: ControlRequest,
) -> Result<ControlResponse, String> {
    Err("orbit-server e suportado apenas em Linux/Unix.".to_string())
}

/// Abre o socket Unix de controle em `socket_path` com permissao `0600` (apenas o mesmo usuario).
#[cfg(unix)]
pub fn bind_control_socket(socket_path: &Path) -> Result<tokio::net::UnixListener, String> {
    use std::os::unix::fs::PermissionsExt;

    if let Some(parent) = socket_path.parent() {
        crate::config::ensure_private_dir(parent)
            .map_err(|e| format!("Falha ao criar pasta do socket {}: {e}", parent.display()))?;
    }
    if socket_path.exists() {
        let _ = std::fs::remove_file(socket_path);
    }
    let listener = tokio::net::UnixListener::bind(socket_path)
        .map_err(|e| format!("Falha ao abrir socket {}: {e}", socket_path.display()))?;
    std::fs::set_permissions(socket_path, std::fs::Permissions::from_mode(0o600)).map_err(|e| {
        format!(
            "Falha ao ajustar 0600 no socket {}: {e}",
            socket_path.display()
        )
    })?;
    Ok(listener)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_unicode_qr_non_empty() {
        let qr = render_unicode_qr("https://relay.example.com/pair#v=1&code=AB12-CD34").unwrap();
        assert!(qr.contains('█') || qr.contains('▀') || qr.contains('▄'));
        assert!(qr.lines().count() > 10);
    }
}
