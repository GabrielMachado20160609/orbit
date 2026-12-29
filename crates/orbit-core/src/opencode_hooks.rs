//! Avisos do OpenCode ao Orbit: começou um pedido, abriu um diálogo, terminou.
//!
//! O OpenCode não tem hooks de linha de comando, mas carrega plugins. O do Orbit
//! (`opencode_hooks/plugin.js`) só escuta os eventos e os repassa no formato do Claude Code, que
//! [`crate::agent_hooks::parse`] já lê. Ele entra por [`CONFIG_ENV`], que se soma à configuração
//! da pessoa sem mudar nenhum arquivo dela.
//!
//! Há duas linhas em uso, com o mesmo comando `opencode`. A 2 guarda tudo num serviço único por
//! usuário, que ficaria com a aba e o código de quem o abriu primeiro; por isso as abas dela
//! usam `--standalone`, que a 1 não conhece.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use directories::BaseDirs;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::agent_conversations::valid_id;
use crate::agent_hooks::{self, HookCli, Version, TOKEN_ENV};
use crate::atomic_write_private;

/// Configuração extra do OpenCode, em JSON.
pub const CONFIG_ENV: &str = "OPENCODE_CONFIG_CONTENT";
/// Endereço do ouvinte para esta aba, lido pelo plugin.
const URL_ENV: &str = "ORBIT_HOOK_URL";

/// Versões em que o plugin foi conferido. Antes delas o estado continua lido pela tela.
const MIN_V1: Version = (1, 19, 6);
const MIN_V2: Version = (2, 6, 7);

const OPENCODE: HookCli = HookCli {
    min_version: MIN_V1,
    packages: &["opencode-ai", "@opencode/cli"],
    native: None,
    cache_file: "opencode-version.json",
};

const PLUGIN: &str = include_str!("opencode_hooks/plugin.js");
/// Prazo da pergunta "esta conversa existe?", feita ao reabrir a aba.
const QUERY_TIMEOUT: Duration = Duration::from_secs(5);

/// As duas linhas do OpenCode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    V1,
    V2,
}

/// Argumentos e ambiente que a aba ganha.
pub type Launch = (Vec<String>, Vec<(String, String)>);

/// Linha do OpenCode em `binary`, quando dá para usar o plugin do Orbit agora.
///
/// Com qualquer plugin, a linha 1 só abre depois de instalar as dependências deles na pasta de
/// configuração, o que pode levar minutos na primeira vez. Sem plugin ela instala em segundo
/// plano: a primeira aba fica com o estado lido pela tela, e as próximas já usam o plugin.
pub fn supported(config_dir: &Path, binary: &Path) -> Option<Line> {
    let line = line_of(config_dir, binary)?;
    let ready = line == Line::V2
        || opencode_config_dir().is_some_and(|dir| plugin_dependencies_ready(&dir));
    ready.then_some(line)
}

/// `$XDG_CONFIG_HOME/opencode`, ou `~/.config/opencode` em qualquer sistema.
fn opencode_config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(BaseDirs::new()?.home_dir().join(".config")))
        .map(|dir| dir.join("opencode"))
}

/// O `package-lock.json` só aparece no fim da instalação.
fn plugin_dependencies_ready(dir: &Path) -> bool {
    dir.join("package-lock.json").is_file() && dir.join("node_modules/@opencode-ai/plugin").is_dir()
}

/// The OpenCode line installed at `binary`, when it is a supported one.
pub fn line(config_dir: &Path, binary: &Path) -> Option<Line> {
    line_of(config_dir, binary)
}

fn line_of(config_dir: &Path, binary: &Path) -> Option<Line> {
    match agent_hooks::exact_version(&OPENCODE, config_dir, binary)? {
        version if version.0 == 1 && version >= MIN_V1 => Some(Line::V1),
        version if version.0 == 2 && version >= MIN_V2 => Some(Line::V2),
        _ => None,
    }
}

