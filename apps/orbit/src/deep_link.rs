//! Endereços `orbit://` para lançadores (Raycast, Alfred, PowerToys Run, Flow Launcher).
//!
//! - `orbit://open?path=<pasta>`: abre a pasta como workspace (ou volta para ele).
//! - `orbit://new-tab[?cwd=<pasta>][&text=<comando>]`: nova aba de shell; `text` fica
//!   digitado no prompt, sem Enter, para a pessoa conferir antes de rodar.
//! - `orbit://palette`: traz o Orbit para frente com a paleta de comandos aberta.
//!
//! Um segundo `orbit <endereço>` entrega o endereço à janela já aberta por uma porta
//! local (127.0.0.1) protegida por um código aleatório guardado na pasta de configuração,
//! e sai. Nenhum endereço roda comando sozinho.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use iced::futures::SinkExt;
use iced::Subscription;

use crate::i18n::{tr, trf};

/// O sistema pode registrar o esquema `orbit://` por esta tela.
pub const REGISTRATION_SUPPORTED: bool = cfg!(any(windows, target_os = "linux"));

const SCHEME: &str = "orbit://";
const INSTANCE_FILE: &str = "instance.lock";
const MAX_LINE: u64 = 8 * 1024;
const MAX_TEXT_CHARS: usize = 2000;

/// Pedido vindo de um endereço `orbit://`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeepLink {
    Open {
        path: PathBuf,
    },
    NewTab {
        cwd: Option<PathBuf>,
        text: Option<String>,
    },
    Palette,
}

/// Lê um endereço `orbit://`. Aceita também uma pasta solta (`orbit /caminho`).
pub fn parse(raw: &str) -> Result<DeepLink, String> {
    let raw = raw.trim();
    let Some(rest) = strip_scheme(raw) else {
        return Ok(DeepLink::Open {
            path: PathBuf::from(raw),
        });
    };
    let (action, query) = match rest.split_once('?') {
        Some((a, q)) => (a, q),
        None => (rest, ""),
    };
    let action = action.trim_end_matches('/').to_ascii_lowercase();
    let params: Vec<(String, String)> = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((k, v)) => (percent_decode(k), percent_decode(v)),
            None => (percent_decode(pair), String::new()),
        })
        .collect();
    let param = |name: &str| {
        params
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
            .filter(|v| !v.trim().is_empty())
    };
    match action.as_str() {
        "open" => {
            let path =
                param("path").ok_or_else(|| tr("orbit://open precisa de ?path=").to_string())?;
            local_folder(&path)?;
            Ok(DeepLink::Open {
                path: PathBuf::from(path),
            })
        }
        "new-tab" | "newtab" | "tab" => Ok(DeepLink::NewTab {
            cwd: match param("cwd") {
                Some(cwd) => {
                    local_folder(&cwd)?;
                    Some(PathBuf::from(cwd))
                }
                None => None,
            },
            text: param("text")
                .map(|t| clean_text(&t))
                .filter(|t| !t.is_empty()),
        }),
        "palette" | "" => Ok(DeepLink::Palette),
        other => Err(trf("ação desconhecida: {action}", &[("action", &other)])),
    }
}

/// Um endereço `orbit://` pode vir de qualquer página da web. Pasta de rede
/// (`\\servidor\pasta`, `//servidor/pasta`) fica de fora: só de olhar se ela existe, o
/// Windows já se conecta ao servidor e entrega o login da pessoa (hash NTLM).
fn local_folder(path: &str) -> Result<(), String> {
    let mut start = path.trim_start().chars();
    let separator = |c: Option<char>| matches!(c, Some('\\' | '/'));
    if separator(start.next()) && separator(start.next()) {
        return Err(tr("orbit:// só abre pastas deste computador").to_string());
    }
    Ok(())
}

fn strip_scheme(raw: &str) -> Option<&str> {
    let head = raw.get(..SCHEME.len())?;
    head.eq_ignore_ascii_case(SCHEME)
        .then(|| &raw[SCHEME.len()..])
}

