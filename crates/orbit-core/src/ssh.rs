//! Conexões SSH salvas: lista para a paleta a partir do `config.toml` e do `~/.ssh/config`.
//!
//! Nada de senha é guardado: o Orbit só monta a linha `ssh ...` e a digita num terminal novo.
//! A autenticação fica com o próprio `ssh` (chaves, agente ou a senha digitada na hora).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Conexão cadastrada em `config.toml` (`[[ssh_hosts]]`). Não há campo de senha de propósito.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedSshHost {
    /// Nome mostrado na paleta.
    pub name: String,
    /// Endereço ou IP.
    pub host: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// Chave privada a usar (`ssh -i`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity_file: Option<String>,
}

impl SavedSshHost {
    /// Limpa espaços e descarta a entrada se o host ou o usuário tiverem caracteres que não
    /// cabem num endereço (o que também impede injetar opções na linha do `ssh`).
    pub fn sanitized(self) -> Option<Self> {
        let host = self.host.trim().to_string();
        if !is_safe_token(&host) {
            return None;
        }
        let user = self
            .user
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty());
        if user.as_deref().is_some_and(|u| !is_safe_token(u)) {
            return None;
        }
        let name = match self.name.trim() {
            "" => host.clone(),
            n => n.to_string(),
        };
        let identity_file = self
            .identity_file
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty() && !p.chars().any(char::is_control));
        Some(Self {
            name,
            host,
            user,
            port: self.port.filter(|p| *p != 0),
            identity_file,
        })
    }
}

/// De onde veio a conexão.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SshSource {
    Saved,
    SshConfig,
}

/// Conexão pronta para a paleta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshTarget {
    pub name: String,
    /// `usuario@host:porta`, quando conhecido.
    pub detail: String,
    /// Argumentos do `ssh`, sem o programa.
    pub args: Vec<String>,
    pub source: SshSource,
}

impl SshTarget {
    fn from_saved(h: &SavedSshHost) -> Self {
        let mut args = Vec::new();
        if let Some(port) = h.port {
            args.extend(["-p".to_string(), port.to_string()]);
        }
        if let Some(key) = &h.identity_file {
            args.extend(["-i".to_string(), key.clone()]);
        }
        let dest = match &h.user {
            Some(u) => format!("{u}@{}", h.host),
            None => h.host.clone(),
        };
        args.push(dest.clone());
        Self {
            name: h.name.clone(),
            detail: match h.port {
                Some(p) => format!("{dest}:{p}"),
                None => dest,
            },
            args,
            source: SshSource::Saved,
        }
    }
}

/// Um bloco `Host` do `~/.ssh/config` com nome concreto (sem curingas).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SshConfigHost {
    pub alias: String,
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
}

/// Lê os `Host` do texto de um `ssh_config`. Padrões com `*`, `?` ou `!` ficam de fora, e
/// `Include` e `Match` não são seguidos.
pub fn parse_ssh_config(text: &str) -> Vec<SshConfigHost> {
    let mut hosts: Vec<SshConfigHost> = Vec::new();
    // Índices dos hosts abertos pelo último `Host` (um bloco pode ter vários nomes).
    let mut current: Vec<usize> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = match line.split_once(|c: char| c.is_whitespace() || c == '=') {
            Some((k, v)) => (k.trim(), v.trim().trim_start_matches('=').trim()),
            None => continue,
        };
        let key = key.to_ascii_lowercase();
        let value = value.trim_matches('"');
        match key.as_str() {
            "host" => {
                current.clear();
                for alias in value.split_whitespace() {
                    if alias.contains(['*', '?', '!']) || !is_safe_token(alias) {
                        continue;
                    }
                    if hosts.iter().any(|h| h.alias == alias) {
                        continue;
                    }
                    hosts.push(SshConfigHost {
                        alias: alias.to_string(),
                        ..Default::default()
                    });
                    current.push(hosts.len() - 1);
                }
            }
            "match" => current.clear(),
            // A primeira ocorrência vale, como no ssh.
            "hostname" => {
                for &i in &current {
                    hosts[i].hostname.get_or_insert_with(|| value.to_string());
                }
            }
            "user" => {
                for &i in &current {
                    hosts[i].user.get_or_insert_with(|| value.to_string());
                }
            }
            "port" => {
                if let Ok(port) = value.parse::<u16>() {
                    for &i in &current {
                        hosts[i].port.get_or_insert(port);
                    }
                }
            }
            _ => {}
        }
    }
    hosts
}

