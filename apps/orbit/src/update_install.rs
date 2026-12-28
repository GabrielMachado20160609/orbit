//! Installs a new version of the desktop app (Windows and Linux x86_64).
//!
//! `orbit_update` downloads and verifies the file, next to what it replaces. On Linux the swap is
//! an atomic rename. On Windows a detached `.cmd` waits for the app to close: it replaces the
//! portable executable, or runs the new installer silently on an installed copy.

use std::path::{Path, PathBuf};

use orbit_core::remote::self_update_reasons;
use orbit_update::{Progress, Release, Staged, UpdateError};

use crate::i18n::{from_english, tr, trf};

/// Identificador do Orbit no repositorio do winget.
pub const WINGET_PACKAGE_ID: &str = "cpracideli.Orbit";

/// Comando que atualiza uma instalacao feita pelo winget.
pub fn winget_upgrade_command() -> String {
    format!("winget upgrade --id {WINGET_PACKAGE_ID} --exact")
}

/// Caminho dentro das pastas em que o winget guarda pacotes portateis
/// (`...\WinGet\Packages\<id>_<origem>\` ou o atalho em `...\WinGet\Links\`).
pub fn is_winget_path(path: &Path) -> bool {
    let p = path
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    p.contains("\\winget\\packages\\") || p.contains("\\winget\\links\\")
}

/// O Orbit em execucao foi instalado pelo winget. Nesse caso a troca do executavel
/// fica com o winget: trocar o arquivo por fora faz o winget recusar a desinstalacao
/// e a atualizacao seguintes, porque o hash deixa de bater com o que ele registrou.
pub fn installed_by_winget() -> bool {
    cfg!(windows)
        && std::env::current_exe()
            .map(|exe| is_winget_path(&exe))
            .unwrap_or(false)
}

/// Chave de desinstalacao que o instalador (`packaging/windows/orbit.iss`) grava em
/// `HKEY_CURRENT_USER`. O codigo e o `AppId` de la e nunca muda.
#[cfg(any(windows, test))]
const SETUP_UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{7AE72CA8-737A-49CC-AE82-2AC682799184}_is1";

/// `exe` fica direto na pasta `install_dir` (sem diferenciar maiusculas nem `\` final).
#[cfg(any(windows, test))]
fn is_exe_in_dir(exe: &Path, install_dir: &str) -> bool {
    let clean = |text: &str| {
        text.replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    let dir = clean(install_dir);
    let exe = clean(&normalize_windows_path(exe).to_string_lossy());
    !dir.is_empty()
        && exe
            .rsplit_once('\\')
            .is_some_and(|(parent, _)| parent == dir)
}

/// Pasta em que o instalador colocou o Orbit deste usuario.
#[cfg(windows)]
fn setup_install_dir() -> Option<String> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (key, value) = (wide(SETUP_UNINSTALL_KEY), wide("InstallLocation"));
    let mut buf = vec![0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: os ponteiros sao de buffers locais vivos, com o tamanho certo; so leitura.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != 0 {
        return None;
    }
    let len = (size as usize / 2).min(buf.len());
    Some(
        String::from_utf16_lossy(&buf[..len])
            .trim_end_matches('\0')
            .to_string(),
    )
}

/// O Orbit em execucao e a copia do instalador. Ela se atualiza rodando o instalador
/// novo, para a versao em "Aplicativos instalados" e a desinstalacao continuarem certas.
/// O executavel portatil, em qualquer outra pasta, continua trocando a si mesmo.
#[cfg(windows)]
pub fn installed_by_setup() -> bool {
    static CACHE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHE.get_or_init(|| {
        std::env::current_exe()
            .ok()
            .zip(setup_install_dir())
            .is_some_and(|(exe, dir)| is_exe_in_dir(&exe, &dir))
    })
}

#[cfg(not(windows))]
pub fn installed_by_setup() -> bool {
    false
}

/// Arquivo de repositorio que o pacote .rpm instala para o dnf.
pub const DNF_REPO_FILE: &str = "/etc/yum.repos.d/orbit.repo";

/// Comando que atualiza uma instalacao feita pelo dnf.
pub fn dnf_upgrade_command() -> String {
    "sudo dnf upgrade --refresh orbit".to_string()
}

/// Binario instalado por pacote do sistema (`/usr/...`), gerenciado por dnf/apt.
pub fn is_system_package_path(path: &Path) -> bool {
    path.starts_with("/usr/")
}

/// O executavel `target` nao pode ser trocado pelo proprio Orbit: esta num pacote
/// do sistema ou a pasta nao aceita escrita.
pub fn needs_package_manager_for(target: &Path) -> bool {
    is_system_package_path(target) || !target.parent().is_some_and(orbit_update::is_dir_writable)
}

/// No Linux, o Orbit nao consegue trocar o proprio executavel (pacote do sistema ou
/// pasta sem escrita). Calculado uma vez por execucao: o teste de escrita cria um
/// arquivo na pasta e nao pode rodar a cada redesenho da interface.
#[cfg(target_os = "linux")]
pub fn linux_needs_package_manager() -> bool {
    static CACHE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHE.get_or_init(|| {
        install_target()
            .map(|target| needs_package_manager_for(&target))
            .unwrap_or(false)
    })
}

#[cfg(not(target_os = "linux"))]
pub fn linux_needs_package_manager() -> bool {
    false
}

/// O que fazer ao clicar em atualizar quando o Orbit veio de um pacote do sistema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageUpdate {
    /// Fluxo normal: baixar e trocar o executavel.
    Download,
    /// Copiar o comando do dnf (repositorio do Orbit configurado).
    CopyDnfCommand,
    /// Abrir a pagina da release, sem baixar.
    OpenRelease,
}