/// Texto para digitar no prompt: sem quebras de linha nem caracteres de controle, para
/// que nada rode sem a pessoa apertar Enter.
fn clean_text(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c == '\n' || c == '\r' || c == '\t' {
                ' '
            } else {
                c
            }
        })
        .filter(|c| !c.is_control())
        .take(MAX_TEXT_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

pub(crate) fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(b) => {
                        out.push(b);
                        i += 3;
                    }
                    None => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// O endereço passado na linha de comando, se houver (`orbit orbit://...` ou `orbit <pasta>`).
pub fn from_args(args: impl IntoIterator<Item = String>) -> Option<String> {
    args.into_iter().skip(1).find(|arg| {
        strip_scheme(arg).is_some() || (!arg.starts_with('-') && Path::new(arg).is_dir())
    })
}

static PENDING: OnceLock<std::sync::Mutex<Option<String>>> = OnceLock::new();

/// Guarda o endereço da linha de comando para a janela tratar quando abrir.
pub fn set_pending(link: String) {
    let cell = PENDING.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(mut slot) = cell.lock() {
        *slot = Some(link);
    }
}

/// Retira o endereço pendente da linha de comando (só uma vez).
pub fn take_pending() -> Option<String> {
    PENDING.get()?.lock().ok()?.take()
}

fn instance_path(config_dir: &Path) -> PathBuf {
    config_dir.join(INSTANCE_FILE)
}

/// Entrega `link` a um Orbit já aberto. `true` se ele recebeu.
pub fn forward_to_running(config_dir: &Path, link: &str) -> bool {
    let Ok(raw) = std::fs::read_to_string(instance_path(config_dir)) else {
        return false;
    };
    let mut parts = raw.split_whitespace();
    let (Some(port), Some(token)) = (parts.next(), parts.next()) else {
        return false;
    };
    let Ok(port) = port.parse::<u16>() else {
        return false;
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let line = format!("{token} {}\n", link.replace(['\n', '\r'], " "));
    if stream.write_all(line.as_bytes()).is_err() {
        return false;
    }
    let mut reply = String::new();
    BufReader::new(stream)
        .take(16)
        .read_line(&mut reply)
        .is_ok_and(|_| reply.trim() == "ok")
}

fn random_token() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

fn write_instance_file(path: &Path, port: u16, token: &str) -> std::io::Result<()> {
    orbit_core::atomic_write_private(path, format!("{port} {token}\n").as_bytes())
}

/// Escuta endereços vindos de outro processo `orbit` enquanto a janela está aberta.
pub fn subscription(config_dir: PathBuf) -> Subscription<String> {
    Subscription::run_with_id(
        "orbit-deep-link",
        iced::stream::channel(8, move |mut output| async move {
            let (tx, mut rx) = iced::futures::channel::mpsc::unbounded::<String>();
            std::thread::spawn(move || listen(config_dir, tx));
            use iced::futures::StreamExt;
            while let Some(link) = rx.next().await {
                let _ = output.send(link).await;
            }
        }),
    )
}

fn listen(config_dir: PathBuf, tx: iced::futures::channel::mpsc::UnboundedSender<String>) {
    let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) else {
        return;
    };
    let Ok(port) = listener.local_addr().map(|a| a.port()) else {
        return;
    };
    let token = random_token();
    let path = instance_path(&config_dir);
    if write_instance_file(&path, port, &token).is_err() {
        return;
    }
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        if let Some(link) = read_request(stream, &token) {
            if tx.unbounded_send(link).is_err() {
                break;
            }
        }
    }
}

fn read_request(stream: TcpStream, token: &str) -> Option<String> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut reader = BufReader::new(stream.try_clone().ok()?).take(MAX_LINE);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let (got, link) = line.trim_end().split_once(' ')?;
    if got != token {
        return None;
    }
    let mut stream = stream;
    let _ = stream.write_all(b"ok\n");
    Some(link.to_string())
}

