use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;

use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use thiserror::Error;

use crate::integration::{
    default_integration_dir, default_shell, detect_shell_kind, prepare_shell_launch, ShellKind,
};
use crate::osc133::{Osc133Event, Osc133Parser};

/// `less` options used when the user has not set `LESS`. Git's own default is `FRX`; the `X`
/// stops `less` from switching to the alternate screen, so a pager opened by `git log` would be
/// painted into the scrollback as if it were command output. Dropping it lets Blocks Mode hand
/// the whole screen to the pager and return to blocks when it exits.
const DEFAULT_LESS_OPTIONS: &str = "FR";

fn less_options_override(current: Option<&std::ffi::OsStr>) -> Option<&'static str> {
    current.is_none().then_some(DEFAULT_LESS_OPTIONS)
}

/// Pager-related environment defaults for shell sessions, computed from the inherited
/// environment (`lookup`) and whether a `less` binary is on `PATH`. Values the user already set
/// are never overridden.
///
/// - `LESS=FR` (see [`DEFAULT_LESS_OPTIONS`]) so `less` runs on the alternate screen and Blocks
///   Mode hands it the raw grid instead of grouping its pages into a block.
/// - `LESSCHARSET=utf-8` when the locale does not announce UTF-8: the terminal always decodes
///   UTF-8, but `less` under a `C`/`POSIX` locale would print accented text as `<C3><A7>`.
/// - `PAGER=cat` and `GIT_PAGER=cat` when there is no `less`: Git then falls back to `more`,
///   which never uses the alternate screen and paints `--More--` and `...skipping N line`
///   prompts into the command block. Plain output becomes a normal, collapsible block.
fn pager_env_defaults(
    lookup: impl Fn(&str) -> Option<std::ffi::OsString>,
    less_available: bool,
) -> Vec<(&'static str, &'static str)> {
    let mut env = Vec::new();
    if let Some(less) = less_options_override(lookup("LESS").as_deref()) {
        env.push(("LESS", less));
    }
    let locale_is_utf8 = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|key| lookup(key).filter(|v| !v.is_empty()))
        .map(|v| {
            let v = v.to_string_lossy().to_ascii_lowercase();
            v.contains("utf-8") || v.contains("utf8")
        })
        .unwrap_or(false);
    if !locale_is_utf8 && lookup("LESSCHARSET").is_none() {
        env.push(("LESSCHARSET", "utf-8"));
    }
    if !less_available {
        if lookup("PAGER").is_none() {
            env.push(("PAGER", "cat"));
        }
        if lookup("GIT_PAGER").is_none() {
            env.push(("GIT_PAGER", "cat"));
        }
    }
    env
}

fn less_on_path() -> bool {
    let exe = if cfg!(windows) { "less.exe" } else { "less" };
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join(exe).is_file()))
        .unwrap_or(false)
}

#[derive(Debug, Error)]
pub enum PtyError {
    #[error("failed to open PTY: {0}")]
    Open(String),
    #[error("failed to spawn shell '{program}': {reason}")]
    Spawn { program: String, reason: String },
    #[error("failed to acquire PTY stream: {0}")]
    Stream(String),
    #[error("failed to write to PTY: {0}")]
    Write(String),
    #[error("failed to resize PTY: {0}")]
    Resize(String),
}

#[derive(Debug, Clone)]
pub struct ShellConfig {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub cols: u16,
    pub rows: u16,
    pub shell_integration: bool,
    /// Extra environment variables for the child process.
    pub extra_env: Vec<(String, String)>,
}

impl ShellConfig {
    pub fn for_cwd(cwd: impl Into<PathBuf>) -> Self {
        Self::for_cwd_with_shell(cwd, None)
    }

    /// Build a shell configuration using an explicit user-configured shell when non-empty,
    /// falling back to the OS default shell when `custom_shell` is `None` or blank.
    pub fn for_cwd_with_shell(cwd: impl Into<PathBuf>, custom_shell: Option<&str>) -> Self {
        let (program, args) = resolve_shell_program(custom_shell);
        Self {
            program,
            args,
            cwd: cwd.into(),
            cols: 120,
            rows: 32,
            shell_integration: true,
            extra_env: Vec::new(),
        }
    }

    /// Build a raw PTY launch configuration for a local agent CLI binary.
    ///
    /// Never injects shell integration scripts (`shell_integration = false`) so the
    /// agent CLI receives clean arguments and environment. On Windows, `.cmd`/`.bat`
    /// shims (such as global npm CLIs) are wrapped via `cmd.exe /C`.
    pub fn for_agent(program: impl Into<String>, cwd: impl Into<PathBuf>) -> Self {
        Self::for_agent_with_args(program, Vec::new(), cwd)
    }

