//! Download e instalacao da nova versao (Windows e Linux x86_64).
//!
//! O download e validado (tamanho, SHA-256 publicado pelo GitHub, cabecalho PE/ELF)
//! antes de qualquer troca. A troca e feita por um script `.cmd` desanexado que espera
//! o app sair: no portatil ele substitui o executavel, na copia instalada roda o
//! instalador novo em silencio.

use std::io::{Read, Write};

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::i18n::{tr, trf};

/// Abaixo disso o arquivo nao pode ser um executavel valido do Orbit.
const MIN_EXE_SIZE: u64 = 1024 * 1024;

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
    is_system_package_path(target) || check_dir_writable(target).is_err()
}

/// No Linux, o Orbit nao consegue trocar o proprio executavel (pacote do sistema ou
/// pasta sem escrita). Calculado uma vez por execucao: o teste de escrita cria um
/// arquivo na pasta e nao pode rodar a cada redesenho da interface.
#[cfg(target_os = "linux")]
pub fn linux_needs_package_manager() -> bool {
    static CACHE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHE.get_or_init(|| {
        linux_target()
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

/// Chave publica GPG usada para assinar os releases (fingerprint ABAF67223F22E2EAF7543702F2D581D8563F8510).
const RELEASE_KEY: &str = include_str!("release_key.asc");
/// Limite para os arquivos pequenos de verificacao (SHA256SUMS e assinatura).
const MAX_VERIFY_FILE: u64 = 64 * 1024;

/// Confere a assinatura GPG destacada de `sums` com a chave publica embutida no app.
pub fn verify_release_signature(sums: &[u8], sig_armored: &str) -> Result<(), String> {
    use pgp::composed::{Deserializable, DetachedSignature, SignedPublicKey};
    let invalid = || tr("Assinatura da atualização inválida; instalação cancelada").to_string();
    let (key, _) = SignedPublicKey::from_string(RELEASE_KEY)
        .map_err(|_| tr("Chave de verificação da atualização inválida").to_string())?;
    let (sig, _) = DetachedSignature::from_string(sig_armored).map_err(|_| invalid())?;
    sig.verify(&key, sums).map_err(|_| invalid())
}

/// SHA-256 (minusculo) que o SHA256SUMS lista para `asset`.
fn sums_line_sha256(sums: &str, asset: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        (name == asset && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

/// Baixa um arquivo pequeno de verificacao (https, com limite de tamanho).
fn fetch_small(url: &str) -> Result<Vec<u8>, String> {
    let failed = || tr("Falha ao baixar a verificação da atualização").to_string();
    if !url.starts_with("https://") {
        return Err(failed());
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(60))
        .user_agent(concat!("orbit/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| failed())?;
    let resp = client.get(url).send().map_err(|_| failed())?;
    if !resp.status().is_success() {
        return Err(failed());
    }
    let mut buf = Vec::new();
    resp.take(MAX_VERIFY_FILE + 1)
        .read_to_end(&mut buf)
        .map_err(|_| failed())?;
    if buf.len() as u64 > MAX_VERIFY_FILE {
        return Err(failed());
    }
    Ok(buf)
}

/// Autentica o SHA-256 publicado pelo GitHub: a assinatura GPG tem de valer sobre o
/// SHA256SUMS da release e a linha do arquivo nele tem de bater com `expected_hex`.
pub fn verify_download(
    checksums: Option<&crate::update_check::ChecksumAssets>,
    expected_hex: &str,
) -> Result<(), String> {
    let assets = checksums
        .ok_or_else(|| tr("Atualização sem assinatura publicada; baixe manualmente").to_string())?;
    let asset = crate::update_check::platform_asset_name()
        .ok_or_else(|| tr("Plataforma sem atualização automática").to_string())?;
    let sums = fetch_small(&assets.sums_url)?;
    let sig = fetch_small(&assets.sig_url)?;
    let sig = String::from_utf8(sig)
        .map_err(|_| tr("Assinatura da atualização inválida; instalação cancelada").to_string())?;
    verify_release_signature(&sums, &sig)?;
    let sums = String::from_utf8(sums)
        .map_err(|_| tr("Checksum da atualização não confere; instalação cancelada").to_string())?;
    let listed = sums_line_sha256(&sums, asset).ok_or_else(|| {
        tr("Verificação da atualização sem entrada para este arquivo").to_string()
    })?;
    if listed != expected_hex.to_ascii_lowercase() {
        return Err(tr("Checksum da atualização não confere; instalação cancelada").into());
    }
    Ok(())
}

/// Caminho temporario do executavel baixado.
pub fn download_path(version: &str) -> PathBuf {
    let safe: String = version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
        .collect();
    let ext = if cfg!(windows) { "exe" } else { "bin" };
    std::env::temp_dir().join(format!("orbit-update-{safe}.{ext}"))
}

/// Cabecalho PE: os dois primeiros bytes sao "MZ".
pub fn looks_like_pe(bytes: &[u8]) -> bool {
    bytes.starts_with(b"MZ")
}

/// Cabecalho ELF: `\x7fELF`.
pub fn looks_like_elf(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x7fELF")
}

/// Valida o arquivo baixado.
pub fn validate_download(len: u64, head: &[u8], expected_size: Option<u64>) -> Result<(), String> {
    if len < MIN_EXE_SIZE {
        return Err(tr("Arquivo baixado pequeno demais para ser o Orbit").into());
    }
    if let Some(expected) = expected_size {
        if expected != len {
            return Err(tr("Tamanho do arquivo baixado difere do publicado").into());
        }
    }
    let ok = if cfg!(windows) {
        looks_like_pe(head)
    } else {
        looks_like_elf(head)
    };
    if !ok {
        return Err(tr("Arquivo baixado não é um executável válido").into());
    }
    Ok(())
}

/// Baixa `url` para `dest` (bloqueante; chame em thread propria).
/// `progress(baixado, total)` e chamado conforme os dados chegam.
pub fn download_blocking(
    url: &str,
    dest: &Path,
    expected_size: Option<u64>,
    expected_sha256: Option<&str>,
    progress: impl Fn(u64, Option<u64>),
) -> Result<(), String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(300))
        .user_agent(concat!("orbit/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| tr("Falha ao preparar o download").to_string())?;
    let mut resp = client
        .get(url)
        .send()
        .map_err(|_| tr("Falha de rede ao baixar a atualização").to_string())?;
    if !resp.status().is_success() {
        return Err(trf(
            "Servidor respondeu {status} ao baixar a atualizacao",
            &[("status", &resp.status().as_u16())],
        ));
    }
    let total = resp.content_length().or(expected_size);
    let result = write_stream(
        &mut resp,
        dest,
        total,
        expected_size,
        expected_sha256,
        &progress,
    );
    if result.is_err() {
        let _ = std::fs::remove_file(dest);
    }
    result
}

fn write_stream(
    reader: &mut impl Read,
    dest: &Path,
    total: Option<u64>,
    expected_size: Option<u64>,
    expected_sha256: Option<&str>,
    progress: &impl Fn(u64, Option<u64>),
) -> Result<(), String> {
    let mut file = std::fs::File::create(dest)
        .map_err(|_| tr("Não foi possível criar o arquivo temporário").to_string())?;
    let mut buf = [0u8; 64 * 1024];
    let mut done = 0u64;
    let mut head = Vec::with_capacity(4);
    let mut hasher = Sha256::new();
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|_| tr("Conexão interrompida durante o download").to_string())?;
        if n == 0 {
            break;
        }
        if head.len() < 4 {
            head.extend_from_slice(&buf[..n.min(4 - head.len())]);
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])
            .map_err(|_| tr("Não foi possível gravar o arquivo temporário").to_string())?;
        done += n as u64;
        progress(done, total);
    }
    file.flush()
        .map_err(|_| tr("Não foi possível gravar o arquivo temporário").to_string())?;
    validate_download(done, &head, expected_size)?;
    if let Some(expected) = expected_sha256 {
        if !sha256_matches(&hasher.finalize(), expected) {
            return Err(tr(
                "O arquivo baixado não confere com o código SHA-256 publicado na versão",
            )
            .into());
        }
    }
    Ok(())
}

/// Compara o SHA-256 calculado com o hex publicado (maiúsculas ou minúsculas).
fn sha256_matches(actual: &[u8], expected_hex: &str) -> bool {
    let expected = expected_hex.trim();
    expected.len() == actual.len() * 2
        && actual
            .iter()
            .zip(expected.as_bytes().chunks(2))
            .all(|(byte, pair)| {
                std::str::from_utf8(pair)
                    .ok()
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
                    == Some(*byte)
            })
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

/// Conteudo do `orbit-update.cmd`: espera o app sair, troca o exe e relanca.
///
/// O Windows deixa renomear um exe em execucao, mas nao abri-lo para escrita. Por
/// isso o laco testa a abertura para escrita (`>>` sem gravar nada) e so depois
/// faz o `move`. Nao depende de PID nem de parsing do `tasklist`. A espera usa
/// `ping` porque `timeout` falha na hora quando nao ha console interativo.
/// Falhas sao registradas em `%TEMP%\orbit-update.log`.
pub fn build_update_script(current_exe: &Path, new_exe: &Path) -> String {
    let cur = normalize_windows_path(current_exe);
    let new = normalize_windows_path(new_exe);
    let cur = cur.display();
    let new = new.display();
    format!(
        "@echo off\r\n\
setlocal\r\n\
set \"log=%TEMP%\\orbit-update.log\"\r\n\
set /a tries=0\r\n\
:wait\r\n\
set /a tries+=1\r\n\
if %tries% gtr 60 goto failwait\r\n\
2>nul (>>\"{cur}\" (call )) || (ping -n 2 127.0.0.1 >nul & goto wait)\r\n\
del /f /q \"{cur}.old\" >nul 2>nul\r\n\
move /y \"{cur}\" \"{cur}.old\" >nul\r\n\
if errorlevel 1 goto failmove\r\n\
copy /y \"{new}\" \"{cur}\" >nul\r\n\
if errorlevel 1 (\r\n\
  move /y \"{cur}.old\" \"{cur}\" >nul\r\n\
  goto failcopy\r\n\
)\r\n\
start \"\" \"{cur}\"\r\n\
del /f /q \"{cur}.old\" >nul 2>nul\r\n\
del /f /q \"{new}\" >nul 2>nul\r\n\
goto end\r\n\
:failwait\r\n\
echo %date% %time% timeout aguardando o Orbit fechar: {cur} >> \"%log%\"\r\n\
goto fail\r\n\
:failmove\r\n\
echo %date% %time% erro no move de {cur} para .old >> \"%log%\"\r\n\
goto fail\r\n\
:failcopy\r\n\
echo %date% %time% erro no copy de {new} para {cur} >> \"%log%\"\r\n\
:fail\r\n\
start \"\" \"{cur}\"\r\n\
:end\r\n\
(goto) 2>nul & del \"%~f0\"\r\n"
    )
}

/// Script que atualiza a copia instalada, com quebras de linha do Windows. Recebe o
/// `orbit.exe` e o instalador como argumentos.
pub fn setup_update_script() -> String {
    include_str!("update_setup.cmd")
        .replace("\r\n", "\n")
        .replace('\n', "\r\n")
}

/// Confirma que da para gravar na pasta do executavel (cria e apaga um arquivo).
fn check_dir_writable(exe: &Path) -> Result<(), String> {
    let dir = exe.parent().unwrap_or_else(|| Path::new("."));
    let probe = dir.join(format!(".orbit-write-test-{}", std::process::id()));
    let ok = std::fs::write(&probe, b"x").is_ok();
    let _ = std::fs::remove_file(&probe);
    if ok {
        Ok(())
    } else {
        Err(trf(
            "Sem permissão para gravar em {path}; baixe a nova versão manualmente",
            &[("path", &dir.display())],
        ))
    }
}

/// Dispara a troca do executavel. O chamador deve fechar o app em seguida.
pub fn install_on_windows(new_exe: &Path) -> Result<(), String> {
    if !cfg!(windows) {
        return install_on_linux(new_exe);
    }
    let current = std::env::current_exe()
        .map(|p| normalize_windows_path(&p))
        .map_err(|_| tr("Não foi possível localizar o executável atual").to_string())?;
    let new_exe = normalize_windows_path(new_exe);
    if !new_exe.is_file() {
        return Err(tr("Arquivo da atualização não encontrado").into());
    }
    check_dir_writable(&current)?;
    let script = std::env::temp_dir().join("orbit-update.cmd");
    let (body, args) = if installed_by_setup() {
        (setup_update_script(), vec![current, new_exe])
    } else {
        (build_update_script(&current, &new_exe), Vec::new())
    };
    std::fs::write(&script, body)
        .map_err(|_| tr("Não foi possível preparar o script de atualização").to_string())?;
    spawn_detached(&script, &args)
}

/// Executavel a substituir no Linux: o AppImage, se houver, senao o binario atual.
#[cfg(unix)]
fn linux_target() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("APPIMAGE").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    std::env::current_exe()
        .map_err(|_| tr("Não foi possível localizar o executável atual").to_string())
}

/// Troca o binario no lugar (rename atomico na mesma pasta) e relanca o app.
#[cfg(unix)]
fn install_on_linux(new_exe: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    if !new_exe.is_file() {
        return Err(tr("Arquivo da atualização não encontrado").into());
    }
    let target = linux_target()?;
    let staged = target.with_extension("update-new");
    let result = (|| -> std::io::Result<()> {
        std::fs::copy(new_exe, &staged)?;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
        // Linux permite renomear sobre um executavel em uso.
        std::fs::rename(&staged, &target)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&staged);
        return Err(trf(
            "Sem permissão para gravar em {path}; baixe a nova versão manualmente",
            &[("path", &target.display())],
        ));
    }
    let _ = std::fs::remove_file(new_exe);
    // Espera o processo atual sair antes de abrir a nova versao.
    std::process::Command::new("sh")
        .arg("-c")
        .arg("sleep 1; exec \"$0\"")
        .arg(&target)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|_| tr("Não foi possível reiniciar o Orbit").to_string())
}

#[cfg(not(unix))]
fn install_on_linux(_new_exe: &Path) -> Result<(), String> {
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

/// Roda o download numa thread propria e entrega eventos por canal.
#[derive(Debug, Clone)]
pub enum DownloadEvent {
    Progress(u8),
    Done(PathBuf),
    Failed(String),
}

pub fn download_stream(
    url: String,
    version: String,
    expected_size: Option<u64>,
    expected_sha256: Option<String>,
    checksums: Option<crate::update_check::ChecksumAssets>,
) -> impl iced::futures::Stream<Item = DownloadEvent> {
    let (tx, rx) = iced::futures::channel::mpsc::unbounded();
    std::thread::spawn(move || {
        let dest = download_path(&version);
        let last = std::cell::Cell::new(255u8);
        let tx_p = tx.clone();
        let res = download_blocking(
            &url,
            &dest,
            expected_size,
            expected_sha256.as_deref(),
            |done, total| {
                let pct = match total {
                    Some(t) if t > 0 => ((done.saturating_mul(100)) / t).min(100) as u8,
                    _ => 0,
                };
                if pct != last.get() {
                    last.set(pct);
                    let _ = tx_p.unbounded_send(DownloadEvent::Progress(pct));
                }
            },
        )
        .and_then(|()| {
            // O SHA-256 do GitHub ja bateu; agora a assinatura GPG da release precisa valer.
            let expected = expected_sha256.as_deref().unwrap_or_default();
            verify_download(checksums.as_ref(), expected).inspect_err(|_| {
                let _ = std::fs::remove_file(&dest);
            })
        });
        let _ = tx.unbounded_send(match res {
            Ok(()) => DownloadEvent::Done(dest),
            Err(e) => DownloadEvent::Failed(e),
        });
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pe_header_detection() {
        assert!(looks_like_pe(b"MZ\x90\x00"));
        assert!(!looks_like_pe(b"<html>"));
        assert!(!looks_like_pe(b"M"));
        assert!(!looks_like_pe(b""));
    }

    #[test]
    fn validation_rules() {
        let big = 2 * 1024 * 1024;
        let magic: &[u8] = if cfg!(windows) { b"MZ" } else { b"\x7fELF" };
        assert!(validate_download(big, magic, None).is_ok());
        assert!(validate_download(big, magic, Some(big)).is_ok());
        assert!(validate_download(100, magic, None).is_err());
        assert!(validate_download(big, magic, Some(big + 1)).is_err());
        assert!(validate_download(big, b"<h", None).is_err());
    }

    #[test]
    fn stream_rejects_small_and_non_pe_and_reports_progress() {
        let dir = std::env::temp_dir().join(format!("orbit-upd-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("a.exe");

        let mut data = vec![0u8; 2 * 1024 * 1024];
        let magic: &[u8] = if cfg!(windows) { b"MZ" } else { b"\x7fELF" };
        data[..magic.len()].copy_from_slice(magic);
        let seen = std::cell::Cell::new(0u64);
        let r = write_stream(
            &mut &data[..],
            &dest,
            Some(data.len() as u64),
            Some(data.len() as u64),
            None,
            &|d, _| seen.set(d),
        );
        assert!(r.is_ok(), "{r:?}");
        assert_eq!(seen.get(), data.len() as u64);

        let html = b"<html>not found</html>".to_vec();
        assert!(write_stream(&mut &html[..], &dest, None, None, None, &|_, _| {}).is_err());

        // Com o SHA-256 publicado: o certo passa (maiúsculas ou minúsculas), outro falha.
        let digest: String = Sha256::digest(&data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        for good in [digest.clone(), digest.to_ascii_uppercase()] {
            let r = write_stream(&mut &data[..], &dest, None, None, Some(&good), &|_, _| {});
            assert!(r.is_ok(), "{r:?}");
        }
        let mut tampered = data.clone();
        tampered[100] ^= 1;
        let r = write_stream(
            &mut &tampered[..],
            &dest,
            None,
            None,
            Some(&digest),
            &|_, _| {},
        );
        assert!(r.is_err());
        assert!(!sha256_matches(&Sha256::digest(&data), &digest[..62]));
        assert!(!sha256_matches(
            &Sha256::digest(&data),
            &format!("{}zz", &digest[..62])
        ));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn script_waits_for_write_unlock_without_pid_matching() {
        let s = build_update_script(
            Path::new(r"C:\Orbit\orbit.exe"),
            Path::new(r"C:\Temp\orbit-update-0.26.0.exe"),
        );
        assert!(!s.contains("tasklist"));
        assert!(!s.contains("find \""));
        assert!(!s.contains("PID"));
        assert!(s.contains("if %tries% gtr 60 goto failwait"));
        assert!(s.contains("ping -n 2 127.0.0.1 >nul"));
        assert!(!s.contains("timeout /t"));
        let mv = "move /y \"C:\\Orbit\\orbit.exe\" \"C:\\Orbit\\orbit.exe.old\"";
        let mv_at = s.find(mv).unwrap();
        let wait_at = s.find(":wait").unwrap();
        let lock = s
            .find("2>nul (>>\"C:\\Orbit\\orbit.exe\" (call )) || (ping -n 2 127.0.0.1 >nul & goto wait)")
            .unwrap();
        let cp = s.find("copy /y").unwrap();
        let restore = s
            .find("move /y \"C:\\Orbit\\orbit.exe.old\" \"C:\\Orbit\\orbit.exe\"")
            .unwrap();
        let start = s.find("start \"\"").unwrap();
        let pre_del = s.find("del /f /q \"C:\\Orbit\\orbit.exe.old\"").unwrap();
        let del = s.rfind("del /f /q \"C:\\Orbit\\orbit.exe.old\"").unwrap();
        assert!(lock < pre_del && pre_del < mv_at);
        // espera a trava de escrita antes do move; move falho vai para :fail
        assert!(wait_at < lock && lock < mv_at && mv_at < cp);
        assert!(s[mv_at..cp].contains("if errorlevel 1 goto failmove"));
        assert!(s.contains("orbit-update.log"));
        assert!(cp < restore && restore < start && start < del);
        assert!(s.contains(r"C:\Temp\orbit-update-0.26.0.exe"));
        // :fail relanca o exe atual
        let fail = s.find(":fail").unwrap();
        assert!(s[fail..].contains("start \"\" \"C:\\Orbit\\orbit.exe\""));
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
    fn script_normalizes_verbatim_paths() {
        let s = build_update_script(
            Path::new(r"\\?\C:\Orbit\orbit.exe"),
            Path::new(r"\\?\C:\Temp\n.exe"),
        );
        assert!(!s.contains(r"\\?\"));
        assert!(s.contains("\"C:\\Orbit\\orbit.exe\""));
    }

    #[test]
    fn elf_header_detection() {
        assert!(looks_like_elf(b"\x7fELF\x02"));
        assert!(!looks_like_elf(b"MZ"));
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
        assert!(check_dir_writable(&dir.join("orbit")).is_ok());
        assert!(!needs_package_manager_for(&dir.join("orbit")));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(check_dir_writable(&dir.join("orbit")).is_err());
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
        assert!(
            iss.contains(crate::update_check::WINDOWS_SETUP_ASSET_NAME.trim_end_matches(".exe"))
        );
    }

    #[test]
    fn download_path_is_sanitized() {
        let p = download_path("../0.26.0");
        assert_eq!(p.parent(), Some(std::env::temp_dir().as_path()));
        assert!(p
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("orbit-update-"));
    }
}

#[cfg(test)]
mod verify_tests {
    use super::*;

    const SUMS: &str = include_str!("testdata/SHA256SUMS");
    const SIG: &str = include_str!("testdata/SHA256SUMS.asc");

    #[test]
    fn accepts_release_signed_with_embedded_key() {
        assert!(verify_release_signature(SUMS.as_bytes(), SIG).is_ok());
    }

    #[test]
    fn rejects_tampered_checksums() {
        let tampered = SUMS.replace("f20016f9", "00000000");
        assert!(verify_release_signature(tampered.as_bytes(), SIG).is_err());
    }

    #[test]
    fn rejects_garbage_signature() {
        assert!(verify_release_signature(SUMS.as_bytes(), "nao e uma assinatura").is_err());
    }

    #[test]
    fn finds_hash_for_asset_only() {
        let hash = "f20016f9c8e33305c3a0852765315044b623200c9f8d7a96e635c0901f169cb5";
        assert_eq!(
            sums_line_sha256(SUMS, "orbit-linux-x86_64").as_deref(),
            Some(hash)
        );
        assert_eq!(sums_line_sha256(SUMS, "orbit-windows-x86_64.exe"), None);
    }
}
