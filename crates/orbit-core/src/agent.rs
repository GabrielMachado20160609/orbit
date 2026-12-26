use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

/// Default silence window after meaningful agent output before transitioning
/// from [`AgentStatus::Running`] to [`AgentStatus::WaitingInput`].
pub const DEFAULT_WAITING_INPUT_MS: i64 = 2_500;

/// Janela em que a saida logo apos uma tecla (eco) nao conta como atividade do agente.
pub const ECHO_QUIET_MS: i64 = 400;

/// Janela apos redimensionar a aba: o agente redesenha a tela inteira.
pub const RESIZE_QUIET_MS: i64 = 800;

/// Supported local AI coding agent CLIs detected automatically on `PATH`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AgentKind {
    Claude,
    Codex,
    Agy,
    Copilot,
    OpenCode,
    Qwen,
}

/// Deserializes `Option<AgentKind>`, turning removed/unknown agent ids (such as `"Gemini"` from
/// older state files) into `None` instead of failing to load persisted state.
pub fn deserialize_optional_agent_kind<'de, D>(
    deserializer: D,
) -> Result<Option<AgentKind>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw: Option<String> = Option::deserialize(deserializer)?;
    Ok(raw.as_deref().and_then(AgentKind::from_id))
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
        AgentKind::Agy,
        AgentKind::Copilot,
        AgentKind::OpenCode,
        AgentKind::Qwen,
    ];

    /// Stable lowercase identifier.
    pub fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Agy => "agy",
            Self::Copilot => "copilot",
            Self::OpenCode => "opencode",
            Self::Qwen => "qwen",
        }
    }

    /// Human-friendly display name for the launcher UI.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex CLI",
            Self::Agy => "Antigravity (agy)",
            Self::Copilot => "GitHub Copilot CLI",
            Self::OpenCode => "OpenCode",
            Self::Qwen => "Qwen Code",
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
    /// `/usr/bin/qwen`, `agy.cmd`), or `None` for any other program.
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
        // Atalhos como `claude-personal` abrem o Claude Code.
        if stem.starts_with("claude-") {
            return Some(Self::Claude);
        }
        Self::from_id(stem)
    }

    /// Resolve an [`AgentKind`] from its lowercase id/binary name.
    pub fn from_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            "agy" => Some(Self::Agy),
            "copilot" => Some(Self::Copilot),
            "opencode" => Some(Self::OpenCode),
            "qwen" => Some(Self::Qwen),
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