/// Grava o plugin e devolve o que o carrega na aba. `user` é o [`CONFIG_ENV`] que a pessoa já
/// usa: o plugin se junta a ele. O plugin é igual para todas as abas; o endereço e o código do
/// ouvinte vão no ambiente.
pub fn launch(
    config_dir: &Path,
    line: Line,
    port: u16,
    token: &str,
    tab: Uuid,
    user: Option<&str>,
) -> io::Result<Launch> {
    let dir = std::path::absolute(config_dir)?.join("opencode-plugin");
    let config = config_with_plugin(user, &file_url(&dir)).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{CONFIG_ENV} is not a plain JSON object"),
        )
    })?;
    let manifest = json!({
        "name": "orbit-status",
        "version": env!("CARGO_PKG_VERSION"),
        "type": "module",
        "main": "index.js",
        "exports": { ".": "./index.js", "./server": "./index.js" },
    });
    write_if_changed(&dir.join("package.json"), &manifest.to_string())?;
    write_if_changed(&dir.join("index.js"), PLUGIN)?;
    let args = match line {
        Line::V1 => Vec::new(),
        Line::V2 => vec!["--standalone".to_string()],
    };
    let env = vec![
        (CONFIG_ENV.to_string(), config),
        (URL_ENV.to_string(), agent_hooks::hook_url(port, tab)),
        (TOKEN_ENV.to_string(), token.to_string()),
    ];
    Ok((args, env))
}

/// `true` quando dá para abrir a conversa `id` com `--session`. Na linha 1 um id que sumiu fecha
/// a aba com "Session not found", então a própria CLI é consultada; sem resposta, a aba começa
/// uma conversa nova. A linha 2 cria a conversa que falta.
pub fn can_resume(config_dir: &Path, binary: &Path, id: &str, env: &[(String, String)]) -> bool {
    if !valid_id(id) || !id.starts_with("ses") {
        return false;
    }
    match agent_hooks::exact_version(&OPENCODE, config_dir, binary) {
        Some((1, ..)) => session_in_database(binary, id, env),
        Some((2, ..)) => true,
        _ => false,
    }
}