/// Decide o fluxo da atualizacao antes de qualquer download.
pub fn package_update_plan(needs_package_manager: bool, dnf_repo_present: bool) -> PackageUpdate {
    match (needs_package_manager, dnf_repo_present) {
        (false, _) => PackageUpdate::Download,
        (true, true) => PackageUpdate::CopyDnfCommand,
        (true, false) => PackageUpdate::OpenRelease,
    }
}

/// What the local interface says about a failed update.
pub fn error_text(error: UpdateError) -> &'static str {
    match error {
        UpdateError::Offline => tr("Falha de rede ao baixar a atualização"),
        UpdateError::NoAsset => tr("Atualização sem assinatura publicada; baixe manualmente"),
        UpdateError::Signature => tr("Assinatura da atualização inválida; instalação cancelada"),
        UpdateError::Checksum => tr("Checksum da atualização não confere; instalação cancelada"),
        UpdateError::VersionMismatch => {
            from_english("The signed files belong to another version; installation canceled")
        }
        UpdateError::Disk => tr("Não foi possível gravar o arquivo temporário"),
        UpdateError::Install | UpdateError::RolledBack => {
            from_english("Could not install the update; download the new version manually")
        }
    }
}

/// Why this copy cannot replace itself when a paired device asks, with the command that updates
/// it when there is one.
pub fn remote_unsupported() -> Option<(&'static str, Option<String>)> {
    unsupported_reason(&Installation {
        winget: installed_by_winget(),
        has_asset: crate::update_check::platform_target().is_some(),
        target: install_target().ok().as_deref(),
        dnf_repo: Path::new(DNF_REPO_FILE).exists(),
    })
}

struct Installation<'a> {
    winget: bool,
    has_asset: bool,
    target: Option<&'a Path>,
    dnf_repo: bool,
}

fn unsupported_reason(installation: &Installation) -> Option<(&'static str, Option<String>)> {
    if installation.winget {
        return Some((self_update_reasons::WINGET, Some(winget_upgrade_command())));
    }
    let Some(target) = installation.target else {
        return Some((self_update_reasons::PLATFORM, None));
    };
    if is_system_package_path(target) {
        let command = installation.dnf_repo.then(dnf_upgrade_command);
        return Some((self_update_reasons::SYSTEM_PACKAGE, command));
    }
    if !installation.has_asset {
        return Some((self_update_reasons::PLATFORM, None));
    }
    let writable = target.parent().is_some_and(orbit_update::is_dir_writable);
    (!writable).then_some((self_update_reasons::READ_ONLY, None))
}

/// File that the update replaces: the AppImage, when there is one, or the running executable.
fn install_target() -> Result<PathBuf, UpdateError> {
    if cfg!(target_os = "linux") {
        if let Some(path) = std::env::var_os("APPIMAGE").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(path));
        }
    }
    // Remembered from the first call: after a swap, Linux answers a path ending in " (deleted)".
    static EXE: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    EXE.get_or_init(|| std::env::current_exe().ok())
        .as_deref()
        .map(normalize_windows_path)
        .ok_or(UpdateError::Install)
}

