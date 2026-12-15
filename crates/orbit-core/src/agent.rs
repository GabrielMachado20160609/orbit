use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

/// Default silence window after meaningful agent output before transitioning
/// from [`AgentStatus::Running`] to [`AgentStatus::WaitingInput`].
pub const DEFAULT_WAITING_INPUT_MS: i64 = 2_500;

/// Supported local AI coding agent CLIs detected automatically on `PATH`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AgentKind {
    Claude,
    Codex,
    Gemini,
    Agy,
}

fn is_env_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

impl AgentKind {
    /// Ordered catalog of all known local agent CLIs.
    pub const ALL: &'static [AgentKind] = &[
        AgentKind::Claude,
        AgentKind::Codex,
        AgentKind::Gemini,
        AgentKind::Agy,
    ];

    /// Stable lowercase identifier.
    pub fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Gemini => "gemini",
            Self::Agy => "agy",
        }
    }

    /// Human-friendly display name for the launcher UI.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex CLI",
            Self::Gemini => "Gemini CLI",
            Self::Agy => "Antigravity (agy)",
        }
    }

    /// Executable base name searched in `PATH`.
    pub fn binary(self) -> &'static str {
        self.id()
    }

    /// Short title used for agent tabs and sidebar entries (e.g. `claude`, `codex`).
    pub fn tab_title(self) -> &'static str {
        self.id()
    }

    /// Agent CLI started by a shell command line (`claude`, `FOO=1 codex --x`,
    /// `/usr/bin/gemini`, `agy.cmd`), or `None` for any other program.
    pub fn from_command_line(command: &str) -> Option<Self> {
        let program = command
            .split_whitespace()
            .find(|word| !is_env_assignment(word))?;
        let name = program
            .trim_matches(|c| c == '"' || c == '\'')
            .rsplit(['/', '\\'])
            .next()?;
        let lower = name.to_ascii_lowercase();
        let stem = [".exe", ".cmd", ".ps1", ".bat"]
            .iter()
            .find_map(|ext| lower.strip_suffix(ext))
            .unwrap_or(&lower);
        Self::from_id(stem)
    }

    /// Resolve an [`AgentKind`] from its lowercase id/binary name.
    pub fn from_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            "gemini" => Some(Self::Gemini),
            "agy" => Some(Self::Agy),
            _ => None,
        }
    }
}

/// Detection result for a single known local agent CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedAgent {
    pub kind: AgentKind,
    pub id: String,
    pub name: String,
    pub binary: String,
    pub resolved_path: Option<PathBuf>,
}

impl DetectedAgent {
    pub fn new(kind: AgentKind, resolved_path: Option<PathBuf>) -> Self {
        Self {
            kind,
            id: kind.id().to_string(),
            name: kind.display_name().to_string(),
            binary: kind.binary().to_string(),
            resolved_path,
        }
    }

    pub fn is_available(&self) -> bool {
        self.resolved_path.is_some()
    }

    /// Compact path display for the launcher modal (shows last 2-3 segments when long).
    pub fn short_path(&self) -> Option<String> {
        let path = self.resolved_path.as_ref()?;
        Some(shorten_path_display(path))
    }
}

/// Detect all known local agents (`claude`, `codex`, `gemini`, `agy`) using the
/// current process environment (`PATH` and `PATHEXT`).
pub fn detect_agents() -> Vec<DetectedAgent> {
    let path_var = std::env::var_os("PATH");
    let pathext_var = std::env::var_os("PATHEXT");
    detect_agents_from_env(path_var.as_deref(), pathext_var.as_deref(), cfg!(windows))
}

/// Detect all known local agents from explicit `PATH` and `PATHEXT` environment
/// values and target platform rules (`is_windows`).
///
/// Purely driven by its arguments (plus filesystem checks on the listed directories),
/// making it deterministic and cross-platform testable.
pub fn detect_agents_from_env(
    path_var: Option<&OsStr>,
    pathext_var: Option<&OsStr>,
    is_windows: bool,
) -> Vec<DetectedAgent> {
    let dirs = path_var
        .and_then(|v| v.to_str())
        .map(|raw| split_path_entries(raw, is_windows))
        .unwrap_or_default();
    let pathext = pathext_var.and_then(|v| v.to_str());
    detect_agents_in_dirs(&dirs, pathext, is_windows)
}