    /// Like [`Self::for_agent`], passing `args` to the agent CLI.
    pub fn for_agent_with_args(
        program: impl Into<String>,
        args: Vec<String>,
        cwd: impl Into<PathBuf>,
    ) -> Self {
        let raw_program = program.into();
        let comspec = std::env::var("COMSPEC").ok();
        let (resolved_program, args) =
            resolve_agent_launch(&raw_program, &args, cfg!(windows), comspec.as_deref());
        Self {
            program: resolved_program,
            args,
            cwd: cwd.into(),
            cols: 120,
            rows: 32,
            shell_integration: false,
            extra_env: Vec::new(),
        }
    }

    pub fn with_size(mut self, cols: u16, rows: u16) -> Self {
        self.cols = cols.max(2);
        self.rows = rows.max(1);
        self
    }

    pub fn with_shell_integration(mut self, enabled: bool) -> Self {
        self.shell_integration = enabled;
        self
    }

    /// Add environment variables to the child process.
    pub fn with_extra_env(mut self, vars: impl IntoIterator<Item = (String, String)>) -> Self {
        self.extra_env.extend(vars);
        self
    }
}

/// Resolve a user-configured shell path/name into `(program, default_args)`,
/// falling back to [`default_shell`] when unset or whitespace-only.
pub fn resolve_shell_program(custom_shell: Option<&str>) -> (String, Vec<String>) {
    let Some(trimmed) = custom_shell.map(str::trim).filter(|s| !s.is_empty()) else {
        return default_shell();
    };
    let args = match detect_shell_kind(trimmed) {
        ShellKind::PowerShell => vec!["-NoLogo".to_string()],
        _ => Vec::new(),
    };
    (trimmed.to_string(), args)
}

/// Resolve the final executable and argument vector for launching a local agent CLI.
///
/// On Windows, `.cmd` and `.bat` shims cannot be launched directly by `CreateProcessW`,
/// so they are executed through `COMSPEC` / `cmd.exe /C <shim> ...`.
pub fn resolve_agent_launch(
    program: &str,
    args: &[String],
    is_windows: bool,
    comspec: Option<&str>,
) -> (String, Vec<String>) {
    if is_windows {
        let lower = program.trim().to_ascii_lowercase();
        if lower.ends_with(".cmd") || lower.ends_with(".bat") {
            // O `cmd.exe` reinterpreta a linha inteira: `"`, `&`, `|`, `%` e quebras de
            // linha dentro dos argumentos (JSON do `--settings`, contexto do vault) viram
            // comandos ou cortam a linha. Atalhos do npm apontam para um script do Node ou
            // um .exe, que recebem os argumentos sem passar pelo `cmd`.
            if let Some(direct) = npm_shim_launch(Path::new(program.trim()), args) {
                return direct;
            }
            let shell = comspec
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("cmd.exe")
                .to_string();
            let mut wrapped = Vec::with_capacity(args.len() + 2);
            wrapped.push("/C".to_string());
            wrapped.push(program.to_string());
            wrapped.extend(args.iter().cloned());
            return (shell, wrapped);
        }
    }
    (program.to_string(), args.to_vec())
}

/// Para quem inicia a CLI com `std::process::Command` (modo `-p`, orquestrador): no
/// Windows, um atalho `.cmd` do npm vira o Node com o script do pacote. A biblioteca padrão
/// recusa argumentos com quebra de linha para `.cmd` ("batch file arguments are invalid"),
/// e todo prompt tem quebras de linha. Fora desse caso devolve o mesmo programa.
pub fn direct_program(program: &Path, args: Vec<String>) -> (PathBuf, Vec<String>) {
    if cfg!(windows) {
        let lower = program.to_string_lossy().to_ascii_lowercase();
        if lower.ends_with(".cmd") || lower.ends_with(".bat") {
            if let Some((direct, direct_args)) = npm_shim_launch(program, &args) {
                return (PathBuf::from(direct), direct_args);
            }
        }
    }
    (program.to_path_buf(), args)
}

/// Programa e argumentos que um atalho `.cmd` do npm (cmd-shim) roda, para iniciar o
/// alvo sem o `cmd.exe` no meio. `None` quando o arquivo não tem a forma conhecida ou o
/// alvo não existe: aí o chamador volta ao `cmd /C`.
pub fn npm_shim_launch(shim: &Path, args: &[String]) -> Option<(String, Vec<String>)> {
    const MAX_SHIM_BYTES: u64 = 16 * 1024;
    if std::fs::metadata(shim).ok()?.len() > MAX_SHIM_BYTES {
        return None;
    }
    let text = std::fs::read_to_string(shim).ok()?;
    let dir = shim.parent()?;
    let (target, with_node) = parse_npm_shim(&text)?;
    let mut target_path = dir.to_path_buf();
    for part in target
        .split(['\\', '/'])
        .filter(|p| !p.is_empty() && *p != ".")
    {
        if part.contains('%') {
            return None;
        }
        target_path.push(part);
    }
    if !target_path.is_file() {
        return None;
    }
    let target_str = target_path.to_string_lossy().into_owned();
    if with_node {
        let local_node = dir.join("node.exe");
        let node = if local_node.is_file() {
            local_node.to_string_lossy().into_owned()
        } else {
            "node.exe".to_string()
        };
        let mut all = Vec::with_capacity(args.len() + 1);
        all.push(target_str);
        all.extend(args.iter().cloned());
        return Some((node, all));
    }
    Some((target_str, args.to_vec()))
}