/// Junta as conexões salvas (primeiro) com os hosts do `~/.ssh/config` que ainda não têm o
/// mesmo nome. Hosts do `ssh_config` conectam só pelo alias, deixando o `ssh` aplicar o arquivo.
pub fn targets(saved: &[SavedSshHost], ssh_config: Option<&str>) -> Vec<SshTarget> {
    let mut out: Vec<SshTarget> = saved
        .iter()
        .cloned()
        .filter_map(SavedSshHost::sanitized)
        .map(|h| SshTarget::from_saved(&h))
        .collect();
    for host in ssh_config.map(parse_ssh_config).unwrap_or_default() {
        if out.iter().any(|t| t.name == host.alias) {
            continue;
        }
        let mut detail = host.hostname.clone().unwrap_or_else(|| host.alias.clone());
        if let Some(u) = &host.user {
            detail = format!("{u}@{detail}");
        }
        if let Some(p) = host.port {
            detail = format!("{detail}:{p}");
        }
        out.push(SshTarget {
            name: host.alias.clone(),
            detail,
            args: vec![host.alias],
            source: SshSource::SshConfig,
        });
    }
    out
}

/// Caminho do `~/.ssh/config` do usuário.
pub fn user_ssh_config_path() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.home_dir().join(".ssh").join("config"))
}

/// Lê o `ssh_config` em `path`, se existir (até 256 KiB).
pub fn read_ssh_config(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 256 * 1024 {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// Como pôr aspas num argumento para o shell que vai receber a linha.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quoting {
    Posix,
    PowerShell,
    Cmd,
}

impl Quoting {
    /// Escolhe pelo nome do programa do shell (`bash`, `pwsh.exe`, `cmd.exe`).
    pub fn for_shell(program: &str) -> Self {
        let base = program.trim().rsplit(['/', '\\']).next().unwrap_or("");
        let stem = base
            .to_ascii_lowercase()
            .trim_end_matches(".exe")
            .to_string();
        match stem.as_str() {
            "pwsh" | "powershell" => Self::PowerShell,
            "cmd" => Self::Cmd,
            _ => Self::Posix,
        }
    }
}

/// Linha de comando para digitar no shell: `ssh` e os argumentos, com aspas onde preciso.
pub fn command_line(args: &[String], quoting: Quoting) -> String {
    let mut line = String::from("ssh");
    for arg in args {
        line.push(' ');
        if !arg.is_empty() && arg.chars().all(|c| is_plain(c) || c == '/' || c == '~') {
            line.push_str(arg);
            continue;
        }
        match quoting {
            Quoting::PowerShell => {
                line.push('\'');
                line.push_str(&arg.replace('\'', "''"));
                line.push('\'');
            }
            Quoting::Posix => {
                line.push('\'');
                line.push_str(&arg.replace('\'', "'\\''"));
                line.push('\'');
            }
            Quoting::Cmd => {
                line.push('"');
                line.push_str(&arg.replace('"', ""));
                line.push('"');
            }
        }
    }
    line
}

fn is_plain(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '@' | ':' | '%' | '[' | ']')
}