/// Detect all known local agents by scanning an explicit list of directories.
pub fn detect_agents_in_dirs(
    dirs: &[PathBuf],
    pathext: Option<&str>,
    is_windows: bool,
) -> Vec<DetectedAgent> {
    let extensions = if is_windows {
        parse_windows_pathext(pathext)
    } else {
        Vec::new()
    };

    AgentKind::ALL
        .iter()
        .map(|&kind| {
            let resolved = resolve_binary_in_dirs(kind.binary(), dirs, &extensions, is_windows);
            DetectedAgent::new(kind, resolved)
        })
        .collect()
}

/// Split a `PATH` string using the separator appropriate for `is_windows` (`;` vs `:`).
pub fn split_path_entries(raw: &str, is_windows: bool) -> Vec<PathBuf> {
    let sep = if is_windows { ';' } else { ':' };
    raw.split(sep)
        .filter_map(|part| {
            let mut trimmed = part.trim();
            if is_windows
                && trimmed.len() >= 2
                && trimmed.starts_with('"')
                && trimmed.ends_with('"')
            {
                trimmed = &trimmed[1..trimmed.len() - 1];
            }
            if trimmed.is_empty() {
                None
            } else {
                Some(PathBuf::from(trimmed))
            }
        })
        .collect()
}

/// Parse Windows `PATHEXT` (e.g. `.COM;.EXE;.BAT;.CMD`) into normalized lowercase
/// extensions starting with `.`. Falls back to `[".exe", ".cmd", ".bat", ".com"]`
/// when absent or empty.
pub fn parse_windows_pathext(raw: Option<&str>) -> Vec<String> {
    let mut exts = Vec::new();
    if let Some(value) = raw {
        for item in value.split(';') {
            let trimmed = item.trim();
            if trimmed.is_empty() {
                continue;
            }
            let normalized = if trimmed.starts_with('.') {
                trimmed.to_ascii_lowercase()
            } else {
                format!(".{}", trimmed.to_ascii_lowercase())
            };
            if !exts.contains(&normalized) {
                exts.push(normalized);
            }
        }
    }

    if exts.is_empty() {
        for default_ext in [".exe", ".cmd", ".bat", ".com"] {
            exts.push(default_ext.to_string());
        }
    }
    exts
}

pub(crate) fn resolve_binary_in_dirs(
    binary: &str,
    dirs: &[PathBuf],
    windows_exts: &[String],
    is_windows: bool,
) -> Option<PathBuf> {
    for dir in dirs {
        if !dir.is_dir() {
            continue;
        }

        if is_windows {
            if let Some(found) = find_windows_executable(dir, binary, windows_exts) {
                return Some(found);
            }
        } else {
            let candidate = dir.join(binary);
            if is_unix_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn find_windows_executable(dir: &Path, binary: &str, exts: &[String]) -> Option<PathBuf> {
    // If binary already contains an extension, check it directly first.
    if Path::new(binary).extension().is_some() {
        let direct = dir.join(binary);
        if direct.is_file() {
            return Some(direct);
        }
    }

    // Check PATHEXT candidates in precedence order.
    for ext in exts {
        let lower_name = format!("{binary}{ext}");
        let direct = dir.join(&lower_name);
        if direct.is_file() {
            return Some(direct);
        }

        // On case-sensitive host filesystems (e.g., Linux running Windows PATHEXT tests),
        // also honor case-insensitive Windows filenames such as `CLAUDE.CMD` or `claude.EXE`.
        #[cfg(not(windows))]
        {
            let upper_ext = ext.to_ascii_uppercase();
            let upper_candidate = dir.join(format!("{binary}{upper_ext}"));
            if upper_candidate.is_file() {
                return Some(upper_candidate);
            }
            if let Ok(entries) = std::fs::read_dir(dir) {
                let target_lower = lower_name.to_ascii_lowercase();
                for entry in entries.flatten() {
                    let path = entry.path();
                    if !path.is_file() {
                        continue;
                    }
                    if let Some(name) = entry.file_name().to_str() {
                        if name.to_ascii_lowercase() == target_lower {
                            return Some(path);
                        }
                    }
                }
            }
        }
    }

    None
}

fn is_unix_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }

    #[cfg(not(unix))]
    {
        true
    }
}

fn shorten_path_display(path: &Path) -> String {
    let raw = path.display().to_string();
    let parts: Vec<&str> = raw.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
    if parts.len() <= 3 {
        raw
    } else {
        let tail = &parts[parts.len() - 3..];
        format!(".../{}", tail.join("/"))
    }
}

/// Live lifecycle status of a local AI agent session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentStatus {
    /// Agent process is actively producing output.
    Running,
    /// Agent process is alive and calm (user acknowledged or hasn't received new output yet).
    Idle,
    /// Agent produced meaningful output and went quiet for the silence threshold,
    /// likely waiting for user input or approval.
    WaitingInput,
    /// Agent PTY process has terminated.
    Exited,
}

