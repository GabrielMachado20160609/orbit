//! Cofre dos segredos dos perfis de ambiente (chaves de API, tokens).
//!
//! - Windows: Gerenciador de Credenciais (alvo `Orbit/env/<perfil>/<VARIÁVEL>`).
//! - Linux com `secret-tool` (libsecret): chaveiro do sistema (GNOME Keyring, KWallet).
//! - Nos outros casos, ou se o chaveiro recusar: `env-secrets.json` na pasta de
//!   configuração, gravado só para o seu usuário (0600).
//!
//! O valor é lido ao ativar o perfil e vai só para o ambiente dos processos que o Orbit abre;
//! nunca para `config.toml`, logs ou a tela.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "env-secrets.json";

/// Onde um segredo foi guardado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    CredentialManager,
    Keyring,
    File,
}

impl Backend {
    pub fn label(self) -> &'static str {
        use crate::i18n::tr;
        match self {
            Backend::CredentialManager => tr("Gerenciador de Credenciais do Windows"),
            Backend::Keyring => tr("chaveiro do sistema"),
            Backend::File => tr("arquivo env-secrets.json, legível só pelo seu usuário"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct EnvSecrets {
    file: PathBuf,
    keyring: bool,
}

impl EnvSecrets {
    /// Cofre do sistema, com o arquivo em `config_dir` como reserva.
    pub fn new(config_dir: &Path) -> Self {
        Self {
            file: config_dir.join(FILE_NAME),
            keyring: cfg!(windows) || keyring::available(),
        }
    }

    /// Só o arquivo (testes).
    #[cfg(test)]
    pub fn file_only(config_dir: &Path) -> Self {
        Self {
            file: config_dir.join(FILE_NAME),
            keyring: false,
        }
    }

    /// Onde os segredos novos vão.
    pub fn preferred(&self) -> Backend {
        if !self.keyring {
            Backend::File
        } else if cfg!(windows) {
            Backend::CredentialManager
        } else {
            Backend::Keyring
        }
    }

    pub fn read(&self, id: &str) -> Option<String> {
        if self.keyring {
            if let Some(v) = keyring::read(id) {
                return Some(v);
            }
        }
        self.load_file().remove(id).filter(|v| !v.is_empty())
    }

    pub fn has(&self, id: &str) -> bool {
        self.read(id).is_some()
    }

    /// Guarda `value`. Se o chaveiro recusar fora do Windows, usa o arquivo protegido.
    pub fn write(&self, id: &str, value: &str) -> Result<Backend, String> {
        if self.keyring {
            match keyring::write(id, value) {
                Ok(()) => {
                    // Um valor antigo no arquivo não pode ganhar do novo.
                    let _ = self.remove_from_file(id);
                    return Ok(self.preferred());
                }
                Err(err) if cfg!(windows) => return Err(err),
                Err(_) => {}
            }
        }
        let mut map = self.load_file();
        map.insert(id.to_string(), value.to_string());
        self.save_file(&map)?;
        Ok(Backend::File)
    }

    /// Apaga de todos os lugares; não reclama se não existia.
    pub fn delete(&self, id: &str) {
        if self.keyring {
            keyring::delete(id);
        }
        let _ = self.remove_from_file(id);
    }

    /// Copia o segredo para outro nome (perfil renomeado) e apaga o antigo.
    pub fn rename(&self, from: &str, to: &str) -> Result<(), String> {
        if from == to {
            return Ok(());
        }
        if let Some(value) = self.read(from) {
            self.write(to, &value)?;
            self.delete(from);
        }
        Ok(())
    }

    fn load_file(&self) -> BTreeMap<String, String> {
        std::fs::read(&self.file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save_file(&self, map: &BTreeMap<String, String>) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(map).map_err(|e| e.to_string())?;
        orbit_core::storage::atomic_write_private(&self.file, &bytes).map_err(|e| {
            crate::i18n::trf("Não foi possível guardar o segredo: {err}", &[("err", &e)])
        })
    }

    fn remove_from_file(&self, id: &str) -> Result<(), String> {
        let mut map = self.load_file();
        if map.remove(id).is_none() {
            return Ok(());
        }
        if map.is_empty() {
            let _ = std::fs::remove_file(&self.file);
            return Ok(());
        }
        self.save_file(&map)
    }
}

#[cfg(windows)]
mod keyring {
    pub fn available() -> bool {
        true
    }

    pub fn read(id: &str) -> Option<String> {
        crate::credential_store::read(id)
    }

    pub fn write(id: &str, value: &str) -> Result<(), String> {
        crate::credential_store::write(id, value).map_err(|code| {
            crate::i18n::trf(
                "Não foi possível salvar no Gerenciador de Credenciais (erro {code}).",
                &[("code", &code)],
            )
        })
    }

    pub fn delete(id: &str) {
        crate::credential_store::delete(id);
    }
}

/// `secret-tool` (libsecret). Cada chamada tem prazo, para um chaveiro travado não segurar o
/// app.
#[cfg(target_os = "linux")]
mod keyring {
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const PROGRAM: &str = "secret-tool";
    const SERVICE: &str = "orbit-env";
    const TIMEOUT: Duration = Duration::from_secs(8);

    pub fn available() -> bool {
        std::env::var_os("PATH")
            .map(|path| std::env::split_paths(&path).any(|dir| dir.join(PROGRAM).is_file()))
            .unwrap_or(false)
    }

    /// Roda o `secret-tool` com `input` na entrada; devolve a saída se terminou bem.
    fn run(args: &[&str], input: Option<&str>) -> Option<String> {
        let mut child = Command::new(PROGRAM)
            .args(args)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
            let _ = stdin.write_all(text.as_bytes());
        }
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let mut out = String::new();
                    if let Some(mut stdout) = child.stdout.take() {
                        let _ = stdout.read_to_string(&mut out);
                    }
                    return status.success().then_some(out);
                }
                Ok(None) if started.elapsed() < TIMEOUT => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
    }

    pub fn read(id: &str) -> Option<String> {
        run(&["lookup", "service", SERVICE, "account", id], None).filter(|v| !v.is_empty())
    }

    pub fn write(id: &str, value: &str) -> Result<(), String> {
        let label = format!("Orbit: {id}");
        run(
            &[
                "store", "--label", &label, "service", SERVICE, "account", id,
            ],
            Some(value),
        )
        .map(|_| ())
        .ok_or_else(|| "secret-tool".to_string())
    }

    pub fn delete(id: &str) {
        let _ = run(&["clear", "service", SERVICE, "account", id], None);
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod keyring {
    pub fn available() -> bool {
        false
    }

    pub fn read(_id: &str) -> Option<String> {
        None
    }

    pub fn write(_id: &str, _value: &str) -> Result<(), String> {
        Err(String::new())
    }

    pub fn delete(_id: &str) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("orbit-env-secrets-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn file_store_round_trips_renames_and_deletes() {
        let dir = temp_dir("roundtrip");
        let store = EnvSecrets::file_only(&dir);
        assert_eq!(store.preferred(), Backend::File);
        assert!(!store.has("Orbit/env/F/KEY"));
        assert_eq!(store.write("Orbit/env/F/KEY", "s3cret"), Ok(Backend::File));
        assert_eq!(store.read("Orbit/env/F/KEY").as_deref(), Some("s3cret"));
        store.rename("Orbit/env/F/KEY", "Orbit/env/G/KEY").unwrap();
        assert!(!store.has("Orbit/env/F/KEY"));
        assert_eq!(store.read("Orbit/env/G/KEY").as_deref(), Some("s3cret"));
        store.delete("Orbit/env/G/KEY");
        assert!(!store.has("Orbit/env/G/KEY"));
        assert!(!dir.join(FILE_NAME).exists(), "arquivo vazio é removido");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn secrets_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("perms");
        let store = EnvSecrets::file_only(&dir);
        store.write("Orbit/env/F/KEY", "v").unwrap();
        let mode = std::fs::metadata(dir.join(FILE_NAME))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0, "mode {mode:o}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