fn session_in_database(binary: &Path, id: &str, env: &[(String, String)]) -> bool {
    // `valid_id` só deixa letras, números, `-` e `_`: não há o que escapar.
    let query = format!("select id from session where id = '{id}'");
    let mut command = Command::new(binary);
    command
        .args(["db", &query, "--format", "json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command.envs(env.iter().map(|(k, v)| (k, v)));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    let deadline = Instant::now() + QUERY_TIMEOUT;
    while let Ok(None) = child.try_wait() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().is_ok_and(|out| {
        out.status.success() && String::from_utf8_lossy(&out.stdout).contains(&format!("\"{id}\""))
    })
}

/// `user` com o plugin a mais. `None` quando não é um objeto JSON simples: melhor ficar sem os
/// avisos do que trocar a configuração da pessoa.
fn config_with_plugin(user: Option<&str>, url: &str) -> Option<String> {
    let mut config: Value = match user.map(str::trim).filter(|text| !text.is_empty()) {
        Some(text) => serde_json::from_str(text).ok()?,
        None => json!({}),
    };
    config
        .as_object_mut()?
        .entry("plugin")
        .or_insert_with(|| json!([]))
        .as_array_mut()?
        .push(url.into());
    Some(config.to_string())
}

/// `file://` de um caminho absoluto, também no Windows (`file:///C:/...`).
fn file_url(path: &Path) -> String {
    let path = path.to_string_lossy();
    let path = if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.into_owned()
    };
    let mut url = String::from(if path.starts_with('/') {
        "file://"
    } else {
        "file:///"
    });
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~:".contains(&byte) {
            url.push(byte.into());
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    url
}

/// Outra aba pode estar lendo o arquivo: só grava quando muda.
fn write_if_changed(path: &Path, text: &str) -> io::Result<()> {
    if std::fs::read(path).is_ok_and(|old| old == text.as_bytes()) {
        return Ok(());
    }
    atomic_write_private(path, text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_hooks::{conversation, parse, Signal};
    use crate::WaitReason;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orbit-opencode-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_plugin_joins_the_users_config() {
        let config = temp_dir();
        let tab = Uuid::new_v4();
        let user = r#"{"model":"a/b","plugin":["meu"]}"#;
        let (args, env) = launch(&config, Line::V2, 4321, "segredo", tab, Some(user)).unwrap();
        assert_eq!(args, ["--standalone"]);
        let get = |name: &str| env.iter().find(|(k, _)| k == name).unwrap().1.clone();
        let merged: Value = serde_json::from_str(&get(CONFIG_ENV)).unwrap();
        let dir = config.join("opencode-plugin");
        assert_eq!(merged["model"], "a/b");
        assert_eq!(merged["plugin"], json!(["meu", file_url(&dir)]));
        assert_eq!(get(URL_ENV), format!("http://127.0.0.1:4321/hook/{tab}"));
        assert_eq!(get(TOKEN_ENV), "segredo");
        let written = std::fs::read_to_string(dir.join("index.js")).unwrap();
        assert_eq!(written, PLUGIN);
        assert!(dir.join("package.json").is_file());

        let (args, _) = launch(&config, Line::V1, 1, "x", tab, None).unwrap();
        assert!(args.is_empty(), "a linha 1 recusa --standalone");
        for odd in ["// jsonc\n{}", "[]", r#"{"plugin":"x"}"#] {
            assert!(launch(&config, Line::V1, 1, "x", tab, Some(odd)).is_err());
        }
        let _ = std::fs::remove_dir_all(&config);
    }

    #[cfg(unix)]
    #[test]
    fn file_urls_are_escaped() {
        assert_eq!(
            file_url(Path::new("/home/ana/a b#ç")),
            "file:///home/ana/a%20b%23%C3%A7"
        );
    }

    #[test]
    fn the_first_line_waits_for_its_plugin_dependencies() {
        let dir = temp_dir();
        std::fs::create_dir_all(dir.join("node_modules/@opencode-ai/plugin")).unwrap();
        assert!(!plugin_dependencies_ready(&dir), "instalação no meio");
        std::fs::write(dir.join("package-lock.json"), "{}").unwrap();
        assert!(plugin_dependencies_ready(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plugin_bodies_become_signals() {
        let id = "ses_d5183de6cffe2d6NfX2mKWZQ2p";
        let prompt =
            json!({"hook_event_name": "UserPromptSubmit", "prompt": "crie x", "session_id": id});
        assert_eq!(parse(&prompt), Some(Signal::Prompt("crie x".into())));
        assert_eq!(conversation(&prompt), Some(id));
        assert!(valid_id(id));
        let ask = json!({"hook_event_name": "Notification", "session_id": id,
                         "notification_type": "permission_prompt", "message": "shell touch x"});
        assert_eq!(
            parse(&ask),
            Some(Signal::Waiting(
                WaitReason::Permission,
                Some("shell touch x".into())
            ))
        );
        assert_eq!(
            parse(&json!({"hook_event_name": "DialogAnswered"})),
            Some(Signal::Answered)
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_version_decides_the_line_and_the_resume() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir();
        let write = |name: &str, version: &str| {
            let binary = dir.join(name);
            let script = format!(
                "#!/bin/sh\n[ \"$1\" = --version ] && echo '{version}' && exit 0\n\
                 case \"$2\" in *ses_existe*) echo '[{{\"id\": \"ses_existe\"}}]';; *) echo '[]';; esac\n"
            );
            std::fs::write(&binary, script).unwrap();
            std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
            binary
        };
        let (v1, v2) = (write("v1", "1.19.6"), write("v2", "opencode v2.6.7"));
        assert_eq!(line_of(&dir, &v1), Some(Line::V1));
        assert_eq!(line_of(&dir, &v2), Some(Line::V2));
        for old in ["1.19.5", "opencode v2.6.6", "3.0.0", "nada"] {
            assert_eq!(line_of(&dir, &write("old", old)), None, "{old}");
        }
        assert!(can_resume(&dir, &v1, "ses_existe", &[]));
        assert!(!can_resume(&dir, &v1, "ses_sumiu", &[]));
        assert!(!can_resume(&dir, &v1, "ses' or '1'='1", &[]));
        assert!(can_resume(&dir, &v2, "ses_sumiu", &[]));
        assert!(!can_resume(&dir, &v2, "--standalone", &[]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_npm_package_tells_the_line() {
        let dir = temp_dir();
        for (package, version, line) in [
            ("opencode-ai", "1.19.6", Line::V1),
            ("@opencode/cli", "2.6.7", Line::V2),
        ] {
            let package_dir = dir.join("node_modules").join(package);
            let bin = package_dir.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let json = json!({"name": package, "version": version});
            std::fs::write(package_dir.join("package.json"), json.to_string()).unwrap();
            std::fs::write(bin.join("opencode.exe"), "x").unwrap();
            assert_eq!(line_of(&dir, &bin.join("opencode.exe")), Some(line));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