/// Registra (ou desfaz) este Orbit como o programa dos endereços `orbit://`.
pub fn set_registered(on: bool) -> Result<(), String> {
    let exe = current_launcher()?;
    imp::set_registered(on, &exe)
}

/// Caminho que o sistema deve abrir: o AppImage quando for o caso, senão o executável.
pub fn current_launcher() -> Result<PathBuf, String> {
    if let Some(appimage) = std::env::var_os("APPIMAGE").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(appimage));
    }
    std::env::current_exe().map_err(|err| err.to_string())
}

#[cfg(windows)]
mod imp {
    #[allow(unused_imports)]
    use crate::i18n::{tr, trf};
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const KEY: &str = r"HKCU\Software\Classes\orbit";

    fn reg(args: &[&str]) -> Result<(), String> {
        let status = Command::new("reg")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map_err(|err| err.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err(trf(
                "o comando reg {args} falhou",
                &[("args", &args.first().copied().unwrap_or(""))],
            ))
        }
    }

    pub fn set_registered(on: bool, exe: &Path) -> Result<(), String> {
        if !on {
            return reg(&["delete", KEY, "/f"]);
        }
        let exe = exe.display().to_string();
        let command = format!("\"{exe}\" \"%1\"");
        let icon = format!("\"{exe}\",0");
        let open_key = format!(r"{KEY}\shell\open\command");
        let icon_key = format!(r"{KEY}\DefaultIcon");
        reg(&["add", KEY, "/ve", "/d", "URL:Orbit", "/f"])?;
        reg(&["add", KEY, "/v", "URL Protocol", "/d", "", "/f"])?;
        reg(&["add", &icon_key, "/ve", "/d", &icon, "/f"])?;
        reg(&["add", &open_key, "/ve", "/d", &command, "/f"])
    }
}

#[cfg(target_os = "linux")]
mod imp {
    #[allow(unused_imports)]
    use crate::i18n::{tr, trf};
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const DESKTOP_FILE: &str = "orbit-url-handler.desktop";

