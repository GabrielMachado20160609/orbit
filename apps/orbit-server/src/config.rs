//! Configuracao do `orbit-server` (`config.toml`) e resolucao de diretorios de estado/runtime.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use directories::BaseDirs;
use serde::{Deserialize, Serialize};

/// Variavel de ambiente que aponta para o arquivo `config.toml` do servidor.
pub const CONFIG_ENV: &str = "ORBIT_SERVER_CONFIG";
/// Variavel de ambiente para o diretorio de estado (ou `$STATE_DIRECTORY` do systemd).
pub const STATE_DIR_ENV: &str = "ORBIT_SERVER_STATE_DIR";

/// Um projeto declarado em `[[workspace]]` no `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceConfig {
    pub name: String,
    pub path: PathBuf,
    #[serde(default)]
    pub linked_vaults: Vec<PathBuf>,
}

/// Configuracao principal carregada de `$ORBIT_SERVER_CONFIG` ou `~/.config/orbit-server/config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    /// Endereco do `orbit-relay` (ex.: `https://orbit-relay.exemplo.com`).
    pub relay_url: String,
    /// Nome anunciado no `Hello` para celular e app desktop.
    pub server_name: String,
    /// Pastas raiz permitidas para criar novos workspaces remotamente (`CreateWorkspace`).
    pub allowed_roots: Vec<PathBuf>,
    /// Limite opcional de sessoes simultaneas (`None` ou `Some(0)` = sem limite artificial).
    pub max_sessions: Option<usize>,
    /// Shell padrao para novos terminais (`None` usa `$SHELL` / `/bin/bash` / `/bin/sh`).
    pub default_shell: Option<String>,
    /// Cofres Obsidian globais expostos na aba Notas.
    pub vaults: Vec<PathBuf>,
    /// Projetos abertos inicialmente pelo servidor.
    #[serde(default, rename = "workspace")]
    pub workspaces: Vec<WorkspaceConfig>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            relay_url: String::new(),
            server_name: default_server_name(),
            allowed_roots: Vec::new(),
            max_sessions: None,
            default_shell: None,
            vaults: Vec::new(),
            workspaces: Vec::new(),
        }
    }
}

impl ServerConfig {
    /// Carrega a configuracao de `path` (erro se o arquivo nao existir ou estiver invalido).
    pub fn load(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("Falha ao ler configuracao {}: {e}", path.display()))?;
        let mut cfg: Self =
            toml::from_str(&raw).map_err(|e| format!("Erro no TOML {}: {e}", path.display()))?;
        cfg.relay_url = cfg.relay_url.trim().trim_end_matches('/').to_string();
        if cfg.server_name.trim().is_empty() {
            cfg.server_name = default_server_name();
        }
        Ok(cfg)
    }

    /// Valida campos obrigatorios antes de subir o servidor.
    pub fn validate(&self) -> Result<(), String> {
        if self.relay_url.is_empty() {
            return Err("Defina `relay_url` no config.toml do orbit-server.".to_string());
        }
        let ok_scheme = self.relay_url.starts_with("https://")
            || self.relay_url.starts_with("wss://")
            || self.relay_url.starts_with("http://127.0.0.1")
            || self.relay_url.starts_with("http://localhost")
            || self.relay_url.starts_with("ws://127.0.0.1")
            || self.relay_url.starts_with("ws://localhost");
        if !ok_scheme {
            return Err(
                "relay_url deve usar https:// ou wss:// (http:// apenas em localhost).".to_string(),
            );
        }
        Ok(())
    }

    /// Limite efetivo de sessoes (`None` quando ilimitado).
    pub fn effective_max_sessions(&self) -> Option<usize> {
        self.max_sessions.filter(|&n| n > 0)
    }
}

fn default_server_name() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            fs::read_to_string("/etc/hostname")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "Orbit Server".to_string())
}

/// Caminho padrao do arquivo de configuracao: `$ORBIT_SERVER_CONFIG` ou
/// `~/.config/orbit-server/config.toml`.
pub fn default_config_path() -> PathBuf {
    if let Some(env) = std::env::var_os(CONFIG_ENV).filter(|v| !v.is_empty()) {
        return PathBuf::from(env);
    }
    if let Some(base) = BaseDirs::new() {
        return base
            .home_dir()
            .join(".config")
            .join("orbit-server")
            .join("config.toml");
    }
    PathBuf::from("orbit-server.toml")
}

/// Diretorio de estado: `$ORBIT_SERVER_STATE_DIR`, `$STATE_DIRECTORY` (systemd) ou
/// `~/.local/state/orbit-server`.
pub fn default_state_dir() -> PathBuf {
    for var in [STATE_DIR_ENV, "STATE_DIRECTORY"] {
        if let Some(val) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            // O systemd pode listar varios caminhos separados por `:`; usamos o primeiro.
            let text = val.to_string_lossy();
            if let Some(first) = text.split(':').find(|s| !s.is_empty()) {
                return PathBuf::from(first);
            }
        }
    }
    if let Some(base) = BaseDirs::new() {
        return base
            .home_dir()
            .join(".local")
            .join("state")
            .join("orbit-server");
    }
    PathBuf::from(".orbit-server-state")
}

/// Caminho do socket Unix local de controle: `$RUNTIME_DIRECTORY/orbit-server.sock`,
/// `$XDG_RUNTIME_DIR/orbit-server.sock` ou `/tmp/orbit-server-<uid>.sock`.
pub fn default_socket_path() -> PathBuf {
    if let Some(val) = std::env::var_os("ORBIT_SERVER_SOCKET").filter(|v| !v.is_empty()) {
        return PathBuf::from(val);
    }
    for var in ["RUNTIME_DIRECTORY", "XDG_RUNTIME_DIR"] {
        if let Some(val) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            let text = val.to_string_lossy();
            if let Some(first) = text.split(':').find(|s| !s.is_empty()) {
                return PathBuf::from(first).join("orbit-server.sock");
            }
        }
    }
    let suffix = crate::security::current_uid().unwrap_or(0);
    std::env::temp_dir().join(format!("orbit-server-{suffix}.sock"))
}

/// Garante que o diretorio exista com permissao 0700 no Unix.
pub fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_toml_config_with_workspaces_and_unlimited_default() {
        let dir = std::env::temp_dir().join(format!("orbit-srv-cfg-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("config.toml");
        fs::write(
            &file,
            r#"
relay_url = "https://relay.example.com/"
server_name = "Oracle ARM"
allowed_roots = ["/srv/projects"]

[[workspace]]
name = "orbit"
path = "/srv/projects/orbit"
"#,
        )
        .unwrap();

        let cfg = ServerConfig::load(&file).unwrap();
        assert_eq!(cfg.relay_url, "https://relay.example.com");
        assert_eq!(cfg.server_name, "Oracle ARM");
        assert_eq!(cfg.effective_max_sessions(), None);
        assert_eq!(cfg.workspaces.len(), 1);
        assert_eq!(cfg.workspaces[0].name, "orbit");
        assert!(cfg.validate().is_ok());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_non_https_remote_relay_url() {
        let cfg = ServerConfig {
            relay_url: "http://relay.example.com".into(),
            ..Default::default()
        };
        assert!(cfg.validate().is_err());

        let local = ServerConfig {
            relay_url: "http://127.0.0.1:8787".into(),
            ..Default::default()
        };
        assert!(local.validate().is_ok());
    }
}