/// Lê um atalho do npm: devolve o caminho do alvo relativo à pasta do atalho e se ele roda
/// pelo Node. Reconhece as linhas `"%_prog%"  "%dp0%\pacote\cli.js" %*` (cmd-shim atual),
/// `"%~dp0\node.exe"  "%~dp0\pacote\cli.js" %*` (antigo) e `"%dp0%\pacote\app.exe" %*`.
fn parse_npm_shim(text: &str) -> Option<(String, bool)> {
    let line = text
        .lines()
        .rev()
        .find(|l| l.trim_end().ends_with("%*") && l.contains("dp0"))?;
    let before_args = line.trim_end().strip_suffix("%*")?;
    let quoted: Vec<&str> = before_args
        .split('"')
        .enumerate()
        .filter(|(i, _)| i % 2 == 1)
        .map(|(_, part)| part)
        .collect();
    let last = *quoted.last()?;
    let relative = ["%dp0%", "%~dp0"]
        .iter()
        .find_map(|prefix| last.strip_prefix(prefix))?;
    let lower = relative.to_ascii_lowercase();
    let with_node = if [".js", ".cjs", ".mjs"]
        .iter()
        .any(|ext| lower.ends_with(ext))
    {
        true
    } else if lower.ends_with(".exe") && !before_args.contains("%_prog%") {
        false
    } else {
        return None;
    };
    Some((relative.to_string(), with_node))
}

pub type PtyWaker = Arc<dyn Fn() + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtyEvent {
    /// Raw bytes emitted by the PTY for terminal emulation, stamped by the reader thread
    /// right after `read()` returns (monotonic-derived wall clock), so consumers that drain
    /// many reads in one batch still see when each chunk actually arrived.
    Output(Vec<u8>, std::time::SystemTime),
    /// Semantic shell integration markers parsed in parallel from the same bytes.
    Osc133(Osc133Event),
    Exited,
    Error(String),
}

/// Manages a local PTY shell session with a background reader thread.
///
/// Dropping or calling [`Self::close`] terminates the child process and releases
/// the PTY handles so neither the shell nor the reader thread leaks.
pub struct LocalPtySession {
    shell_name: String,
    pid: Option<u32>,
    master: Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>,
    writer: Arc<Mutex<Option<Box<dyn Write + Send>>>>,
    killer: Mutex<Option<Box<dyn ChildKiller + Send + Sync>>>,
    rx: Mutex<Receiver<PtyEvent>>,
    closed: Arc<AtomicBool>,
    reader_finished: Arc<AtomicBool>,
}

impl LocalPtySession {
    pub fn spawn(config: ShellConfig) -> Result<Self, PtyError> {
        Self::spawn_with_waker(config, None)
    }

    pub fn spawn_with_waker(
        config: ShellConfig,
        waker: Option<PtyWaker>,
    ) -> Result<Self, PtyError> {
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: config.rows,
                cols: config.cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|err| PtyError::Open(err.to_string()))?;

        let (program, args, extra_env) = if config.shell_integration {
            let integration_dir = default_integration_dir();
            match prepare_shell_launch(&config.program, &config.args, &integration_dir, true) {
                Ok(plan) => (plan.program, plan.args, plan.env),
                Err(_) => (config.program.clone(), config.args.clone(), Vec::new()),
            }
        } else {
            (config.program.clone(), config.args.clone(), Vec::new())
        };

        let mut cmd = CommandBuilder::new(&program);
        for arg in &args {
            cmd.arg(arg);
        }
        if config.cwd.exists() {
            cmd.cwd(&config.cwd);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        // Marca os processos abertos pelo Orbit, com ou sem integração de shell.
        cmd.env("ORBIT_SESSION", "1");
        if config.shell_integration {
            for (key, val) in pager_env_defaults(|k| std::env::var_os(k), less_on_path()) {
                cmd.env(key, val);
            }
        }
        for (key, val) in &extra_env {
            cmd.env(key, val);
        }
        for (key, val) in &config.extra_env {
            cmd.env(key, val);
        }

        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|err| PtyError::Spawn {
                program: config.program.clone(),
                reason: err.to_string(),
            })?;