impl AgentStatus {
    /// Short Portuguese status label for sidebar and badges.
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Rodando",
            Self::Idle => "Ocioso",
            Self::WaitingInput => "Aguardando",
            Self::Exited => "Encerrado",
        }
    }

    /// Descriptive Portuguese status label.
    pub fn description(self) -> &'static str {
        match self {
            Self::Running => "Rodando",
            Self::Idle => "Ocioso",
            Self::WaitingInput => "Aguardando entrada",
            Self::Exited => "Encerrado",
        }
    }

    pub fn is_waiting_input(self) -> bool {
        matches!(self, Self::WaitingInput)
    }

    pub fn is_exited(self) -> bool {
        matches!(self, Self::Exited)
    }
}

/// Deterministic state machine inferring [`AgentStatus`] from PTY output activity,
/// elapsed silence, user focus/input, and process exit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentStateMachine {
    pub kind: AgentKind,
    status: AgentStatus,
    waiting_threshold: Duration,
    last_output_at: Option<DateTime<Utc>>,
    has_unacknowledged_output: bool,
    pending_notification: bool,
    notification_at: Option<DateTime<Utc>>,
    /// Quando a sessao passou a aguardar entrada (vale enquanto o status for `WaitingInput`).
    waiting_since: Option<DateTime<Utc>>,
    /// A espera atual ja foi anunciada desde a ultima entrada do usuario. Redesenhos da tela
    /// sem nada pedido (como o texto de exemplo que gira na caixa vazia do Claude) voltam a
    /// `WaitingInput` sem novo aviso.
    wait_announced: bool,
    /// A espera atual e a primeira desde a ultima entrada do usuario (merece aviso).
    wait_is_new: bool,
}

impl AgentStateMachine {
    pub fn new(kind: AgentKind, started_at: DateTime<Utc>) -> Self {
        Self::with_threshold(
            kind,
            started_at,
            Duration::milliseconds(DEFAULT_WAITING_INPUT_MS),
        )
    }

    pub fn with_threshold(
        kind: AgentKind,
        started_at: DateTime<Utc>,
        waiting_threshold: Duration,
    ) -> Self {
        Self {
            kind,
            status: AgentStatus::Running,
            waiting_threshold: waiting_threshold.max(Duration::milliseconds(100)),
            last_output_at: Some(started_at),
            has_unacknowledged_output: false,
            pending_notification: false,
            notification_at: None,
            waiting_since: None,
            wait_announced: false,
            wait_is_new: false,
        }
    }

    pub fn status(&self) -> AgentStatus {
        self.status
    }

    pub fn has_pending_notification(&self) -> bool {
        self.pending_notification
    }

    pub fn notification_at(&self) -> Option<DateTime<Utc>> {
        self.notification_at
    }

    /// `true` quando a espera atual e a primeira desde a ultima entrada do usuario. Uma volta
    /// a `WaitingInput` so por redesenho da tela devolve `false` e nao deve gerar aviso.
    pub fn wait_is_new(&self) -> bool {
        self.status == AgentStatus::WaitingInput && self.wait_is_new
    }