/// Detect all known local agents (see [`AgentKind::ALL`]) using the
/// current process environment (`PATH` and `PATHEXT`).
///
/// Besides `PATH`, also looks in the usual install folders of these CLIs. An app opened from
/// the desktop menu (GNOME on Fedora, for example) gets the session `PATH`, which often lacks
/// what the shell adds in `~/.bashrc`: `~/.local/bin`, `~/.claude/local` (an alias), npm's
/// global prefix or nvm.
pub fn detect_agents() -> Vec<DetectedAgent> {
    let is_windows = cfg!(windows);
    let path_var = std::env::var_os("PATH");
    let pathext_var = std::env::var_os("PATHEXT");
    let mut dirs = path_var
        .as_deref()
        .and_then(|v| v.to_str())
        .map(|raw| split_path_entries(raw, is_windows))
        .unwrap_or_default();
    let home_var = if is_windows { "USERPROFILE" } else { "HOME" };
    let home = std::env::var_os(home_var).map(PathBuf::from);
    let env = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let mut extra = fallback_agent_dirs(home.as_deref(), &env, is_windows);
    if let Some(home) = home.as_deref() {
        extra.extend(nvm_bin_dirs(
            &home.join(".nvm").join("versions").join("node"),
        ));
    }
    for dir in extra {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    let pathext = pathext_var.as_deref().and_then(|v| v.to_str());
    detect_agents_in_dirs(&dirs, pathext, is_windows)
}

/// Usual install folders of the agent CLIs, searched after `PATH`. `env` reads an environment
/// variable; only folders that are listed here are returned, existing or not.
pub fn fallback_agent_dirs(
    home: Option<&Path>,
    env: &dyn Fn(&str) -> Option<PathBuf>,
    is_windows: bool,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if is_windows {
        if let Some(home) = home {
            // Instalador nativo do Claude Code no Windows.
            dirs.push(home.join(".local").join("bin"));
        }
        if let Some(appdata) = env("APPDATA") {
            dirs.push(appdata.join("npm"));
        }
        return dirs;
    }
    if let Some(prefix) = env("NPM_CONFIG_PREFIX") {
        dirs.push(prefix.join("bin"));
    }
    if let Some(home) = home {
        for rel in [
            ".local/bin",
            // Instalador do OpenCode (`curl -fsSL https://opencode.ai/install | bash`).
            ".opencode/bin",
            // Instalacao "local" antiga do Claude Code: so um alias no shell aponta para ela.
            ".claude/local",
            "bin",
            ".npm-global/bin",
            ".npm/bin",
            ".bun/bin",
            ".volta/bin",
            ".yarn/bin",
            ".local/share/pnpm",
            ".deno/bin",
            ".cargo/bin",
        ] {
            dirs.push(home.join(rel));
        }
    }
    for abs in ["/usr/local/bin", "/opt/homebrew/bin", "/usr/bin"] {
        dirs.push(PathBuf::from(abs));
    }
    dirs
}

/// `PATH` for an agent found outside `PATH`: its folder goes first, so a CLI installed with
/// npm (via nvm, for example) also finds `node` next to it. `None` when it is already listed.
pub fn path_with_agent_dir(
    current: Option<&str>,
    agent_dir: &Path,
    is_windows: bool,
) -> Option<String> {
    let current = current.unwrap_or_default();
    if split_path_entries(current, is_windows)
        .iter()
        .any(|dir| dir == agent_dir)
    {
        return None;
    }
    let sep = if is_windows { ';' } else { ':' };
    let dir = agent_dir.to_str()?;
    if current.is_empty() {
        Some(dir.to_string())
    } else {
        Some(format!("{dir}{sep}{current}"))
    }
}

/// `bin` folders of the Node versions installed by nvm, newest version first.
pub fn nvm_bin_dirs(versions_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(versions_dir) else {
        return Vec::new();
    };
    let mut versions: Vec<(Vec<u64>, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_string();
            let numbers = name
                .trim_start_matches('v')
                .split('.')
                .map(|part| part.parse::<u64>().ok())
                .collect::<Option<Vec<u64>>>()?;
            Some((numbers, entry.path().join("bin")))
        })
        .collect();
    versions.sort_by(|a, b| b.0.cmp(&a.0));
    versions.into_iter().map(|(_, bin)| bin).collect()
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

/// Por que o agente esta parado esperando voce.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WaitReason {
    /// A tela parou de mudar; o Orbit nao sabe mais do que isso.
    #[default]
    Quiet,
    /// Pede permissao para usar uma ferramenta.
    Permission,
    /// Fez uma pergunta.
    Question,
    /// Quer aprovacao do plano.
    Plan,
    /// Terminou de responder.
    Finished,
}

impl WaitReason {
    /// O agente nao anda enquanto voce nao responder.
    pub fn is_ask(self) -> bool {
        matches!(self, Self::Permission | Self::Question | Self::Plan)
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
    /// Ate quando a saida e so eco ou redesenho (tecla, scroll, foco, resize) e nao
    /// significa que o agente voltou a trabalhar.
    quiet_until: Option<DateTime<Utc>>,
    wait_reason: WaitReason,
    /// O agente avisa por hooks o que esta fazendo: a tela so desempata.
    guided: bool,
    /// Desde quando a tela muda sem parar com o agente parado (so no modo guiado).
    busy_since: Option<DateTime<Utc>>,
    /// Letras digitadas que ainda nao foram enviadas (por alto: so conta teclas).
    typed: usize,
    /// A ultima letra digitada foi `\\`: o Enter seguinte so quebra a linha.
    typed_backslash: bool,
    last_input_at: Option<DateTime<Utc>>,
}

/// Sem avisos do agente por este tempo e com a tela parada, ele nao esta mais trabalhando
/// (interrompido com Esc, por exemplo, que nao gera aviso).
const GUIDED_SILENCE_MS: i64 = 10_000;
/// Tela mudando sem parar por este tempo: o agente voltou a trabalhar por conta propria (uma
/// tarefa em segundo plano terminou, por exemplo).
const GUIDED_BUSY_MS: i64 = 3_000;
/// Tempo para o dialogo seguinte aparecer depois da tecla que respondeu ao anterior.
const AFTER_ANSWER_MS: i64 = 1_000;
/// Tempo parado, depois de uma tecla e depois de a tela mudar, para o agente contar como livre.
const FREE_AFTER_INPUT_MS: i64 = 3_000;
const FREE_AFTER_OUTPUT_MS: i64 = 1_500;
/// Intervalo maximo entre duas mudancas de tela para contar como "sem parar".
const GUIDED_BUSY_GAP_MS: i64 = 1_000;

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
            quiet_until: None,
            wait_reason: WaitReason::Quiet,
            guided: false,
            busy_since: None,
            typed: 0,
            typed_backslash: false,
            last_input_at: None,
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

