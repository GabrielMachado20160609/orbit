//! `api.json`: onde o Orbit aberto escuta e o código que ele exige.
//!
//! O arquivo nasce com permissão 0600 (no Windows, a pasta de configuração do usuário já é
//! fechada para outras contas) e o código muda a cada abertura do app.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const API_FILE: &str = "api.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiInfo {
    /// Endereço base, por exemplo `http://127.0.0.1:49152`.
    pub url: String,
    pub port: u16,
    pub token: String,
    pub pid: u32,
    pub version: String,
}

impl ApiInfo {
    pub fn new(port: u16, token: String, version: &str) -> Self {
        Self {
            url: format!("http://127.0.0.1:{port}"),
            port,
            token,
            pid: std::process::id(),
            version: version.to_string(),
        }
    }
}

pub fn api_path(config_dir: &Path) -> PathBuf {
    config_dir.join(API_FILE)
}

/// Código de acesso: 244 bits aleatórios em hexadecimal.
pub fn random_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

pub fn write(config_dir: &Path, info: &ApiInfo) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(info).map_err(io::Error::other)?;
    orbit_core::atomic_write_private(&api_path(config_dir), &bytes)
}

pub fn read(config_dir: &Path) -> Option<ApiInfo> {
    let raw = std::fs::read(api_path(config_dir)).ok()?;
    serde_json::from_slice(&raw).ok()
}

/// Apaga o arquivo se ele ainda for deste servidor (outro Orbit pode ter escrito por cima).
pub fn remove_own(config_dir: &Path, token: &str) {
    if read(config_dir).is_some_and(|info| info.token == token) {
        let _ = std::fs::remove_file(api_path(config_dir));
    }
}

/// Comparação sem atalho no primeiro byte diferente.
pub fn token_matches(expected: &str, got: &str) -> bool {
    let (a, b) = (expected.as_bytes(), got.as_bytes());
    if a.is_empty() || a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orbit-api-{}", random_token()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn file_is_private_and_only_removed_by_its_owner() {
        let dir = temp_dir();
        let info = ApiInfo::new(4321, random_token(), "1.0.0");
        write(&dir, &info).unwrap();
        assert_eq!(read(&dir), Some(info.clone()));
        assert_eq!(info.token.len(), 64);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(api_path(&dir))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        remove_own(&dir, "outro");
        assert!(read(&dir).is_some());
        remove_own(&dir, &info.token);
        assert!(read(&dir).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn token_comparison() {
        assert!(token_matches("abc", "abc"));
        assert!(!token_matches("abc", "abd"));
        assert!(!token_matches("abc", "ab"));
        assert!(!token_matches("", ""));
    }
}
