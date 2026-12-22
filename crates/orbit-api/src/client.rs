//! Fala com o Orbit aberto a partir de outro processo (`orbit mcp`).
//!
//! `api.json` é lido a cada pedido: o Orbit pode fechar, abrir de novo e trocar de porta com o
//! cliente MCP ligado.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{json, Value};

use crate::server::{CLIENT_HEADER, READ_ONLY_HEADER};
use crate::{discovery, http, ApiError, ApiResult};

/// Maior que a maior espera de uma ferramenta.
const TIMEOUT: Duration = Duration::from_secs(660);

const CLOSED: &str = "Orbit is not reachable. Ask the person to open Orbit and turn on \
    Settings > Remote > Local API and MCP (Configurações > Remoto > API local e MCP).";

#[derive(Debug, Clone)]
pub struct Client {
    pub config_dir: PathBuf,
    pub read_only: bool,
}

impl Client {
    pub fn call(&self, client_name: &str, tool: &str, arguments: Value) -> ApiResult {
        let closed = || ApiError::new("orbit_closed", CLOSED);
        let info = discovery::read(&self.config_dir).ok_or_else(closed)?;
        let auth = format!("Bearer {}", info.token);
        let mut headers = vec![
            ("Authorization", auth.as_str()),
            ("Content-Type", "application/json"),
            (CLIENT_HEADER, client_name),
        ];
        if self.read_only {
            headers.push((READ_ONLY_HEADER, "1"));
        }
        let body = json!({ "tool": tool, "arguments": arguments }).to_string();
        let (status, reply) = http::request(
            info.port,
            "POST",
            "/v1/call",
            &headers,
            body.as_bytes(),
            TIMEOUT,
        )
        .map_err(|_| closed())?;
        // Outro programa pode ter ficado com a porta de um Orbit que caiu.
        if status == 401 || status == 403 {
            return Err(closed());
        }
        let mut reply: Value = serde_json::from_slice(&reply).map_err(|_| closed())?;
        if reply["ok"] == json!(true) {
            return Ok(reply["result"].take());
        }
        Err(serde_json::from_value(reply["error"].take())
            .unwrap_or_else(|_| ApiError::failed("Orbit refused the request.")))
    }
}