        let pid = child.process_id();
        let killer = child.clone_killer();
        drop(pair.slave);

        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|err| PtyError::Stream(err.to_string()))?;

        let writer = pair
            .master
            .take_writer()
            .map_err(|err| PtyError::Stream(err.to_string()))?;

        let (tx, rx) = mpsc::channel::<PtyEvent>();
        let closed = Arc::new(AtomicBool::new(false));
        let closed_for_thread = Arc::clone(&closed);
        let reader_finished = Arc::new(AtomicBool::new(false));
        let finished_for_thread = Arc::clone(&reader_finished);
        let master = Arc::new(Mutex::new(Some(pair.master)));

        // No Windows a saida do ConPTY so termina quando o pseudoconsole fecha, e nao quando o
        // shell sai: sem isto, `exit` deixava uma aba morta, sem aviso. Outra thread espera o
        // processo e fecha o pseudoconsole; o leitor recebe o fim logo depois.
        #[cfg(windows)]
        let reaper = {
            let master = Arc::clone(&master);
            thread::Builder::new()
                .name("orbit-pty-reaper".to_string())
                .spawn(move || {
                    let _ = child.wait();
                    // Tempo para o ConPTY escrever a ultima saida do processo.
                    thread::sleep(std::time::Duration::from_millis(100));
                    let taken = master.lock().ok().and_then(|mut m| m.take());
                    drop(taken);
                })
                .map_err(|err| PtyError::Stream(err.to_string()))?
        };

        thread::Builder::new()
            .name("orbit-pty-reader".to_string())
            .spawn(move || {
                let mut parser = Osc133Parser::new();
                let mut buf = [0u8; 4096];
                // Wall-clock anchor + monotonic clock: chunk times never go backwards even if
                // the system clock is adjusted while the session is alive.
                let anchor_wall = std::time::SystemTime::now();
                let anchor_mono = std::time::Instant::now();

                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => {
                            if !closed_for_thread.load(Ordering::SeqCst) {
                                let _ = tx.send(PtyEvent::Exited);
                                if let Some(ref wake) = waker {
                                    wake();
                                }
                            }
                            break;
                        }
                        Ok(n) => {
                            if closed_for_thread.load(Ordering::SeqCst) {
                                // Fechar o pseudoconsole do Windows espera alguem ler a saida
                                // que resta: segue lendo, sem usar, ate ele terminar.
                                if cfg!(windows) {
                                    continue;
                                }
                                break;
                            }
                            let chunk = &buf[..n];
                            let at = anchor_wall + anchor_mono.elapsed();
                            if tx.send(PtyEvent::Output(chunk.to_vec(), at)).is_err() {
                                break;
                            }
                            for event in parser.feed(chunk) {
                                if tx.send(PtyEvent::Osc133(event)).is_err() {
                                    break;
                                }
                            }
                            if let Some(ref wake) = waker {
                                wake();
                            }
                        }
                        Err(err) => {
                            if !closed_for_thread.load(Ordering::SeqCst) {
                                let _ = tx.send(PtyEvent::Error(err.to_string()));
                                let _ = tx.send(PtyEvent::Exited);
                                if let Some(ref wake) = waker {
                                    wake();
                                }
                            }
                            break;
                        }
                    }
                }

                // Always reap the child process so it never lingers as a zombie.
                #[cfg(not(windows))]
                let _ = child.wait();
                #[cfg(windows)]
                let _ = reaper.join();
                finished_for_thread.store(true, Ordering::SeqCst);
            })
            .map_err(|err| PtyError::Stream(err.to_string()))?;

        Ok(Self {
            shell_name: config.program,
            pid,
            master,
            writer: Arc::new(Mutex::new(Some(writer))),
            killer: Mutex::new(Some(killer)),
            rx: Mutex::new(rx),
            closed,
            reader_finished,
        })
    }

    /// Current working directory of the PTY child, read from `/proc/<pid>/cwd` (Linux only).
    /// Cheap (one symlink read) and non-blocking; `None` elsewhere or when the process is gone.
    pub fn child_cwd(&self) -> Option<PathBuf> {
        #[cfg(target_os = "linux")]
        {
            let pid = self.pid?;
            std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    }

    /// PID do processo filho do PTY (raiz da arvore de processos da sessao).
    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    pub fn shell_name(&self) -> &str {
        &self.shell_name
    }

    pub fn send_command(&self, command: &str) -> Result<(), PtyError> {
        #[cfg(windows)]
        let line_ending = "\r\n";
        #[cfg(not(windows))]
        let line_ending = "\n";

        let payload = format!("{command}{line_ending}");
        self.write_bytes(payload.as_bytes())
    }

    pub fn send_interrupt(&self) -> Result<(), PtyError> {
        self.write_bytes(&[0x03])
    }

    pub fn write_bytes(&self, bytes: &[u8]) -> Result<(), PtyError> {
        write_locked(&self.writer, bytes)
    }

    /// Handle que escreve no PTY a partir de outra thread. Para de funcionar quando a sessão
    /// fecha (devolve erro).
    pub fn writer(&self) -> PtyWriter {
        PtyWriter(Arc::clone(&self.writer))
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), PtyError> {
        let guard = self
            .master
            .lock()
            .map_err(|_| PtyError::Resize("master lock poisoned".to_string()))?;
        let Some(master) = guard.as_ref() else {
            return Ok(());
        };
        master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|err| PtyError::Resize(err.to_string()))
    }

    pub fn drain_events(&self) -> Vec<PtyEvent> {
        let mut drained = Vec::new();
        if let Ok(rx) = self.rx.lock() {
            while let Ok(ev) = rx.try_recv() {
                drained.push(ev);
            }
        }
        drained
    }

    /// Terminate the child process and release all PTY descriptors.
    ///
    /// Safe to call multiple times; also invoked automatically on [`Drop`].
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);

        if let Ok(mut killer) = self.killer.lock() {
            if let Some(mut k) = killer.take() {
                let _ = k.kill();
            }
        }

        if let Ok(mut writer) = self.writer.lock() {
            let _ = writer.take();
        }

        if let Ok(mut master) = self.master.lock() {
            let _ = master.take();
        }
    }

    pub fn is_reader_finished(&self) -> bool {
        self.reader_finished.load(Ordering::SeqCst)
    }
}