    /// Motivo da espera atual (`Quiet` quando nao ha espera ou nao se sabe).
    pub fn wait_reason(&self) -> WaitReason {
        if self.status == AgentStatus::WaitingInput {
            self.wait_reason
        } else {
            WaitReason::Quiet
        }
    }

    /// Terminou o pedido e espera o proximo.
    pub fn is_finished(&self) -> bool {
        self.wait_reason() == WaitReason::Finished
    }

    /// Parado e sem nada pendente ha um instante: da para mandar um pedido novo sem se misturar
    /// ao que a pessoa digita nem ao que o agente desenha.
    ///
    /// Com texto digitado e nao enviado, [`Self::has_draft`] diz o que falta.
    pub fn is_free(&self, now: DateTime<Utc>) -> bool {
        let quiet = |at: Option<DateTime<Utc>>, ms: i64| {
            at.is_none_or(|at| now.signed_duration_since(at).num_milliseconds() >= ms)
        };
        matches!(self.status, AgentStatus::Idle | AgentStatus::WaitingInput)
            && !self.asking()
            && self.typed == 0
            && quiet(self.last_input_at, FREE_AFTER_INPUT_MS)
            && quiet(self.last_output_at, FREE_AFTER_OUTPUT_MS)
    }

    /// Ha algo escrito no campo do agente, esperando Enter.
    pub fn has_draft(&self) -> bool {
        self.typed > 0
    }

    /// O campo do agente esta vazio na tela: a contagem de letras se perdeu num atalho que apaga
    /// palavras ou a linha.
    pub fn forget_draft(&mut self) {
        self.typed = 0;
    }

    /// Ultima tecla que a pessoa mandou para o agente (setas e mouse nao contam).
    pub fn last_input_at(&self) -> Option<DateTime<Utc>> {
        self.last_input_at
    }

    /// O proprio agente avisa quando comeca e quando termina.
    pub fn is_guided(&self) -> bool {
        self.guided
    }

    fn asking(&self) -> bool {
        self.wait_reason().is_ask()
    }

    fn start_working(&mut self, now: DateTime<Utc>) {
        self.status = AgentStatus::Running;
        self.last_output_at = Some(now);
        self.has_unacknowledged_output = true;
        self.pending_notification = false;
        self.notification_at = None;
        self.waiting_since = None;
        self.wait_reason = WaitReason::Quiet;
        self.busy_since = None;
    }

    fn start_waiting(&mut self, reason: WaitReason, now: DateTime<Utc>) {
        self.status = AgentStatus::WaitingInput;
        self.has_unacknowledged_output = false;
        self.pending_notification = true;
        self.notification_at = Some(now);
        self.waiting_since = Some(now);
        self.wait_announced = true;
        self.wait_is_new = true;
        self.wait_reason = reason;
        self.busy_since = None;
    }

    /// O agente avisou que recebeu um pedido e comecou a trabalhar.
    pub fn on_prompt(&mut self, now: DateTime<Utc>) {
        if self.status == AgentStatus::Exited {
            return;
        }
        self.guided = true;
        self.wait_announced = false;
        self.start_working(now);
    }

    /// O agente avisou que so continua com uma resposta sua.
    pub fn on_ask(&mut self, reason: WaitReason, now: DateTime<Utc>) {
        if self.status == AgentStatus::Exited {
            return;
        }
        self.guided = true;
        self.start_waiting(reason, now);
    }

    /// O pedido foi respondido (aqui, no celular ou no terminal) e o agente segue.
    pub fn on_ask_resolved(&mut self, now: DateTime<Utc>) {
        if self.asking() {
            self.start_working(now);
        }
    }

    /// A pessoa teclou no agente depois do pedido, ha tempo de o dialogo seguinte ter aparecido.
    /// Se a tela nao pergunta mais nada, o pedido foi respondido.
    pub fn typed_after_ask(&self, now: DateTime<Utc>) -> bool {
        self.asking()
            && self
                .waiting_since
                .zip(self.last_input_at)
                .is_some_and(|(since, typed)| {
                    typed > since
                        && now.signed_duration_since(typed).num_milliseconds() >= AFTER_ANSWER_MS
                })
    }