/// Remove o prefixo verbatim `\\?\` que `current_exe()` pode devolver no Windows e que
/// o `cmd.exe` nao entende (`\\?\C:\x` vira `C:\x`; `\\?\UNC\srv\share` vira
/// `\\srv\share`). Caminhos normais passam intactos.
pub fn normalize_windows_path(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

/// Script que atualiza a copia instalada pelo setup. Os dois scripts recebem o `orbit.exe`
/// atual e o arquivo baixado como argumentos: escritos no texto, caminhos com acento
/// (`C:\Users\João`) chegariam errados, porque o `cmd` le o script na pagina de codigo do
/// Windows, e o Orbit fecharia sem atualizar nem reabrir.
pub fn setup_update_script() -> String {
    with_windows_line_endings(include_str!("update_setup.cmd"))
}

/// Script que troca o executavel portatil.
pub fn portable_update_script() -> String {
    with_windows_line_endings(include_str!("update_portable.cmd"))
}

fn with_windows_line_endings(script: &str) -> String {
    script.replace("\r\n", "\n").replace('\n', "\r\n")
}

fn no_permission(target: &Path) -> String {
    let dir = target.parent().unwrap_or(target);
    trf(
        "Sem permissão para gravar em {path}; baixe a nova versão manualmente",
        &[("path", &dir.display())],
    )
}

/// Swaps the program for `staged` and arranges for it to open again. The caller saves everything
/// first and closes the app right after.
pub fn install(staged: &Staged) -> Result<(), String> {
    let target = install_target().map_err(error_text)?;
    if cfg!(windows) {
        install_on_windows(staged, target)
    } else {
        install_on_linux(staged, &target)
    }
}

fn install_on_windows(staged: &Staged, current: PathBuf) -> Result<(), String> {
    if !current.parent().is_some_and(orbit_update::is_dir_writable) {
        return Err(no_permission(&current));
    }
    staged.verify_again().map_err(error_text)?;
    let script = std::env::temp_dir().join(format!("orbit-update-{}.cmd", uuid::Uuid::new_v4()));
    let body = if installed_by_setup() {
        setup_update_script()
    } else {
        portable_update_script()
    };
    std::fs::write(&script, body)
        .map_err(|_| tr("Não foi possível preparar o script de atualização").to_string())?;
    spawn_detached(&script, &[current, normalize_windows_path(staged.path())])
}

#[cfg(target_os = "linux")]
fn install_on_linux(staged: &Staged, target: &Path) -> Result<(), String> {
    orbit_update::install_unix::replace(staged, target, false).map_err(|error| match error {
        UpdateError::Install => no_permission(target),
        other => error_text(other).to_string(),
    })?;
    // Waits for this process to leave before opening the new version.
    std::process::Command::new("sh")
        .arg("-c")
        .arg("sleep 1; exec \"$0\"")
        .arg(target)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|_| tr("Não foi possível reiniciar o Orbit").to_string())
}

#[cfg(not(target_os = "linux"))]
fn install_on_linux(_staged: &Staged, _target: &Path) -> Result<(), String> {
    Err(tr("Atualização automática indisponível nesta plataforma").into())
}

#[cfg(windows)]
fn spawn_detached(script: &Path, args: &[PathBuf]) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let shell = std::env::var_os("ComSpec")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "cmd.exe".into());
    // Com `/s`, o cmd tira so o primeiro e o ultimo par de aspas e mantem os de dentro.
    let mut line = format!("\"{}\"", script.display());
    for arg in args {
        line.push_str(&format!(" \"{}\"", arg.display()));
    }
    std::process::Command::new(shell)
        .args(["/d", "/s", "/c"])
        .raw_arg(format!("\"{line}\""))
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|_| tr("Não foi possível iniciar o script de atualização").to_string())
}

#[cfg(not(windows))]
fn spawn_detached(_script: &Path, _args: &[PathBuf]) -> Result<(), String> {
    Err(tr("Atualização automática disponível apenas no Windows").into())
}

/// What the download thread tells the interface.
#[derive(Debug, Clone)]
pub enum DownloadEvent {
    Progress(Progress),
    Done(Staged),
    Failed(UpdateError),
}