    fn applications_dir() -> Option<PathBuf> {
        let data = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(|home| PathBuf::from(home).join(".local").join("share"))
            })?;
        Some(data.join("applications"))
    }

    pub fn desktop_entry(exe: &Path) -> String {
        let exe = exe.display().to_string().replace('"', "\\\"");
        format!(
            "[Desktop Entry]\nType=Application\nName=Orbit\nExec=\"{exe}\" %u\n\
             Icon=orbit\nTerminal=false\nNoDisplay=true\nMimeType=x-scheme-handler/orbit;\n"
        )
    }

    pub fn set_registered(on: bool, exe: &Path) -> Result<(), String> {
        let dir = applications_dir()
            .ok_or_else(|| tr("pasta de aplicativos não encontrada").to_string())?;
        let path = dir.join(DESKTOP_FILE);
        if !on {
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.to_string()),
            }
            let _ = Command::new("update-desktop-database").arg(&dir).status();
            return Ok(());
        }
        std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
        std::fs::write(&path, desktop_entry(exe)).map_err(|err| err.to_string())?;
        let _ = Command::new("update-desktop-database").arg(&dir).status();
        let status = Command::new("xdg-mime")
            .args(["default", DESKTOP_FILE, "x-scheme-handler/orbit"])
            .status()
            .map_err(|err| format!("xdg-mime: {err}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(tr("xdg-mime não registrou o endereço").to_string())
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    #[allow(unused_imports)]
    use crate::i18n::{tr, trf};
    use std::path::Path;

    pub fn set_registered(_on: bool, _exe: &Path) -> Result<(), String> {
        Err(tr("não disponível neste sistema").to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_actions_and_decodes_parameters() {
        assert_eq!(
            parse("orbit://open?path=%2Fhome%2Fcaio%2Fmeu%20projeto").unwrap(),
            DeepLink::Open {
                path: PathBuf::from("/home/caio/meu projeto")
            }
        );
        assert_eq!(
            parse("ORBIT://new-tab/?cwd=C%3A%5Cdev&text=git+status").unwrap(),
            DeepLink::NewTab {
                cwd: Some(PathBuf::from(r"C:\dev")),
                text: Some("git status".to_string())
            }
        );
        assert_eq!(
            parse("orbit://new-tab").unwrap(),
            DeepLink::NewTab {
                cwd: None,
                text: None
            }
        );
        assert_eq!(parse("orbit://palette").unwrap(), DeepLink::Palette);
        assert_eq!(parse("orbit://").unwrap(), DeepLink::Palette);
        assert!(parse("orbit://open").is_err());
        assert!(parse("orbit://delete-everything").is_err());
        assert_eq!(
            parse("/tmp").unwrap(),
            DeepLink::Open {
                path: PathBuf::from("/tmp")
            }
        );
    }

    #[test]
    fn network_folders_are_refused() {
        for link in [
            "orbit://open?path=%5C%5Catacante%5Cpasta",
            "orbit://open?path=//atacante/pasta",
            "orbit://new-tab?cwd=%5C%5C10.0.0.5%5Cc%24",
            "orbit://new-tab?cwd=%5C/atacante/x",
        ] {
            assert!(parse(link).is_err(), "{link}");
        }
        assert!(parse("orbit://open?path=C%3A%5Cdev").is_ok());
        assert!(parse("orbit://new-tab?cwd=%2Fhome%2Fcaio").is_ok());
    }

    #[test]
    fn typed_text_never_carries_enter_or_control_keys() {
        let DeepLink::NewTab { text, .. } =
            parse("orbit://new-tab?text=rm%20-rf%20x%0Aecho%20oi%0D%1B%5B2J%09fim").unwrap()
        else {
            panic!("expected new-tab");
        };
        let text = text.unwrap();
        assert!(!text.contains(['\n', '\r', '\u{1b}', '\t']), "{text:?}");
        assert_eq!(text, "rm -rf x echo oi [2J fim");
    }

    #[test]
    fn broken_percent_sequences_stay_as_text() {
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("a%zzb"), "a%zzb");
        assert_eq!(percent_decode("%41%42"), "AB");
    }

    #[test]
    fn finds_the_link_among_command_line_arguments() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            from_args(args(&["orbit", "orbit://palette"])),
            Some("orbit://palette".to_string())
        );
        assert_eq!(from_args(args(&["orbit", "--flag"])), None);
        assert_eq!(from_args(args(&["orbit"])), None);
        let dir = std::env::temp_dir().display().to_string();
        assert_eq!(from_args(args(&["orbit", &dir])), Some(dir.clone()));
    }

    #[test]
    fn running_instance_receives_links_and_rejects_wrong_token() {
        let dir = std::env::temp_dir().join(format!("orbit-deeplink-{}", random_token()));
        std::fs::create_dir_all(&dir).unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let token = random_token();
        write_instance_file(&instance_path(&dir), port, &token).unwrap();
        let server_token = token.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(2) {
                if let Some(link) = read_request(stream.unwrap(), &server_token) {
                    tx.send(link).unwrap();
                }
            }
        });

        assert!(forward_to_running(&dir, "orbit://palette"));
        assert_eq!(rx.recv().unwrap(), "orbit://palette");

        // A wrong token gets no answer and no link.
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(b"errado orbit://palette\n").unwrap();
        let mut reply = String::new();
        let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
        let _ = BufReader::new(stream).read_line(&mut reply);
        assert_eq!(reply, "");
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());

        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!forward_to_running(&dir, "orbit://palette"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn desktop_entry_handles_the_orbit_scheme() {
        let entry = imp::desktop_entry(Path::new("/opt/Orbit.AppImage"));
        assert!(entry.contains("Exec=\"/opt/Orbit.AppImage\" %u"));
        assert!(entry.contains("MimeType=x-scheme-handler/orbit;"));
    }
}