    /// O agente avisou que terminou de responder.
    pub fn on_finished(&mut self, now: DateTime<Utc>) {
        if self.status == AgentStatus::Exited {
            return;
        }
        self.guided = true;
        self.start_waiting(WaitReason::Finished, now);
    }

    /// O agente parou por um erro: espera a pessoa, sem ter terminado.
    pub fn on_failed(&mut self, now: DateTime<Utc>) {
        if self.status == AgentStatus::Exited {
            return;
        }
        self.guided = true;
        self.start_waiting(WaitReason::Quiet, now);
    }

    /// Saida com o agente guiado por avisos: um redesenho nao muda o estado; so tela mudando
    /// sem parar tira o agente da espera, e nunca de um pedido em aberto.
    fn on_guided_output(&mut self, now: DateTime<Utc>) {
        let gap = self
            .last_output_at
            .map(|last| now.signed_duration_since(last));
        self.last_output_at = Some(now);
        if self.status == AgentStatus::Running || self.asking() {
            return;
        }
        let since = match self.busy_since {
            Some(since) if gap.is_some_and(|g| g.num_milliseconds() <= GUIDED_BUSY_GAP_MS) => since,
            _ => now,
        };
        self.busy_since = Some(since);
        if now.signed_duration_since(since).num_milliseconds() >= GUIDED_BUSY_MS {
            self.start_working(now);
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
        if self.quiet_until.is_some_and(|until| now < until) {
            return;
        }
        if self.guided {
            self.on_guided_output(now);
            return;
        }

        self.status = AgentStatus::Running;
        self.last_output_at = Some(now);
        self.has_unacknowledged_output = true;
        self.pending_notification = false;
        self.notification_at = None;
    }

    /// Record bytes the user (or the terminal) wrote to the PTY. Teclas, eventos de mouse
    /// (scroll) e relatorios de foco fazem o agente ecoar ou redesenhar a tela; essa saida
    /// nao e trabalho. Um Enter (`\r`/`\n`) e um envio de verdade e encerra a janela.
    pub fn on_pty_write(&mut self, bytes: &[u8], now: DateTime<Utc>) {
        self.note_typing(bytes, now);
        if bytes.iter().any(|b| matches!(b, b'\r' | b'\n')) {
            self.quiet_until = None;
        } else {
            self.quiet_until = Some(now + Duration::milliseconds(ECHO_QUIET_MS));
        }
    }

    /// The mouse button is down over the agent: what it redraws while selecting is not work.
    pub fn on_mouse_held(&mut self, now: DateTime<Utc>) {
        self.quiet_until = Some(now + Duration::milliseconds(ECHO_QUIET_MS));
    }

    /// Guarda se ficou texto sem enviar. Mouse, foco e setas (sequencias de escape) nao contam.
    fn note_typing(&mut self, bytes: &[u8], now: DateTime<Utc>) {
        let pasted = bytes.starts_with(b"\x1b[200~");
        let continues = self.typed_backslash && matches!(bytes, [b'\r']);
        self.typed_backslash = matches!(bytes, [.., b'\\']);
        match bytes {
            // Shift+Enter e `\` + Enter quebram a linha no campo do agente, sem enviar.
            [0x1b, b'\r'] => self.typed += 1,
            _ if continues => {}
            // Enter envia; Ctrl+C e Ctrl+U apagam.
            [.., b'\r'] | [0x03] | [0x15] => self.typed = 0,
            [0x7f] | [0x08] => self.typed = self.typed.saturating_sub(1),
            // Esc sozinho fecha um diálogo; as outras sequências são setas, mouse e foco.
            [0x1b] => {}
            [0x1b, ..] if !pasted => return,
            // Com um pedido na tela, as letras respondem a ele e não ficam no campo.
            _ if self.asking() => {}
            // Uma letra com acento sao varios bytes; os de continuacao nao contam.
            _ => {
                self.typed += bytes
                    .iter()
                    .filter(|b| **b >= 0x20 && **b & 0xc0 != 0x80)
                    .count()
            }
        }
        self.last_input_at = Some(now);
    }

    /// Record that the terminal was resized; the redraw that follows is not agent work.
    pub fn on_resize(&mut self, now: DateTime<Utc>) {
        self.quiet_until = Some(now + Duration::milliseconds(RESIZE_QUIET_MS));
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
        let threshold = if self.guided {
            self.waiting_threshold
                .max(Duration::milliseconds(GUIDED_SILENCE_MS))
        } else {
            self.waiting_threshold
        };
        if elapsed < threshold {
            return false;
        }
        self.wait_reason = WaitReason::Quiet;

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
        // Com avisos do agente, digitar nao quer dizer que ele parou (mensagem na fila) nem que
        // o pedido foi respondido (setas no dialogo). A espera que vier depois sem aviso dele e
        // de quem interrompeu, que ja esta olhando.
        if self.guided && (self.status == AgentStatus::Running || self.asking()) {
            self.wait_announced = true;
            return;
        }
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
        // Olhar um pedido de permissao nao o responde: ele continua esperando.
        if self.status == AgentStatus::WaitingInput && !self.asking() {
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
        assert_eq!(AgentKind::from_command_line(r"C:\Tools\Gemini.EXE"), None);
        assert_eq!(
            AgentKind::from_command_line("agy.cmd"),
            Some(AgentKind::Agy)
        );
        assert_eq!(
            AgentKind::from_command_line("copilot --continue"),
            Some(AgentKind::Copilot)
        );
        assert_eq!(
            AgentKind::from_command_line("/home/ana/.opencode/bin/opencode"),
            Some(AgentKind::OpenCode)
        );
        assert_eq!(
            AgentKind::from_command_line("qwen --resume 1234"),
            Some(AgentKind::Qwen)
        );
        assert_eq!(AgentKind::from_command_line("git commit"), None);
        assert_eq!(AgentKind::from_command_line("cat claude.md"), None);
        assert_eq!(AgentKind::from_command_line("claudette"), None);
        assert_eq!(
            AgentKind::from_command_line("claude-personal --resume"),
            Some(AgentKind::Claude)
        );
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
    fn fallback_dirs_cover_user_installs_on_linux() {
        let home = PathBuf::from("/home/caio");
        let env = |name: &str| match name {
            "NPM_CONFIG_PREFIX" => Some(PathBuf::from("/home/caio/.npm-prefix")),
            _ => None,
        };
        let dirs = fallback_agent_dirs(Some(&home), &env, false);
        for expected in [
            "/home/caio/.npm-prefix/bin",
            "/home/caio/.local/bin",
            "/home/caio/.claude/local",
            "/home/caio/.npm-global/bin",
            "/usr/local/bin",
        ] {
            assert!(dirs.contains(&PathBuf::from(expected)), "{expected}");
        }
        assert!(fallback_agent_dirs(None, &|_| None, false)
            .iter()
            .all(|d| d.is_absolute()));
    }

    #[test]
    fn fallback_dirs_on_windows_use_profile_and_appdata() {
        let home = PathBuf::from(r"C:\Users\caio");
        let env = |name: &str| {
            (name == "APPDATA").then(|| PathBuf::from(r"C:\Users\caio\AppData\Roaming"))
        };
        let dirs = fallback_agent_dirs(Some(&home), &env, true);
        assert_eq!(
            dirs,
            vec![
                home.join(".local").join("bin"),
                PathBuf::from(r"C:\Users\caio\AppData\Roaming").join("npm"),
            ]
        );
    }

    #[test]
    fn agent_dir_goes_first_in_path_only_when_missing() {
        let dir = Path::new("/home/caio/.nvm/versions/node/v22.1.0/bin");
        assert_eq!(
            path_with_agent_dir(Some("/usr/bin:/bin"), dir, false).as_deref(),
            Some("/home/caio/.nvm/versions/node/v22.1.0/bin:/usr/bin:/bin")
        );
        assert_eq!(
            path_with_agent_dir(
                Some("/usr/bin:/home/caio/.nvm/versions/node/v22.1.0/bin"),
                dir,
                false
            ),
            None
        );
        assert_eq!(
            path_with_agent_dir(None, dir, false).as_deref(),
            Some("/home/caio/.nvm/versions/node/v22.1.0/bin")
        );
    }

    #[test]
    fn nvm_bin_dirs_lists_newest_version_first_and_skips_junk() {
        let root = make_temp_dir("nvm");
        for name in ["v18.19.0", "v20.11.1", "v20.9.0", "system", "v22.1.0"] {
            fs::create_dir_all(root.join(name).join("bin")).unwrap();
        }
        let dirs = nvm_bin_dirs(&root);
        let names: Vec<String> = dirs
            .iter()
            .map(|d| {
                d.parent()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(names, vec!["v22.1.0", "v20.11.1", "v20.9.0", "v18.19.0"]);
        assert!(nvm_bin_dirs(&root.join("missing")).is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn claude_in_old_local_install_is_found_through_fallback_dirs() {
        let home = make_temp_dir("home");
        fs::create_dir_all(home.join(".claude").join("local")).unwrap();
        write_file(&home.join(".claude").join("local").join("claude"), true);
        let dirs = fallback_agent_dirs(Some(&home), &|_| None, false);
        let found = detect_agents_in_dirs(&dirs, None, false);
        let claude = found.iter().find(|a| a.kind == AgentKind::Claude).unwrap();
        assert_eq!(
            claude.resolved_path.as_deref(),
            Some(home.join(".claude").join("local").join("claude").as_path())
        );
        let _ = fs::remove_dir_all(home);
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
        // `copilot` exists in bin1 without +x on Unix -> should NOT be detected on Unix
        write_file(&bin1.join("copilot"), false);
        // `agy` executable in bin2
        write_file(&bin2.join("agy"), true);

        let path_val = format!("{}:{}", bin1.display(), bin2.display());
        let detected = detect_agents_from_env(Some(OsStr::new(&path_val)), None, false);

        assert_eq!(detected.len(), AgentKind::ALL.len());
        assert_eq!(
            detected[0].resolved_path.as_deref(),
            Some(bin1.join("claude").as_path())
        );
        assert_eq!(
            detected[1].resolved_path.as_deref(),
            Some(bin2.join("codex").as_path())
        );
        assert_eq!(
            detected[2].resolved_path.as_deref(),
            Some(bin2.join("agy").as_path())
        );
        #[cfg(unix)]
        assert_eq!(detected[3].resolved_path, None);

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
        // copilot has uppercase extension in bin2
        write_file(&bin2.join("copilot.CMD"), false);
        // agy.com in bin2
        write_file(&bin2.join("agy.com"), false);

        let path_val = format!("{};{}", bin1.display(), bin2.display());
        let pathext = ".EXE;.CMD;.BAT;.COM";
        let detected =
            detect_agents_from_env(Some(OsStr::new(&path_val)), Some(OsStr::new(pathext)), true);

        assert_eq!(detected.len(), AgentKind::ALL.len());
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
            Some(bin2.join("agy.com").as_path())
        );
        assert_eq!(
            detected[3].resolved_path.as_deref(),
            Some(bin2.join("copilot.CMD").as_path())
        );

        let _ = fs::remove_dir_all(&bin1);
        let _ = fs::remove_dir_all(&bin2);
    }

    #[test]
    fn optional_agent_kind_deserializes_removed_gemini_as_none() {
        #[derive(Deserialize)]
        struct Wrap {
            #[serde(default, deserialize_with = "deserialize_optional_agent_kind")]
            agent_kind: Option<AgentKind>,
        }
        let legacy: Wrap = serde_json::from_str(r#"{"agent_kind":"Gemini"}"#).unwrap();
        assert_eq!(legacy.agent_kind, None);
        let valid: Wrap = serde_json::from_str(r#"{"agent_kind":"Agy"}"#).unwrap();
        assert_eq!(valid.agent_kind, Some(AgentKind::Agy));
        let empty: Wrap = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(empty.agent_kind, None);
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

    #[test]
    fn echo_after_keystroke_does_not_mark_running() {
        let t0 = Utc::now();
        let mut sm = AgentStateMachine::new(AgentKind::Claude, t0);
        sm.on_output(b"ready", t0);
        sm.tick(t0 + Duration::milliseconds(DEFAULT_WAITING_INPUT_MS + 1));
        assert_eq!(sm.status(), AgentStatus::WaitingInput);

        let t1 = t0 + Duration::seconds(5);
        sm.on_pty_write(b"a", t1);
        sm.on_output(b"a", t1 + Duration::milliseconds(20));
        assert_eq!(sm.status(), AgentStatus::WaitingInput);
    }

    #[test]
    fn redraw_with_the_mouse_held_does_not_mark_running() {
        let t0 = Utc::now();
        let mut sm = AgentStateMachine::new(AgentKind::Claude, t0);
        sm.on_output(b"ready", t0);
        sm.on_user_input();
        sm.on_pty_write(b"\x1b[<0;5;10M", t0);
        // Parado na borda, o agente continua rolando sem outro evento de mouse.
        for step in 1..40 {
            let now = t0 + Duration::milliseconds(100 * step);
            sm.on_mouse_held(now);
            sm.on_output(b"scrolled", now);
        }
        assert_eq!(sm.status(), AgentStatus::Idle);
    }

    #[test]
    fn resize_redraw_does_not_mark_running() {
        let t0 = Utc::now();
        let mut sm = AgentStateMachine::new(AgentKind::Claude, t0);
        sm.on_output(b"ready", t0);
        sm.on_user_input();
        assert_eq!(sm.status(), AgentStatus::Idle);
        sm.on_resize(t0);
        sm.on_output(b"redraw", t0 + Duration::milliseconds(100));
        assert_eq!(sm.status(), AgentStatus::Idle);
    }

    #[test]
    fn submit_and_later_output_mark_running() {
        let t0 = Utc::now();
        let mut sm = AgentStateMachine::new(AgentKind::Claude, t0);
        sm.on_user_input();
        sm.on_pty_write(b"a", t0);
        sm.on_pty_write(b"\r", t0 + Duration::milliseconds(10));
        sm.on_output(b"thinking", t0 + Duration::milliseconds(20));
        assert_eq!(sm.status(), AgentStatus::Running);

        let mut sm = AgentStateMachine::new(AgentKind::Claude, t0);
        sm.on_user_input();
        sm.on_pty_write(b"a", t0);
        sm.on_output(b"late", t0 + Duration::milliseconds(ECHO_QUIET_MS + 1));
        assert_eq!(sm.status(), AgentStatus::Running);
    }

    /// Sessao guiada por avisos, com a primeira tarefa em andamento.
    fn guided(t0: DateTime<Utc>) -> AgentStateMachine {
        let mut sm = AgentStateMachine::new(AgentKind::Claude, t0);
        sm.on_prompt(t0);
        sm
    }

    #[test]
    fn a_guided_agent_says_why_it_waits() {
        let t0 = Utc::now();
        let mut sm = guided(t0);
        assert_eq!(sm.status(), AgentStatus::Running);
        // Silencio curto (uma ferramenta demorada) nao vira espera.
        assert!(!sm.tick(t0 + Duration::seconds(5)));
        assert_eq!(sm.status(), AgentStatus::Running);

        let t1 = t0 + Duration::seconds(6);
        sm.on_ask(WaitReason::Permission, t1);
        assert_eq!(sm.status(), AgentStatus::WaitingInput);
        assert_eq!(sm.wait_reason(), WaitReason::Permission);
        assert_eq!(sm.waiting_since(), Some(t1));
        assert!(sm.has_pending_notification() && sm.wait_is_new());

        // Olhar, mexer no dialogo e redesenhar a tela nao respondem ao pedido.
        sm.on_focus();
        sm.on_user_input();
        for i in 0..10 {
            sm.on_output(b"redesenho", t1 + Duration::milliseconds(500 * i));
        }
        assert_eq!(sm.wait_reason(), WaitReason::Permission);
        assert!(!sm.has_pending_notification());

        let t2 = t1 + Duration::seconds(8);
        sm.on_ask_resolved(t2);
        assert_eq!(sm.status(), AgentStatus::Running);
        assert_eq!(sm.wait_reason(), WaitReason::Quiet);

        sm.on_finished(t2 + Duration::seconds(3));
        assert_eq!(sm.wait_reason(), WaitReason::Finished);
        assert!(sm.wait_is_new() && sm.has_pending_notification());
        sm.on_focus();
        assert_eq!(sm.status(), AgentStatus::Idle);
    }

    #[test]
    fn an_ask_answered_in_the_terminal_waits_for_the_next_dialog() {
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let at = |s: i64| t0 + Duration::seconds(s);
        let mut sm = guided(t0);
        sm.on_pty_write(b"x", at(1));
        sm.on_ask(WaitReason::Permission, at(2));
        assert!(!sm.typed_after_ask(at(60)), "a tecla foi antes do pedido");
        sm.on_pty_write(b"\r", at(61));
        assert!(!sm.typed_after_ask(at(61)));
        assert!(sm.typed_after_ask(at(62)));
        // Outro pedido em seguida comeca de novo.
        sm.on_ask(WaitReason::Permission, at(63));
        assert!(!sm.typed_after_ask(at(70)));
        sm.on_finished(at(71));
        sm.on_pty_write(b"\r", at(72));
        assert!(!sm.typed_after_ask(at(80)));
    }

    #[test]
    fn a_free_agent_is_stopped_with_nothing_half_typed() {
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let at = |s: i64| t0 + Duration::seconds(s);
        let mut sm = guided(t0);
        assert!(!sm.is_free(at(60)), "trabalhando");
        sm.on_finished(at(60));
        assert!(sm.is_free(at(62)));
        // Comecou a escrever: nada pode entrar no meio.
        sm.on_pty_write(b"o", at(63));
        assert!(!sm.is_free(at(90)));
        // Setas e mouse nao contam como texto, mas tambem nao enviam.
        sm.on_pty_write(b"\x1b[A", at(91));
        assert!(!sm.is_free(at(99)));
        sm.on_pty_write(&[0x15], at(100));
        assert!(!sm.is_free(at(101)));
        assert!(sm.is_free(at(104)));
        // Uma linha nova no campo ainda nao e um pedido enviado.
        for line_break in [&b"\x1b\r"[..], &b"\r"[..]] {
            sm.on_pty_write(b"linha\\", at(104));
            sm.on_pty_write(line_break, at(104));
            assert!(sm.has_draft());
            sm.on_pty_write(b"\r", at(104));
            assert!(!sm.has_draft());
        }
        // Escreveu e apagou.
        sm.on_pty_write("é".as_bytes(), at(105));
        assert!(sm.has_draft());
        sm.on_pty_write(&[0x7f], at(105));
        assert!(!sm.has_draft());
        sm.on_pty_write(b"\x1b[200~colado\x1b[201~", at(105));
        assert!(!sm.is_free(at(120)));
        sm.on_pty_write(b"\r", at(121));
        assert!(sm.is_free(at(125)));
        sm.on_ask(WaitReason::Permission, at(126));
        assert!(!sm.is_free(at(200)));
        // A tecla que responde ao pedido nao vira texto no campo; Esc conta como resposta.
        sm.on_pty_write(b"1", at(201));
        assert!(!sm.has_draft());
        sm.on_pty_write(b"\x1b[B", at(202));
        assert_eq!(sm.last_input_at(), Some(at(201)));
        sm.on_pty_write(b"\x1b", at(203));
        assert_eq!(sm.last_input_at(), Some(at(203)));
        sm.on_exit();
        assert!(!sm.is_free(at(300)));
    }

    #[test]
    fn an_error_leaves_the_agent_waiting_but_not_finished() {
        let t0 = Utc::now();
        let mut sm = guided(t0);
        sm.on_failed(t0);
        assert_eq!(sm.status(), AgentStatus::WaitingInput);
        assert_eq!(sm.wait_reason(), WaitReason::Quiet);
        // Volta sozinho depois do limite de uso.
        sm.on_prompt(t0 + Duration::hours(1));
        assert_eq!(sm.status(), AgentStatus::Running);
    }

    #[test]
    fn typing_ahead_does_not_stop_a_guided_agent() {
        let t0 = Utc::now();
        let mut sm = guided(t0);
        sm.on_user_input();
        assert_eq!(sm.status(), AgentStatus::Running);
        // Interrompido com Esc: nao ha aviso, e o silencio longo resolve sem incomodar.
        assert!(!sm.tick(t0 + Duration::seconds(11)));
        assert_eq!(sm.status(), AgentStatus::WaitingInput);
        assert!(!sm.wait_is_new() && !sm.has_pending_notification());
    }

    #[test]
    fn a_guided_agent_that_goes_silent_on_its_own_is_announced() {
        let t0 = Utc::now();
        let mut sm = guided(t0);
        assert!(sm.tick(t0 + Duration::seconds(11)));
        assert!(sm.wait_is_new());
        assert_eq!(sm.wait_reason(), WaitReason::Quiet);
    }

    #[test]
    fn only_a_screen_that_keeps_changing_wakes_a_finished_agent() {
        let t0 = Utc::now();
        let mut sm = guided(t0);
        sm.on_finished(t0);
        // Um redesenho a cada poucos segundos nao e trabalho.
        for i in 1..6 {
            sm.on_output(b"exemplo novo", t0 + Duration::seconds(4 * i));
        }
        assert_eq!(sm.status(), AgentStatus::WaitingInput);
        // O indicador de trabalho mexe o tempo todo.
        let t1 = t0 + Duration::seconds(40);
        for i in 0..=30 {
            sm.on_output(b"pensando", t1 + Duration::milliseconds(100 * i));
        }
        assert_eq!(sm.status(), AgentStatus::Running);
    }

    #[test]
    fn hooks_after_the_exit_do_not_revive_the_agent() {
        let t0 = Utc::now();
        let mut sm = guided(t0);
        sm.on_exit();
        sm.on_prompt(t0);
        sm.on_ask(WaitReason::Question, t0);
        sm.on_finished(t0);
        assert_eq!(sm.status(), AgentStatus::Exited);
    }
}