    /// Desde quando a sessao aguarda entrada; `None` se ela nao esta aguardando.
    /// Continua valendo depois de o aviso ser dispensado.
    pub fn waiting_since(&self) -> Option<DateTime<Utc>> {
        if self.status == AgentStatus::WaitingInput {
            self.waiting_since
        } else {
            None
        }
    }

    /// Record raw PTY output emitted by the agent process.
    ///
    /// Meaningful output transitions the session to [`AgentStatus::Running`] and
    /// clears any stale waiting notification until the next quiet pause.
    pub fn on_output(&mut self, bytes: &[u8], now: DateTime<Utc>) {
        if self.status == AgentStatus::Exited {
            return;
        }
        if !is_meaningful_agent_output(bytes) {
            return;
        }

        self.status = AgentStatus::Running;
        self.last_output_at = Some(now);
        self.has_unacknowledged_output = true;
        self.pending_notification = false;
        self.notification_at = None;
    }

    /// Advance time and infer whether a quiet running agent is now waiting for input.
    ///
    /// Returns `true` when this tick triggered a fresh transition to
    /// [`AgentStatus::WaitingInput`] (raising a pending notification).
    pub fn tick(&mut self, now: DateTime<Utc>) -> bool {
        if self.status != AgentStatus::Running {
            return false;
        }

        let Some(last_output) = self.last_output_at else {
            return false;
        };

        let elapsed = now.signed_duration_since(last_output);
        if elapsed < self.waiting_threshold {
            return false;
        }

        if self.has_unacknowledged_output {
            let fresh = !self.wait_announced;
            self.status = AgentStatus::WaitingInput;
            self.has_unacknowledged_output = false;
            self.wait_is_new = fresh;
            self.wait_announced = true;
            if fresh {
                self.pending_notification = true;
                self.notification_at = Some(now);
                self.waiting_since = Some(now);
            } else if self.waiting_since.is_none() {
                self.waiting_since = Some(now);
            }
            fresh
        } else {
            // Started or resumed without emitting meaningful output yet -> settle to Idle.
            self.status = AgentStatus::Idle;
            false
        }
    }

    /// Record that the user sent input to the agent session.
    ///
    /// Clears any pending notification and transitions `WaitingInput` (or quiet state)
    /// to [`AgentStatus::Idle`] until the agent responds with new output.
    pub fn on_user_input(&mut self) {
        if self.status == AgentStatus::Exited {
            return;
        }
        self.pending_notification = false;
        self.notification_at = None;
        self.has_unacknowledged_output = false;
        self.status = AgentStatus::Idle;
        self.wait_announced = false;
        self.wait_is_new = false;
        self.waiting_since = None;
    }

    /// Record that the user explicitly focused this agent session.
    ///
    /// Clears any pending notification and acknowledges `WaitingInput` -> `Idle`.
    /// Does not interrupt an actively `Running` session.
    pub fn on_focus(&mut self) {
        if self.status == AgentStatus::Exited {
            return;
        }
        self.pending_notification = false;
        self.notification_at = None;
        if self.status == AgentStatus::WaitingInput {
            self.status = AgentStatus::Idle;
            self.has_unacknowledged_output = false;
        }
    }

    /// Dismiss the visual toast/banner without switching focus or clearing `WaitingInput`.
    pub fn dismiss_notification(&mut self) {
        self.pending_notification = false;
        self.notification_at = None;
    }

    /// Record that the agent PTY process has exited.
    pub fn on_exit(&mut self) {
        self.status = AgentStatus::Exited;
        self.has_unacknowledged_output = false;
        self.pending_notification = false;
        self.notification_at = None;
    }
}

/// Returns `true` if a PTY output chunk contains meaningful visible content rather
/// than empty bytes or isolated terminal control/escape noise (such as cursor
/// visibility toggles or bare OSC title queries).
pub fn is_meaningful_agent_output(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }

    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == 0x1b {
            // Skip ANSI escape sequences (CSI, OSC, or 2-byte escapes).
            i += 1;
            if i >= bytes.len() {
                break;
            }
            match bytes[i] {
                b'[' => {
                    // CSI: ESC [ ... final byte 0x40..=0x7E
                    i += 1;
                    while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                }
                b']' => {
                    // OSC: ESC ] ... BEL (0x07) or ST (ESC \)
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                _ => {
                    i += 1;
                }
            }
            continue;
        }

        // Visible ASCII (excluding bare space-only cursor repaints) or UTF-8 multibyte text.
        if (0x21..=0x7e).contains(&b) || b >= 0x80 {
            return true;
        }
        i += 1;
    }

    false
}

