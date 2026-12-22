//! API local do Orbit e servidor MCP.
//!
//! O app aberto escuta em `127.0.0.1` numa porta sorteada e guarda porta e código de acesso em
//! `api.json`, na pasta de configuração, com permissão só para o dono ([`discovery`]). Dois
//! caminhos chegam nele:
//!
//! - **API HTTP** ([`server`]): `POST /v1/call` com `{"tool": ..., "arguments": {...}}`,
//!   `GET /v1/tools`, `GET /v1/status` e `GET /v1/events` (SSE).
//! - **MCP** ([`mcp`]): `orbit mcp` fala MCP por stdin/stdout com o Claude Code, o Claude
//!   Desktop ou outro cliente, e repassa cada ferramenta à API ([`client`]).
//!
//! As ferramentas são as mesmas nos dois ([`catalog`]). O app decide o que cada uma faz; este
//! crate cuida de transporte, autenticação, esperas ([`flows`]) e máscara de segredos.

pub mod catalog;
pub mod client;
pub mod discovery;
pub mod events;
pub mod flows;
pub mod http;
pub mod keys;
pub mod masking;
pub mod mcp;
pub mod server;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use orbit_core::storage::ApiAccess as Access;

/// Erro devolvido a quem chamou. `code` é estável; `message` é lida pelo modelo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: String,
    pub message: String,
}

impl ApiError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_arguments", message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new("not_found", message)
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::new("failed", message)
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}

impl std::error::Error for ApiError {}

pub type ApiResult = Result<Value, ApiError>;
