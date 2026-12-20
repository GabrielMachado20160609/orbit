//! Controles de seguranca obrigatorios do `orbit-server`:
//! - recusa iniciar como root (UID 0);
//! - exige permissao 0600 no arquivo de identidade e demais arquivos sensiveis;
//! - log de acessos em `access.log` (sem nunca registrar conteudo do terminal).

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use chrono::Utc;

/// Descobre o UID efetivo atual no Linux/Unix sem depender de FFI externo.
pub fn current_uid() -> Option<u32> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(meta) = fs::metadata("/proc/self") {
            return Some(meta.uid());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Fallback portavel em outros Unix: le `/proc/self/status` ou pasta temporaria.
        if let Ok(status) = fs::read_to_string("/proc/self/status") {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("Uid:") {
                    if let Some(euid) = rest.split_whitespace().nth(1) {
                        if let Ok(uid) = euid.parse::<u32>() {
                            return Some(uid);
                        }
                    }
                }
            }
        }
        let probe = std::env::temp_dir().join(format!(".orbit-uid-probe-{}", std::process::id()));
        if fs::write(&probe, b"").is_ok() {
            let uid = fs::metadata(&probe).ok().map(|m| m.uid());
            let _ = fs::remove_file(&probe);
            return uid;
        }
    }
    None
}

/// Recusa iniciar o servidor como root (`UID == 0`).
pub fn ensure_not_root() -> Result<(), String> {
    if current_uid() == Some(0) {
        return Err(
            "Recusado: orbit-server nao pode rodar como root (UID 0). Use um usuario dedicado (ex.: `orbit`) fora do grupo docker."
                .to_string(),
        );
    }
    Ok(())
}

/// Verifica se um arquivo sensivel existente tem permissao 0600 (sem acesso para grupo/outros).
pub fn verify_secret_file_mode(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = fs::metadata(path)
            .map_err(|e| format!("Falha ao inspecionar {}: {e}", path.display()))?;
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(format!(
                "Permissao insegura ({mode:04o}) em {}. Exigido 0600 (`chmod 600 {}`).",
                path.display(),
                path.display()
            ));
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Grava um arquivo sensivel de forma atomica com permissao 0600 no Unix.
pub fn write_secret_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        crate::config::ensure_private_dir(parent)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        fs::write(&tmp, bytes)?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Registro append-only de eventos de acesso em `$STATE_DIRECTORY/access.log`.
/// Nunca grava bytes ou texto de saida/entrada de terminal.
#[derive(Debug, Clone)]
pub struct AccessLog {
    path: PathBuf,
}

impl AccessLog {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            path: state_dir.join("access.log"),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Registra um evento (ex.: `pair`, `revoke`, `connect`, `open_shell`, `start_agent`).
    pub fn record(&self, event: &str, detail: &str) {
        let clean_detail: String = detail
            .chars()
            .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
            .take(200)
            .collect();
        let line = format!("{} {} {}\n", Utc::now().to_rfc3339(), event, clean_detail);
        if let Some(parent) = self.path.parent() {
            let _ = crate::config::ensure_private_dir(parent);
        }
        #[cfg(unix)]
        let file = {
            use std::os::unix::fs::OpenOptionsExt;
            OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(&self.path)
        };
        #[cfg(not(unix))]
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path);
        if let Ok(mut f) = file {
            let _ = f.write_all(line.as_bytes());
        }
    }

    /// Le as ultimas `limit` linhas do log de acesso (mais recentes por ultimo).
    pub fn tail(&self, limit: usize) -> Vec<String> {
        let Ok(raw) = fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        let lines: Vec<String> = raw
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect();
        let start = lines.len().saturating_sub(limit);
        lines[start..].to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_world_or_group_readable_identity_file() {
        let dir = std::env::temp_dir().join(format!("orbit-srv-sec-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let secret = dir.join("identity.json");
        write_secret_file(&secret, b"{}").unwrap();
        assert!(verify_secret_file_mode(&secret).is_ok());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&secret, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(verify_secret_file_mode(&secret).is_err());
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn access_log_records_and_tails_entries() {
        let dir = std::env::temp_dir().join(format!("orbit-srv-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let log = AccessLog::new(&dir);
        log.record("pair", "device=dev-1 name=iPhone");
        log.record("connect", "device=dev-1");
        log.record("open_shell", "ws=orbit session=s1");
        let last2 = log.tail(2);
        assert_eq!(last2.len(), 2);
        assert!(last2[0].contains("connect device=dev-1"));
        assert!(last2[1].contains("open_shell ws=orbit session=s1"));
        let _ = fs::remove_dir_all(&dir);
    }
}