#[cfg(test)]
mod tests {

    #[test]
    fn command_line_resolves_agent_clis_and_ignores_other_programs() {
        assert_eq!(
            AgentKind::from_command_line("claude"),
            Some(AgentKind::Claude)
        );
        assert_eq!(
            AgentKind::from_command_line("  ANTHROPIC_LOG=debug claude --resume"),
            Some(AgentKind::Claude)
        );
        assert_eq!(
            AgentKind::from_command_line("/usr/local/bin/codex exec x"),
            Some(AgentKind::Codex)
        );
        assert_eq!(
            AgentKind::from_command_line(r"C:\Tools\Gemini.EXE"),
            Some(AgentKind::Gemini)
        );
        assert_eq!(
            AgentKind::from_command_line("agy.cmd"),
            Some(AgentKind::Agy)
        );
        assert_eq!(AgentKind::from_command_line("git commit"), None);
        assert_eq!(AgentKind::from_command_line("cat claude.md"), None);
        assert_eq!(AgentKind::from_command_line("claudette"), None);
        assert_eq!(AgentKind::from_command_line("A=1 B=2"), None);
        assert_eq!(AgentKind::from_command_line(""), None);
    }
    use super::*;
    use std::fs;
    use uuid::Uuid;

    fn make_temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orbit-agent-test-{label}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn write_file(path: &Path, executable: bool) {
        fs::write(path, b"#!/bin/sh\necho ok\n").expect("write stub binary");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = if executable { 0o755 } else { 0o644 };
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("chmod stub");
        }
        #[cfg(not(unix))]
        let _ = executable;
    }

    #[test]
    fn splits_path_entries_for_unix_and_windows() {
        let unix = split_path_entries("/usr/local/bin::/usr/bin: ", false);
        assert_eq!(
            unix,
            vec![PathBuf::from("/usr/local/bin"), PathBuf::from("/usr/bin")]
        );

        let win = split_path_entries(
            r#"C:\Users\dev\AppData\Roaming\npm;"C:\Program Files\Git\bin";;"#,
            true,
        );
        assert_eq!(
            win,
            vec![
                PathBuf::from(r"C:\Users\dev\AppData\Roaming\npm"),
                PathBuf::from(r"C:\Program Files\Git\bin"),
            ]
        );
    }

    #[test]
    fn parses_windows_pathext_with_defaults_and_deduplication() {
        assert_eq!(
            parse_windows_pathext(None),
            vec![".exe", ".cmd", ".bat", ".com"]
        );
        assert_eq!(
            parse_windows_pathext(Some("")),
            vec![".exe", ".cmd", ".bat", ".com"]
        );
        assert_eq!(
            parse_windows_pathext(Some(".COM;.EXE;bat;.CMD;.exe")),
            vec![".com", ".exe", ".bat", ".cmd"]
        );
    }

    #[test]
    fn detects_unix_executables_in_path_and_skips_non_executables_and_dirs() {
        let bin1 = make_temp_dir("unix-1");
        let bin2 = make_temp_dir("unix-2");

        // `claude` executable in bin1
        write_file(&bin1.join("claude"), true);
        // `codex` is a directory in bin1, executable in bin2 -> should resolve bin2
        fs::create_dir_all(bin1.join("codex")).expect("create codex dir");
        write_file(&bin2.join("codex"), true);
        // `gemini` exists in bin1 without +x on Unix -> should NOT be detected on Unix
        write_file(&bin1.join("gemini"), false);
        // `agy` executable in bin2
        write_file(&bin2.join("agy"), true);

        let path_val = format!("{}:{}", bin1.display(), bin2.display());
        let detected = detect_agents_from_env(Some(OsStr::new(&path_val)), None, false);

        assert_eq!(detected.len(), 4);
        assert_eq!(
            detected[0].resolved_path.as_deref(),
            Some(bin1.join("claude").as_path())
        );
        assert_eq!(
            detected[1].resolved_path.as_deref(),
            Some(bin2.join("codex").as_path())
        );
        #[cfg(unix)]
        assert_eq!(detected[2].resolved_path, None);
        assert_eq!(
            detected[3].resolved_path.as_deref(),
            Some(bin2.join("agy").as_path())
        );

        let _ = fs::remove_dir_all(&bin1);
        let _ = fs::remove_dir_all(&bin2);
    }

    #[test]
    fn detects_windows_executables_respecting_pathext_order() {
        let bin1 = make_temp_dir("win-1");
        let bin2 = make_temp_dir("win-2");

        // claude.cmd (npm shim style)
        write_file(&bin1.join("claude.cmd"), false);
        // codex has both .bat and .exe -> PATHEXT order (.EXE before .BAT) picks .exe
        write_file(&bin1.join("codex.bat"), false);
        write_file(&bin1.join("codex.exe"), false);
        // gemini has uppercase extension in bin2
        write_file(&bin2.join("gemini.CMD"), false);
        // agy.com in bin2
        write_file(&bin2.join("agy.com"), false);

        let path_val = format!("{};{}", bin1.display(), bin2.display());
        let pathext = ".EXE;.CMD;.BAT;.COM";
        let detected =
            detect_agents_from_env(Some(OsStr::new(&path_val)), Some(OsStr::new(pathext)), true);

        assert_eq!(detected.len(), 4);
        assert_eq!(
            detected[0].resolved_path.as_deref(),
            Some(bin1.join("claude.cmd").as_path())
        );
        assert_eq!(
            detected[1].resolved_path.as_deref(),
            Some(bin1.join("codex.exe").as_path())
        );
        assert_eq!(
            detected[2].resolved_path.as_deref(),
            Some(bin2.join("gemini.CMD").as_path())
        );
        assert_eq!(
            detected[3].resolved_path.as_deref(),
            Some(bin2.join("agy.com").as_path())
        );

        let _ = fs::remove_dir_all(&bin1);
        let _ = fs::remove_dir_all(&bin2);
    }

    #[test]
    fn agent_state_machine_transitions_running_waiting_idle_exited_and_notifications() {
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let mut sm =
            AgentStateMachine::with_threshold(AgentKind::Claude, t0, Duration::milliseconds(2_500));

        assert_eq!(sm.status(), AgentStatus::Running);
        assert!(!sm.has_pending_notification());

        // Control-only ANSI noise should not count as meaningful output.
        sm.on_output(
            b"\x1b[?25h\x1b]0;claude\x07",
            t0 + Duration::milliseconds(200),
        );
        // Without meaningful output, silence settles into Idle (no false waiting notification).
        assert!(!sm.tick(t0 + Duration::seconds(3)));
        assert_eq!(sm.status(), AgentStatus::Idle);
        assert!(!sm.has_pending_notification());

        // Agent emits real text -> Running.
        let t1 = t0 + Duration::seconds(4);
        sm.on_output(b"Should I apply this patch? [y/n] ", t1);
        assert_eq!(sm.status(), AgentStatus::Running);
        assert!(!sm.has_pending_notification());

        // Before threshold (2.0s) -> still Running.
        assert!(!sm.tick(t1 + Duration::seconds(2)));
        assert_eq!(sm.status(), AgentStatus::Running);

        // After threshold (2.5s) -> WaitingInput + pending notification!
        assert!(sm.tick(t1 + Duration::milliseconds(2_500)));
        assert_eq!(sm.status(), AgentStatus::WaitingInput);
        assert!(sm.has_pending_notification());

        // Subsequent ticks do not re-trigger notification.
        assert!(!sm.tick(t1 + Duration::seconds(5)));
        assert!(sm.has_pending_notification());

        // User sends input -> clears notification and enters Idle.
        sm.on_user_input();
        assert_eq!(sm.status(), AgentStatus::Idle);
        assert!(!sm.has_pending_notification());

        // Silence after user input with no agent reply stays Idle.
        assert!(!sm.tick(t1 + Duration::seconds(10)));
        assert_eq!(sm.status(), AgentStatus::Idle);

        // Agent responds again and pauses -> WaitingInput again.
        let t2 = t1 + Duration::seconds(11);
        sm.on_output(b"Applied patch cleanly.\r\n> ", t2);
        assert_eq!(sm.status(), AgentStatus::Running);
        assert!(sm.tick(t2 + Duration::seconds(3)));
        assert_eq!(sm.status(), AgentStatus::WaitingInput);
        assert!(sm.has_pending_notification());

        // Focusing the session clears notification and moves to Idle.
        sm.on_focus();
        assert_eq!(sm.status(), AgentStatus::Idle);
        assert!(!sm.has_pending_notification());

        // Process exit -> Exited and ignores subsequent output/ticks.
        sm.on_exit();
        assert_eq!(sm.status(), AgentStatus::Exited);
        assert!(!sm.has_pending_notification());
        sm.on_output(b"late bytes", t2 + Duration::seconds(20));
        assert_eq!(sm.status(), AgentStatus::Exited);
    }

    #[test]
    fn screen_redraws_without_user_input_do_not_announce_a_new_wait() {
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let mut sm =
            AgentStateMachine::with_threshold(AgentKind::Claude, t0, Duration::milliseconds(2_500));

        // Nova sessao: a tela inicial aparece e para -> um aviso.
        sm.on_output(
            b"Welcome to Claude Code\r\n> ",
            t0 + Duration::milliseconds(300),
        );
        assert!(sm.tick(t0 + Duration::seconds(3)));
        assert!(sm.wait_is_new());

        // Olhar a aba reconhece a espera.
        sm.on_focus();
        assert_eq!(sm.status(), AgentStatus::Idle);

        // O texto de exemplo da caixa vazia gira varias vezes: volta a aguardar, sem aviso.
        for i in 0..5 {
            let at = t0 + Duration::seconds(10 + i * 5);
            sm.on_output(b"> Try \"fix the failing test\"", at);
            assert_eq!(sm.status(), AgentStatus::Running);
            assert!(!sm.tick(at + Duration::seconds(3)));
            assert_eq!(sm.status(), AgentStatus::WaitingInput);
            assert!(!sm.wait_is_new());
            assert!(!sm.has_pending_notification());
        }

        // Depois da primeira mensagem, a proxima pausa do agente volta a avisar.
        sm.on_user_input();
        let t1 = t0 + Duration::seconds(60);
        sm.on_output(b"Done. Anything else?", t1);
        assert!(sm.tick(t1 + Duration::seconds(3)));
        assert!(sm.wait_is_new());
        assert!(sm.has_pending_notification());
    }

    #[test]
    fn dismiss_notification_keeps_waiting_status_until_focused_or_input() {
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let mut sm = AgentStateMachine::new(AgentKind::Codex, t0);
        sm.on_output(
            b"Ready for instructions\n",
            t0 + Duration::milliseconds(100),
        );
        assert!(sm.tick(t0 + Duration::seconds(4)));
        assert_eq!(sm.status(), AgentStatus::WaitingInput);
        assert!(sm.has_pending_notification());

        sm.dismiss_notification();
        assert!(!sm.has_pending_notification());
        assert_eq!(sm.status(), AgentStatus::WaitingInput);
        assert_eq!(sm.waiting_since(), Some(t0 + Duration::seconds(4)));

        sm.on_focus();
        assert_eq!(sm.status(), AgentStatus::Idle);
        assert_eq!(sm.waiting_since(), None);
    }

    #[test]
    fn status_labels_are_clean_portuguese_without_emojis() {
        for status in [
            AgentStatus::Running,
            AgentStatus::Idle,
            AgentStatus::WaitingInput,
            AgentStatus::Exited,
        ] {
            let label = status.label();
            assert!(!label.is_empty());
            assert!(label.chars().all(|c| c.is_ascii_alphabetic()));
        }
        assert_eq!(AgentStatus::Running.label(), "Rodando");
        assert_eq!(AgentStatus::Idle.label(), "Ocioso");
        assert_eq!(AgentStatus::WaitingInput.label(), "Aguardando");
        assert_eq!(AgentStatus::Exited.label(), "Encerrado");
    }
}