impl Drop for LocalPtySession {
    fn drop(&mut self) {
        self.close();
    }
}

/// Escreve no PTY a partir de qualquer thread; clone barato.
#[derive(Clone)]
pub struct PtyWriter(Arc<Mutex<Option<Box<dyn Write + Send>>>>);

impl PtyWriter {
    pub fn write_bytes(&self, bytes: &[u8]) -> Result<(), PtyError> {
        write_locked(&self.0, bytes)
    }
}

fn write_locked(
    writer: &Mutex<Option<Box<dyn Write + Send>>>,
    bytes: &[u8],
) -> Result<(), PtyError> {
    let mut guard = writer
        .lock()
        .map_err(|_| PtyError::Write("writer lock poisoned".to_string()))?;
    let Some(writer) = guard.as_mut() else {
        return Err(PtyError::Write("PTY session is closed".to_string()));
    };
    writer
        .write_all(bytes)
        .map_err(|err| PtyError::Write(err.to_string()))?;
    writer
        .flush()
        .map_err(|err| PtyError::Write(err.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_shell_returns_non_empty_program() {
        let (program, _args) = default_shell();
        assert!(!program.trim().is_empty());
    }

    #[test]
    fn custom_shell_override_respects_user_choice_and_falls_back_when_blank() {
        let (auto_prog, auto_args) = default_shell();
        assert_eq!(
            resolve_shell_program(None),
            (auto_prog.clone(), auto_args.clone())
        );
        assert_eq!(resolve_shell_program(Some("   ")), (auto_prog, auto_args));

        let (zsh_prog, zsh_args) = resolve_shell_program(Some(" /bin/zsh "));
        assert_eq!(zsh_prog, "/bin/zsh");
        assert!(zsh_args.is_empty());

        let (pwsh_prog, pwsh_args) = resolve_shell_program(Some("pwsh.exe"));
        assert_eq!(pwsh_prog, "pwsh.exe");
        assert_eq!(pwsh_args, vec!["-NoLogo"]);

        let cfg = ShellConfig::for_cwd_with_shell(".", Some("/bin/bash"));
        assert_eq!(cfg.program, "/bin/bash");
        assert!(cfg.shell_integration);
    }

    #[test]
    fn less_defaults_keep_alternate_screen_and_respect_user_value() {
        let option = less_options_override(None).expect("default when LESS is unset");
        assert!(!option.contains('X'));
        assert!(option.contains('R'));
        assert_eq!(
            less_options_override(Some(std::ffi::OsStr::new("-SRX"))),
            None
        );
    }

    #[test]
    fn pager_defaults_respect_user_env_and_missing_less() {
        use std::collections::HashMap;
        use std::ffi::OsString;
        let env_of = |pairs: &[(&str, &str)]| -> HashMap<String, OsString> {
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), OsString::from(v)))
                .collect()
        };

        let empty = env_of(&[]);
        let got = pager_env_defaults(|k| empty.get(k).cloned(), true);
        assert!(got.contains(&("LESS", "FR")));
        assert!(got.contains(&("LESSCHARSET", "utf-8")));
        assert!(!got.iter().any(|(k, _)| *k == "PAGER" || *k == "GIT_PAGER"));

        let utf8 = env_of(&[("LANG", "pt_BR.UTF-8"), ("LESS", "-SRX")]);
        let got = pager_env_defaults(|k| utf8.get(k).cloned(), true);
        assert!(
            got.is_empty(),
            "user LESS and UTF-8 locale must be kept: {got:?}"
        );

        let c_locale_override = env_of(&[("LANG", "en_US.UTF-8"), ("LC_ALL", "C")]);
        let got = pager_env_defaults(|k| c_locale_override.get(k).cloned(), true);
        assert!(got.contains(&("LESSCHARSET", "utf-8")));

        let got = pager_env_defaults(|k| empty.get(k).cloned(), false);
        assert!(got.contains(&("PAGER", "cat")));
        assert!(got.contains(&("GIT_PAGER", "cat")));

        let custom = env_of(&[("PAGER", "most"), ("GIT_PAGER", "delta")]);
        let got = pager_env_defaults(|k| custom.get(k).cloned(), false);
        assert!(!got.iter().any(|(k, _)| *k == "PAGER" || *k == "GIT_PAGER"));
    }

    #[test]
    fn shell_config_clamps_minimum_dimensions() {
        let cfg = ShellConfig::for_cwd(".").with_size(1, 0);
        assert_eq!(cfg.cols, 2);
        assert_eq!(cfg.rows, 1);

        let normal = ShellConfig::for_cwd(".").with_size(132, 42);
        assert_eq!(normal.cols, 132);
        assert_eq!(normal.rows, 42);
    }

    #[test]
    fn agent_config_disables_shell_integration_and_wraps_windows_cmd_shims() {
        let cfg = ShellConfig::for_agent("/usr/local/bin/claude", "/tmp");
        assert!(!cfg.shell_integration);

        let (unix_prog, unix_args) =
            resolve_agent_launch("/usr/local/bin/claude", &[], false, None);
        assert_eq!(unix_prog, "/usr/local/bin/claude");
        assert!(unix_args.is_empty());

        let (win_exe, win_exe_args) = resolve_agent_launch(
            r"C:\tools\codex.exe",
            &["--version".to_string()],
            true,
            None,
        );
        assert_eq!(win_exe, r"C:\tools\codex.exe");
        assert_eq!(win_exe_args, vec!["--version"]);

        let (win_cmd, win_cmd_args) = resolve_agent_launch(
            r"C:\Users\dev\AppData\Roaming\npm\claude.cmd",
            &[],
            true,
            Some(r"C:\Windows\System32\cmd.exe"),
        );
        assert_eq!(win_cmd, r"C:\Windows\System32\cmd.exe");
        assert_eq!(
            win_cmd_args,
            vec!["/C", r"C:\Users\dev\AppData\Roaming\npm\claude.cmd"]
        );
    }

    const CURRENT_NPM_SHIM: &str = "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\nSETLOCAL\r\nCALL :find_dp0\r\n\r\nIF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n  SET PATHEXT=%PATHEXT:;.JS;=;%\r\n)\r\n\r\nendLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \"%dp0%\\node_modules\\@anthropic-ai\\claude-code\\cli.js\" %*\r\n";

    #[test]
    fn parses_npm_cmd_shims() {
        assert_eq!(
            parse_npm_shim(CURRENT_NPM_SHIM),
            Some((
                r"\node_modules\@anthropic-ai\claude-code\cli.js".to_string(),
                true
            ))
        );
        let old = "@IF EXIST \"%~dp0\\node.exe\" (\r\n  \"%~dp0\\node.exe\"  \"%~dp0\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n) ELSE (\r\n  @SETLOCAL\r\n  @SET PATHEXT=%PATHEXT:;.JS;=;%\r\n  node  \"%~dp0\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n)\r\n";
        assert_eq!(
            parse_npm_shim(old),
            Some((
                r"\node_modules\@openai\codex\bin\codex.js".to_string(),
                true
            ))
        );
        let native = "@ECHO off\r\nendLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%dp0%\\node_modules\\tool\\bin\\tool.exe\"   %*\r\n";
        assert_eq!(
            parse_npm_shim(native),
            Some((r"\node_modules\tool\bin\tool.exe".to_string(), false))
        );
        // Qualquer outra forma de .cmd volta para o `cmd /C`.
        assert_eq!(parse_npm_shim("@echo off\r\ncall other.bat %*\r\n"), None);
        assert_eq!(
            parse_npm_shim("\"%dp0%\\run.ps1\" %*\r\n"),
            None,
            "only scripts for Node or .exe targets"
        );
    }

    #[test]
    fn npm_shim_launches_node_without_cmd_so_arguments_stay_intact() {
        let dir = std::env::temp_dir().join(format!("orbit-npm-shim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pkg = dir
            .join("node_modules")
            .join("@anthropic-ai")
            .join("claude-code");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join("cli.js"), "").unwrap();
        let shim = dir.join("claude.cmd");
        std::fs::write(&shim, CURRENT_NPM_SHIM).unwrap();

        let args = vec![
            "--settings".to_string(),
            r#"{"statusLine":{"command":"a | b & c"}}"#.to_string(),
            "linha 1\nlinha \"2\" 50%".to_string(),
        ];
        let (program, launch_args) = resolve_agent_launch(
            &shim.to_string_lossy(),
            &args,
            true,
            Some(r"C:\Windows\System32\cmd.exe"),
        );
        assert_eq!(program, "node.exe");
        assert_eq!(launch_args[0], pkg.join("cli.js").to_string_lossy());
        assert_eq!(&launch_args[1..], &args[..]);

        // Com um node.exe ao lado do atalho, ele tem preferência.
        std::fs::write(dir.join("node.exe"), "").unwrap();
        let (program, _) = resolve_agent_launch(&shim.to_string_lossy(), &args, true, None);
        assert_eq!(program, dir.join("node.exe").to_string_lossy());

        // Alvo que não existe: volta ao `cmd /C`.
        std::fs::remove_file(pkg.join("cli.js")).unwrap();
        let (program, launch_args) =
            resolve_agent_launch(&shim.to_string_lossy(), &args, true, None);
        assert_eq!(program, "cmd.exe");
        assert_eq!(launch_args[0], "/C");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(windows))]
    #[test]
    fn agent_pty_spawns_binary_directly_in_cwd_without_shell_integration() {
        use std::os::unix::fs::PermissionsExt;

        let temp_dir =
            std::env::temp_dir().join(format!("orbit-agent-pty-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).expect("create temp cwd");

        let script_path = temp_dir.join("fake-agent");
        std::fs::write(
            &script_path,
            b"#!/bin/sh\nprintf 'AGENT_CWD=%s|ARGS=%s|ZDOT=%s\\n' \"$PWD\" \"$#\" \"${ZDOTDIR:-none}\"\n",
        )
        .expect("write fake agent script");
        std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake agent");

        let cfg = ShellConfig::for_agent(script_path.to_string_lossy().into_owned(), &temp_dir)
            .with_size(80, 24);
        assert!(!cfg.shell_integration);

        let session = LocalPtySession::spawn(cfg).expect("spawn fake agent in PTY");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut output = String::new();
        let mut saw_exited = false;

        while std::time::Instant::now() < deadline {
            for ev in session.drain_events() {
                match ev {
                    PtyEvent::Output(bytes, _) => {
                        output.push_str(&String::from_utf8_lossy(&bytes));
                    }
                    PtyEvent::Exited => {
                        saw_exited = true;
                    }
                    _ => {}
                }
            }
            if saw_exited {
                break;
            }
            thread::sleep(std::time::Duration::from_millis(20));
        }

        let _ = std::fs::remove_dir_all(&temp_dir);

        assert!(
            saw_exited,
            "expected PtyEvent::Exited, output was: {output:?}"
        );
        assert!(
            output.contains("ARGS=0"),
            "expected no injected arguments, got: {output:?}"
        );
        assert!(
            output.contains("ZDOT=none"),
            "expected no injected ZDOTDIR, got: {output:?}"
        );
        let expected_dir_name = temp_dir.file_name().unwrap().to_string_lossy();
        assert!(
            output.contains(&*expected_dir_name),
            "expected cwd to contain {expected_dir_name}, got: {output:?}"
        );
    }

    #[test]
    fn closing_pty_terminates_child_and_reader_thread_cleanly() {
        let cfg = ShellConfig::for_cwd(".").with_size(80, 24);
        let session = LocalPtySession::spawn(cfg).expect("should spawn local shell PTY");
        session.close();

        // Wait briefly for the reader thread to notice EOF/error and reap the child.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !session.is_reader_finished() && std::time::Instant::now() < deadline {
            thread::sleep(std::time::Duration::from_millis(20));
        }

        assert!(
            session.is_reader_finished(),
            "PTY reader thread should exit promptly after close()"
        );
        assert!(session.write_bytes(b"echo hi\n").is_err());
    }

    #[test]
    fn shell_config_extra_env_builder_accumulates() {
        let cfg = ShellConfig::for_cwd(".")
            .with_extra_env([("A".to_string(), "1".to_string())])
            .with_extra_env([("B".to_string(), "2".to_string())]);
        assert_eq!(
            cfg.extra_env,
            vec![("A".into(), "1".into()), ("B".into(), "2".into())]
        );
        assert!(ShellConfig::for_cwd(".").extra_env.is_empty());
        assert!(ShellConfig::for_agent("claude", ".").extra_env.is_empty());
    }

    #[cfg(not(windows))]
    #[test]
    fn extra_env_reaches_the_child_process() {
        let cfg = ShellConfig {
            program: "/bin/sh".to_string(),
            args: vec![
                "-c".to_string(),
                "printf 'V=%s' \"$ORBIT_PROJECT_VAULTS\"".to_string(),
            ],
            cwd: PathBuf::from("/tmp"),
            cols: 80,
            rows: 24,
            shell_integration: false,
            extra_env: Vec::new(),
        }
        .with_extra_env([("ORBIT_PROJECT_VAULTS".to_string(), "/v1:/v2".to_string())]);
        let session = LocalPtySession::spawn(cfg).expect("should spawn sh");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut out = Vec::new();
        while std::time::Instant::now() < deadline
            && !String::from_utf8_lossy(&out).contains("V=/v1:/v2")
        {
            for ev in session.drain_events() {
                if let PtyEvent::Output(bytes, _) = ev {
                    out.extend(bytes);
                }
            }
            thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            String::from_utf8_lossy(&out).contains("V=/v1:/v2"),
            "child output: {:?}",
            String::from_utf8_lossy(&out)
        );
    }

    #[test]
    fn shell_exit_emits_exited_event_and_finishes_reader() {
        let cfg = ShellConfig::for_cwd(".").with_size(80, 24);
        let session = LocalPtySession::spawn(cfg).expect("should spawn local shell PTY");
        session.send_command("exit").expect("should write exit");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let mut saw_exited = false;
        let mut output = Vec::new();
        while std::time::Instant::now() < deadline && !saw_exited {
            for ev in session.drain_events() {
                match ev {
                    PtyEvent::Output(bytes, _) => output.extend(bytes),
                    PtyEvent::Exited => saw_exited = true,
                    _ => {}
                }
            }
            thread::sleep(std::time::Duration::from_millis(25));
        }

        assert!(
            saw_exited,
            "expected PtyEvent::Exited after shell exit, output: {:?}",
            String::from_utf8_lossy(&output)
        );
        while !session.is_reader_finished() && std::time::Instant::now() < deadline {
            thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            session.is_reader_finished(),
            "reader thread should finish after shell exits"
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn bash_shell_integration_emits_osc133_markers_and_exit_codes() {
        if !std::path::Path::new("/bin/bash").exists() {
            return;
        }

        let cfg = ShellConfig {
            program: "/bin/bash".to_string(),
            args: Vec::new(),
            cwd: PathBuf::from("/tmp"),
            cols: 80,
            rows: 24,
            shell_integration: true,
            extra_env: Vec::new(),
        };

        let session = LocalPtySession::spawn(cfg).expect("should spawn bash with integration");
        let mut osc_events = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);

        // Wait for the initial prompt (133;B) so bash is ready to accept input
        let mut saw_initial_prompt = false;
        while std::time::Instant::now() < deadline {
            for ev in session.drain_events() {
                if let PtyEvent::Osc133(osc) = ev {
                    if matches!(osc, Osc133Event::CommandStart) {
                        saw_initial_prompt = true;
                    }
                    osc_events.push(osc);
                }
            }
            if saw_initial_prompt {
                break;
            }
            thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            saw_initial_prompt,
            "expected initial OSC 133;B from bash integration, got: {osc_events:?}"
        );

        session
            .send_command("echo orbit_ok")
            .expect("send echo command");

        // macOS ships Bash 3.2 (pre-EPOCHREALTIME), so shell-reported duration is omitted there.
        let expect_shell_duration = !cfg!(target_os = "macos");
        let mut saw_ok_finish = false;
        while std::time::Instant::now() < deadline {
            for ev in session.drain_events() {
                if let PtyEvent::Osc133(osc) = ev {
                    if matches!(
                        osc,
                        Osc133Event::CommandFinished {
                            exit_code: Some(0),
                            duration_us,
                        } if duration_us.is_some() || !expect_shell_duration
                    ) {
                        saw_ok_finish = true;
                    }
                    osc_events.push(osc);
                }
            }
            if saw_ok_finish {
                break;
            }
            thread::sleep(std::time::Duration::from_millis(20));
        }

        session
            .send_command("sh -c 'exit 42'")
            .expect("send failing command");

        let mut saw_fail_finish = false;
        while std::time::Instant::now() < deadline {
            for ev in session.drain_events() {
                if let PtyEvent::Osc133(osc) = ev {
                    if matches!(
                        osc,
                        Osc133Event::CommandFinished {
                            exit_code: Some(42),
                            duration_us,
                        } if duration_us.is_some() || !expect_shell_duration
                    ) {
                        saw_fail_finish = true;
                    }
                    osc_events.push(osc);
                }
            }
            if saw_fail_finish {
                break;
            }
            thread::sleep(std::time::Duration::from_millis(20));
        }

        session.close();

        assert!(
            osc_events
                .iter()
                .any(|e| matches!(e, Osc133Event::PromptStart)),
            "expected PromptStart in {osc_events:?}"
        );
        assert!(
            osc_events.iter().any(
                |e| matches!(e, Osc133Event::CommandLine(cmd) if cmd.contains("echo orbit_ok"))
            ),
            "expected CommandLine('echo orbit_ok') in {osc_events:?}"
        );
        assert!(
            osc_events
                .iter()
                .any(|e| matches!(e, Osc133Event::CommandExecuted { .. })),
            "expected CommandExecuted in {osc_events:?}"
        );
        assert!(saw_ok_finish, "expected exit code 0 in {osc_events:?}");
        assert!(saw_fail_finish, "expected exit code 42 in {osc_events:?}");
        assert!(
            osc_events
                .iter()
                .any(|e| matches!(e, Osc133Event::CwdChanged(_))),
            "expected CwdChanged in {osc_events:?}"
        );
    }
}