/// Host ou usuário aceitável: não vazio, sem começar com `-` e só com caracteres de endereço.
fn is_safe_token(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && s.chars().all(is_plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = "\
# comentário
Host *
    ServerAliveInterval 30

Host prod prod-alias
    HostName 10.0.0.5
    User deploy
    Port 2222

Host dev
  HostName=dev.example.com
  User ana
  User outro

Host !bloqueado ci-?
  User x

Match host foo
  User nao-conta
";

    #[test]
    fn parses_concrete_hosts_only() {
        let hosts = parse_ssh_config(CONFIG);
        let names: Vec<&str> = hosts.iter().map(|h| h.alias.as_str()).collect();
        assert_eq!(names, ["prod", "prod-alias", "dev"]);
        assert_eq!(hosts[0].hostname.as_deref(), Some("10.0.0.5"));
        assert_eq!(hosts[1].port, Some(2222));
        assert_eq!(hosts[2].hostname.as_deref(), Some("dev.example.com"));
        // A primeira ocorrência vale.
        assert_eq!(hosts[2].user.as_deref(), Some("ana"));
    }

    #[test]
    fn saved_hosts_come_first_and_win_on_name() {
        let saved = vec![SavedSshHost {
            name: "dev".into(),
            host: "192.168.0.9".into(),
            user: Some("root".into()),
            port: Some(22),
            identity_file: Some("~/.ssh/id_ed25519".into()),
        }];
        let list = targets(&saved, Some(CONFIG));
        assert_eq!(list[0].name, "dev");
        assert_eq!(list[0].source, SshSource::Saved);
        assert_eq!(
            list[0].args,
            ["-p", "22", "-i", "~/.ssh/id_ed25519", "root@192.168.0.9"]
        );
        assert_eq!(list[0].detail, "root@192.168.0.9:22");
        let names: Vec<&str> = list.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["dev", "prod", "prod-alias"]);
        assert_eq!(list[1].args, ["prod"]);
        assert_eq!(list[1].detail, "deploy@10.0.0.5:2222");
    }

    #[test]
    fn unsafe_entries_are_dropped() {
        let bad = |host: &str, user: Option<&str>| SavedSshHost {
            name: "x".into(),
            host: host.into(),
            user: user.map(Into::into),
            ..Default::default()
        };
        assert!(bad("-oProxyCommand=evil", None).sanitized().is_none());
        assert!(bad("host; rm -rf ~", None).sanitized().is_none());
        assert!(bad("ok.host", Some("a b")).sanitized().is_none());
        assert!(bad("", None).sanitized().is_none());
        let ok = bad(" ok.host ", Some(" ana ")).sanitized().unwrap();
        assert_eq!(
            (ok.host.as_str(), ok.user.as_deref()),
            ("ok.host", Some("ana"))
        );
        let unnamed = SavedSshHost {
            host: "10.1.1.1".into(),
            port: Some(0),
            ..Default::default()
        }
        .sanitized()
        .unwrap();
        assert_eq!(unnamed.name, "10.1.1.1");
        assert_eq!(unnamed.port, None);
    }

    #[test]
    fn command_line_quotes_only_when_needed() {
        let args = vec![
            "-i".to_string(),
            "/home/ana/My Keys/id's".to_string(),
            "ana@host".to_string(),
        ];
        assert_eq!(
            command_line(&args, Quoting::Posix),
            "ssh -i '/home/ana/My Keys/id'\\''s' ana@host"
        );
        assert_eq!(
            command_line(&args, Quoting::PowerShell),
            "ssh -i '/home/ana/My Keys/id''s' ana@host"
        );
        assert_eq!(
            command_line(&args, Quoting::Cmd),
            "ssh -i \"/home/ana/My Keys/id's\" ana@host"
        );
        assert_eq!(command_line(&["prod".into()], Quoting::Posix), "ssh prod");
    }

    #[test]
    fn quoting_follows_the_shell() {
        assert_eq!(Quoting::for_shell("/bin/bash"), Quoting::Posix);
        assert_eq!(Quoting::for_shell("pwsh.exe"), Quoting::PowerShell);
        assert_eq!(
            Quoting::for_shell("C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"),
            Quoting::PowerShell
        );
        assert_eq!(
            Quoting::for_shell("C:\\Windows\\system32\\cmd.exe"),
            Quoting::Cmd
        );
    }
}