/// Downloads and verifies on its own thread, next to the file that will be replaced.
pub fn download_stream(release: Release) -> impl iced::futures::Stream<Item = DownloadEvent> {
    let (tx, rx) = iced::futures::channel::mpsc::unbounded();
    std::thread::spawn(move || {
        let result = install_target().and_then(|target| {
            let dir = target.parent().ok_or(UpdateError::Install)?;
            crate::update_check::updater().download(&release, dir, |progress| {
                let _ = tx.unbounded_send(DownloadEvent::Progress(progress));
            })
        });
        let _ = tx.unbounded_send(match result {
            Ok(staged) => DownloadEvent::Done(staged),
            Err(error) => DownloadEvent::Failed(error),
        });
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_script_waits_swaps_and_reopens() {
        let s = portable_update_script();
        assert!(
            s.is_ascii(),
            "o cmd le o script na pagina de codigo do Windows"
        );
        assert!(!s.replace("\r\n", "").contains(['\r', '\n']));
        let at = |needle: &str| s.find(needle).unwrap_or_else(|| panic!("{needle}"));
        // Espera a trava de escrita antes do move; move ou copia com erro reabre o atual.
        let lock = at("2>nul (>>\"%~1\" (call )) || (ping -n 2 127.0.0.1 >nul & goto wait)");
        let mv = at("move /y \"%~1\" \"%~1.old\"");
        let cp = at("copy /y \"%~2\" \"%~1\"");
        let start = at("start \"\" \"%~1\"");
        let fail = at("\r\n:fail\r\n");
        assert!(lock < mv && mv < cp && cp < start && start < fail);
        assert!(s[mv..cp].contains("if errorlevel 1 goto failmove"));
        assert!(s[cp..start].contains("if errorlevel 1 goto failcopy"));
        assert!(s[at("\r\n:failcopy\r\n")..fail].contains("move /y \"%~1.old\" \"%~1\""));
        assert!(s[fail..].contains("start \"\" \"%~1\""));
    }

    #[test]
    fn normalize_strips_verbatim_prefix() {
        let n = |p: &str| {
            normalize_windows_path(Path::new(p))
                .to_string_lossy()
                .into_owned()
        };
        assert_eq!(n(r"\\?\C:\Orbit\orbit.exe"), r"C:\Orbit\orbit.exe");
        assert_eq!(n(r"\\?\UNC\srv\share\orbit.exe"), r"\\srv\share\orbit.exe");
        assert_eq!(n(r"C:\Orbit\orbit.exe"), r"C:\Orbit\orbit.exe");
        assert_eq!(n(r"\\srv\share\o.exe"), r"\\srv\share\o.exe");
    }

    #[test]
    fn system_package_paths_and_dnf_command() {
        assert!(is_system_package_path(Path::new("/usr/bin/orbit")));
        assert!(!is_system_package_path(Path::new(
            "/home/ana/.local/bin/orbit"
        )));
        assert!(!is_system_package_path(Path::new("/usrx/orbit")));
        assert_eq!(dnf_upgrade_command(), "sudo dnf upgrade --refresh orbit");
    }

    #[cfg(unix)]
    #[test]
    fn writable_dir_check_accepts_open_and_rejects_missing_dir() {
        let dir = std::env::temp_dir().join(format!("orbit-wr-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!needs_package_manager_for(&dir.join("orbit")));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(needs_package_manager_for(&dir.join("orbit")));
    }

    #[test]
    fn system_package_path_needs_package_manager() {
        // /usr/bin/orbit vem de .rpm/.deb: nunca troca o binario por conta propria,
        // mesmo que a pasta aceite escrita (ex.: rodando como root).
        assert!(needs_package_manager_for(Path::new("/usr/bin/orbit")));
    }

    #[test]
    fn package_update_plan_prefers_dnf_then_release_page() {
        assert_eq!(package_update_plan(false, true), PackageUpdate::Download);
        assert_eq!(package_update_plan(false, false), PackageUpdate::Download);
        assert_eq!(
            package_update_plan(true, true),
            PackageUpdate::CopyDnfCommand
        );
        assert_eq!(package_update_plan(true, false), PackageUpdate::OpenRelease);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn package_manager_detection_is_stable_between_calls() {
        assert_eq!(linux_needs_package_manager(), linux_needs_package_manager());
    }

    #[test]
    fn winget_paths_are_detected() {
        let user = Path::new(
            r"C:\Users\ana\AppData\Local\Microsoft\WinGet\Packages\cpracideli.Orbit_Microsoft.Winget.Source_8wekyb3d8bbwe\orbit-windows-x86_64.exe",
        );
        let machine = Path::new(
            r"C:\Program Files\WinGet\Packages\cpracideli.Orbit_x\orbit-windows-x86_64.exe",
        );
        let link = Path::new(r"C:\Users\ana\AppData\Local\Microsoft\WinGet\Links\orbit.exe");
        assert!(is_winget_path(user));
        assert!(is_winget_path(machine));
        assert!(is_winget_path(link));
        assert!(!is_winget_path(Path::new(
            r"C:\Users\ana\Downloads\orbit-windows-x86_64.exe"
        )));
        assert!(!is_winget_path(Path::new(
            r"C:\Tools\wingetpackages\orbit.exe"
        )));
        assert_eq!(
            winget_upgrade_command(),
            "winget upgrade --id cpracideli.Orbit --exact"
        );
    }

    #[test]
    fn only_the_exe_in_the_install_folder_counts_as_installed() {
        let dir = r"C:\Users\João\AppData\Local\Programs\Orbit\";
        for exe in [
            r"C:\Users\João\AppData\Local\Programs\Orbit\orbit.exe",
            r"\\?\C:\USERS\JOÃO\AppData\Local\Programs\orbit\orbit.exe",
        ] {
            assert!(is_exe_in_dir(Path::new(exe), dir), "{exe}");
        }
        for exe in [
            r"C:\Users\João\Downloads\orbit-windows-x86_64.exe",
            r"C:\Users\João\AppData\Local\Programs\Orbit\backup\orbit.exe",
            r"C:\Users\João\AppData\Local\Programs\Orbit2\orbit.exe",
        ] {
            assert!(!is_exe_in_dir(Path::new(exe), dir), "{exe}");
        }
        assert!(!is_exe_in_dir(Path::new("orbit.exe"), ""));
    }

    #[test]
    fn setup_script_takes_paths_as_arguments_and_matches_the_installer() {
        let s = setup_update_script();
        assert!(
            s.is_ascii(),
            "o cmd le o script na pagina de codigo do Windows"
        );
        assert!(!s.replace("\r\n", "").contains(['\r', '\n']));
        let wait = s.find("(>>\"%~1\" (call ))").unwrap();
        let setup = s.find("start \"\" /wait \"%~2\" /VERYSILENT").unwrap();
        let reopen = s.rfind("start \"\" \"%~1\"").unwrap();
        assert!(wait < setup && setup < reopen);

        // O atualizador e o instalador precisam falar do mesmo aplicativo.
        let iss = include_str!("../../../packaging/windows/orbit.iss");
        let id = iss
            .lines()
            .find_map(|l| l.trim().strip_prefix("AppId={"))
            .unwrap();
        assert!(SETUP_UNINSTALL_KEY.ends_with(&format!("\\{id}_is1")));
        assert!(iss.contains(
            orbit_update::AssetTarget::DesktopWindowsSetup
                .asset_name()
                .trim_end_matches(".exe")
        ));
    }

    #[test]
    fn remote_updates_say_why_they_are_not_possible() {
        let dir = orbit_update::testing::TempDir::new();
        let own = dir.path().join("orbit");
        let missing = dir.path().join("missing").join("orbit");
        let case = |winget, has_asset, target, dnf_repo| {
            unsupported_reason(&Installation {
                winget,
                has_asset,
                target,
                dnf_repo,
            })
        };
        let package = Some(Path::new("/usr/bin/orbit"));
        assert_eq!(case(false, true, Some(&own), true), None);
        assert_eq!(
            case(true, true, Some(&own), false),
            Some(("winget", Some(winget_upgrade_command())))
        );
        assert_eq!(
            case(false, true, package, true),
            Some(("system_package", Some(dnf_upgrade_command())))
        );
        assert_eq!(
            case(false, true, package, false),
            Some(("system_package", None))
        );
        assert_eq!(
            case(false, true, Some(&missing), false),
            Some(("read_only", None))
        );
        assert_eq!(
            case(false, false, Some(&own), false),
            Some(("platform", None))
        );
        assert_eq!(case(false, true, None, false), Some(("platform", None)));
    }
}
