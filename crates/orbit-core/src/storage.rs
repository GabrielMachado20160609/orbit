use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::{DateTime, Utc};
use directories::{BaseDirs, ProjectDirs, UserDirs};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::orchestrator_advisor::AdvisorSettings;
use crate::{
    AgentKind, AzureDevOpsConfig, BackgroundImageConfig, BlockId, BlockStatus, CommandBlock,
    ManualProfile, OrchestratorMode, ProjectLink, SessionId, SessionKind, ThemeSelection,
    WorkspaceId, LINKS_FILE_NAME,
};
use crate::{VaultApproval, VaultLink};

/// Optional environment variable overriding Orbit's configuration and state directory.
pub const CONFIG_DIR_ENV: &str = "ORBIT_CONFIG_DIR";
pub const CONFIG_FILE_NAME: &str = "config.toml";
pub const STATE_FILE_NAME: &str = "state.json";
pub const REMOTE_FILE_NAME: &str = "remote.json";
pub const THEMES_DIR_NAME: &str = "themes";
pub const SCROLLBACK_DIR_NAME: &str = "scrollback";

pub const DEFAULT_FONT_FAMILY: &str = "JetBrains Mono";
pub const DEFAULT_FONT_SIZE: f32 = 13.5;
pub const MIN_FONT_SIZE: f32 = 10.0;
pub const MAX_FONT_SIZE: f32 = 24.0;
pub const FONT_SIZE_STEP: f32 = 0.5;

pub const STATE_SCHEMA_VERSION: u32 = 1;
pub const MAX_PERSISTED_BLOCKS_PER_SESSION: usize = 50;
pub const MAX_PERSISTED_BLOCK_OUTPUT_BYTES: usize = 32 * 1024;

const TRUNCATED_MARKER: &str = "\n...[truncated]";
static ATOMIC_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Application color theme mode persisted in `config.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Escuro",
            Self::Light => "Claro",
        }
    }

    pub fn is_light(self) -> bool {
        matches!(self, Self::Light)
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }
}

/// `[activity]` in `config.toml`: the local record behind Activity Insights.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ActivityConfig {
    /// Record commits, agent turns and editor saves. `false` records nothing.
    pub enabled: bool,
}

impl Default for ActivityConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

impl ActivityConfig {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// User preferences persisted in `config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub font_family: String,
    pub font_size: f32,
    pub theme: ThemeSelection,
    pub default_shell: Option<String>,
    #[serde(default)]
    pub vaults: Vec<PathBuf>,
    /// Nota de um vault usada como template de novas notas; `None` cria a nota em branco.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes_template: Option<PathBuf>,
    #[serde(default)]
    pub background: BackgroundImageConfig,
    #[serde(default)]
    pub remote: RemoteConfig,
    /// Idioma da interface (Configurações > Aparência). `system` segue o sistema.
    #[serde(default, skip_serializing_if = "crate::UiLanguage::is_default")]
    pub language: crate::UiLanguage,
    /// Accent preset ID (`indigo`, `teal`, ...) or `#rrggbb`. `None` keeps the theme's own accent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    /// Vertical density of blocks, explorer rows and settings lists.
    #[serde(default, skip_serializing_if = "BlockDensity::is_default")]
    pub block_density: BlockDensity,
    /// Keep the block action bar visible on the latest block without hovering it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub always_show_block_actions: bool,
    /// Pin the command of the block at the top of the viewport while scrolling its output.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub sticky_command_header: bool,
    /// Show test runs and JSON answers as cards under the command (Settings > Terminal).
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub output_cards: bool,
    /// Vim normal/insert modes in the prompt composer (Settings > Terminal). Off by default.
    #[serde(default, skip_serializing_if = "is_false")]
    pub composer_vim: bool,
    /// After "command not found" (exit 127), write the closest program name at the
    /// prompt without running it (Settings > Terminal). Off by default.
    #[serde(default, skip_serializing_if = "is_false")]
    pub command_corrections: bool,
    /// Opacidade da janela principal (`0.5..=1.0`; 1.0 = opaca). Abaixo de 1.0 a janela
    /// e criada transparente; mudar de opaca para transparente pede reiniciar o Orbit.
    #[serde(default = "default_window_opacity", skip_serializing_if = "is_one")]
    pub window_opacity: f32,
    /// Chips de contexto (pasta e branch do Git) à direita do prompt.
    #[serde(default, skip_serializing_if = "is_false")]
    pub prompt_chips: bool,
    /// Esconde na tela do terminal tokens, senhas e credenciais em URL (Configurações > Terminal).
    #[serde(default, skip_serializing_if = "is_false")]
    pub hide_secrets_on_screen: bool,
    /// New tabs start in the active session's current folder instead of the workspace root.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub inherit_cwd_new_tab: bool,
    /// New splits start in the focused pane's current folder instead of the workspace root.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub inherit_cwd_split: bool,
    /// Native notification when a command of 10 s or more finishes.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub notify_long_commands: bool,
    /// Native notification when a terminal agent starts waiting for you or exits.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub notify_agent_events: bool,
    /// Depois de um tempo longe, abrir um resumo do que os agentes fizeram.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub away_summary: bool,
    /// Tell when the checks of a pull request from an open folder or worktree finish.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub notify_pr_checks: bool,
    /// What the terminal bell (`BEL`, `\x07`) does (Settings > Notifications). Off by default.
    #[serde(default, skip_serializing_if = "TerminalBell::is_default")]
    pub terminal_bell: TerminalBell,
    /// Prevent idle system sleep while an agent or a long command runs.
    #[serde(default, skip_serializing_if = "KeepAwakeMode::is_default")]
    pub keep_awake: KeepAwakeMode,
    /// Kitty keyboard protocol (`CSI u`) for programs that ask for it
    /// (Settings > Terminal). On by default; off keeps the legacy encoding.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub kitty_keyboard: bool,
    /// Gray suggestion after the prompt cursor from the workspace's command history,
    /// accepted with the right arrow (Settings > Terminal). Off by default.
    #[serde(default, skip_serializing_if = "is_false")]
    pub prompt_suggestions: bool,
    /// Pressing Enter on a prompt line that starts with `# ` asks the AI for a shell
    /// command instead of running the line (Settings > Terminal). Off by default.
    #[serde(default, skip_serializing_if = "is_false")]
    pub prompt_natural_language: bool,
    /// Preferred terminal cursor shape (Settings > Terminal). Programs may
    /// still request another shape temporarily (DECSCUSR).
    #[serde(default, skip_serializing_if = "TerminalCursorStyle::is_default")]
    pub cursor_style: TerminalCursorStyle,
    /// Blink the terminal cursor while its pane is focused.
    #[serde(default, skip_serializing_if = "is_false")]
    pub cursor_blink: bool,
    /// Junta sequencias como `=>`, `!=` e `->` em um so desenho quando a fonte tem ligaduras.
    #[serde(default, skip_serializing_if = "is_false")]
    pub font_ligatures: bool,
    /// Ask before pasting multi-line or control-carrying text into the terminal.
    #[serde(default, skip_serializing_if = "PasteConfirmMode::is_default")]
    pub paste_confirm: PasteConfirmMode,
    /// Focus the split pane under the mouse pointer (Settings > Terminal).
    /// Off by default: hovering another pane does not steal keyboard focus.
    #[serde(default, skip_serializing_if = "is_false")]
    pub focus_follows_mouse: bool,
    /// Global show/hide shortcut (Win + the key left of 1). Windows only.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub global_hotkey: bool,
    /// Orbit registrado como programa dos enderecos `orbit://` (Raycast, Alfred, lancadores).
    #[serde(default, skip_serializing_if = "is_false")]
    pub url_scheme: bool,
    /// Ask before closing a tab, pane or the window with an agent or command still running.
    #[serde(default, skip_serializing_if = "CloseConfirmMode::is_default")]
    pub close_confirm: CloseConfirmMode,
    /// Active orchestrator provider ID (`claude`, `codex`, ...). `None` = first available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orchestrator_provider: Option<String>,
    /// Orchestrator model selection: ranked automatically or from the manual profile.
    #[serde(default, skip_serializing_if = "OrchestratorMode::is_default")]
    pub orchestrator_mode: OrchestratorMode,
    /// Saved tier -> provider/model table for MANUAL mode. `None` = defaults of the active provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orchestrator_manual_profile: Option<ManualProfile>,
    /// Conexões SSH salvas (`[[ssh_hosts]]`), listadas na paleta. Nunca guardam senha.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ssh_hosts: Vec<crate::ssh::SavedSshHost>,
    /// Liga os blocos OSC 133 automaticamente ao abrir qualquer sessão SSH pelo Orbit.
    #[serde(default, skip_serializing_if = "is_false")]
    pub ssh_auto_blocks: bool,
    /// Comando local de ditado que imprime texto transcrito no stdout (ex.: `whisper-cli` ou script).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_dictation_command: Option<String>,
    /// Save each shell tab's screen and history on exit and show it again on reopen.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub restore_scrollback: bool,
    /// Guarda os arquivos do repositório antes de cada pedido a um agente, para poder desfazer.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub request_undo: bool,
    /// Local activity record (`[activity] enabled = false` turns it off).
    #[serde(default, skip_serializing_if = "ActivityConfig::is_default")]
    pub activity: ActivityConfig,
    /// Agentes CLI cadastrados em Configurações > Agentes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_agents: Vec<crate::custom_agents::CustomAgent>,
    /// Preparo das worktrees novas, pela pasta principal de cada repositório.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub worktree_setup: std::collections::BTreeMap<String, crate::worktree_setup::WorktreeSetup>,
    /// Executor, advisor and call limit of ADVISOR mode. `None` = defaults of the active provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orchestrator_advisor: Option<AdvisorSettings>,
    /// User shortcut overrides: action ID (`git`, `new_tab`, ...) to chord (`Ctrl+Shift+H`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub keybindings: std::collections::BTreeMap<String, String>,
    /// Abas numa coluna a esquerda em vez da barra superior (Configurações > Aparência).
    #[serde(default, skip_serializing_if = "is_false")]
    pub vertical_tabs: bool,
    /// Painel do fluxo ao vivo ao lado das abas do Claude (Ctrl+Shift+L ou "Fluxo" na barra de
    /// status). Desligado por padrão.
    #[serde(default, skip_serializing_if = "is_false")]
    pub agent_flow_panel: bool,
    /// Painel Git: agrupa arquivos de teste e gerados numa linha recolhida.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub git_collapse_generated: bool,
    /// Padrões de cada aba nova do Claude (Configurações > Agentes): permissões, modelo, advisor.
    #[serde(
        default,
        skip_serializing_if = "crate::agent_options::ClaudeDefaults::is_default"
    )]
    pub claude_defaults: crate::agent_options::ClaudeDefaults,
    /// Nível de autonomia e regras de auto-aprovação para pedidos dos agentes.
    #[serde(
        default,
        skip_serializing_if = "crate::autonomy::AutonomyConfig::is_default"
    )]
    pub autonomy: crate::autonomy::AutonomyConfig,
    /// Custos e uso dos agentes: forma de cobrança e leitura pela linha de status do Claude.
    #[serde(
        default,
        skip_serializing_if = "crate::agent_costs::UsageSettings::is_default"
    )]
    pub usage: crate::agent_costs::UsageSettings,
    /// Perfis de variáveis de ambiente postos nos terminais e agentes (Configurações >
    /// Agentes). Segredos ficam no cofre do sistema, nunca aqui.
    #[serde(
        default,
        skip_serializing_if = "crate::env_profiles::EnvSettings::is_default"
    )]
    pub environment: crate::env_profiles::EnvSettings,
    /// Painéis menos usados mostrados na barra de atividades e na paleta. Config antiga sem
    /// a chave mostra todos; instalações novas começam no modo essencial.
    #[serde(default, skip_serializing_if = "PanelVisibility::is_default")]
    pub panels: PanelVisibility,
    /// Planets of the Orbit map and the picture of each agent (Settings > Appearance).
    #[serde(default, skip_serializing_if = "crate::look::LookConfig::is_default")]
    pub look: crate::look::LookConfig,
    /// Pastas em que a pessoa deixou o Orbit ligar servidores de linguagem. Um servidor
    /// como o rust-analyzer roda código do projeto (build.rs, macros), então uma pasta nova
    /// só liga depois de um "Confiar".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lsp_trusted_folders: Vec<PathBuf>,
    /// Local API and MCP for programs outside Orbit. Off until the user turns it on.
    #[serde(default, skip_serializing_if = "ApiAccess::is_default")]
    pub api_access: ApiAccess,
    /// Secondary destinations the user pinned to the primary rail.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "deserialize_pinned_rail_items"
    )]
    pub pinned: Vec<RailItem>,
}

impl AppConfig {
    /// `root` está numa pasta confiável (ela mesma ou dentro de uma).
    pub fn lsp_trusts(&self, root: &std::path::Path) -> bool {
        self.lsp_trusted_folders
            .iter()
            .any(|trusted| root.starts_with(trusted))
    }

    /// Marca `root` como confiável. `false` quando já era.
    pub fn trust_lsp_folder(&mut self, root: std::path::PathBuf) -> bool {
        if self.lsp_trusts(&root) {
            return false;
        }
        self.lsp_trusted_folders.push(root);
        true
    }
}

/// Secondary destination of the primary rail. It normally lives in the command palette,
/// shows up in the rail while active and stays there when pinned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RailItem {
    Notes,
    Browser,
    Remote,
}

impl RailItem {
    pub const ALL: [Self; 3] = [Self::Notes, Self::Browser, Self::Remote];
}

/// Ignores unknown or future `pinned` entries so a newer or hand-edited `config.toml`
/// never fails the whole `AppConfig` load.
fn deserialize_pinned_rail_items<'de, D>(deserializer: D) -> Result<Vec<RailItem>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Entry {
        Known(RailItem),
        Unknown(serde::de::IgnoredAny),
    }

    let entries = Vec::<Entry>::deserialize(deserializer)?;
    let mut items = Vec::new();
    for entry in entries {
        if let Entry::Known(item) = entry {
            if !items.contains(&item) {
                items.push(item);
            }
        }
    }
    Ok(items)
}

/// Quais painéis menos usados aparecem (Configurações > Aparência > Painéis).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelVisibility {
    pub notes: bool,
    pub docker: bool,
    pub azure_devops: bool,
}

impl Default for PanelVisibility {
    fn default() -> Self {
        Self {
            notes: true,
            docker: true,
            azure_devops: true,
        }
    }
}

impl PanelVisibility {
    /// Modo essencial: só o que quase todo mundo usa; os demais ligam em Configurações.
    pub const ESSENTIAL: Self = Self {
        notes: false,
        docker: false,
        azure_devops: false,
    };

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

fn default_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

pub const MIN_WINDOW_OPACITY: f32 = 0.5;

fn default_window_opacity() -> f32 {
    1.0
}

fn is_one(value: &f32) -> bool {
    *value >= 1.0
}

/// Limita a opacidade da janela a `MIN_WINDOW_OPACITY..=1.0` (NaN vira 1.0).
pub fn clamp_window_opacity(value: f32) -> f32 {
    if value.is_nan() {
        1.0
    } else {
        value.clamp(MIN_WINDOW_OPACITY, 1.0)
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// When closing a tab, pane or the window asks for confirmation (Settings > Terminal).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseConfirmMode {
    /// Only when an agent or a command is still running in what closes.
    #[default]
    ActiveWork,
    /// Also when closing the window with more than one tab open.
    MultipleTabs,
    Never,
}

impl CloseConfirmMode {
    pub const ALL: [Self; 3] = [Self::ActiveWork, Self::MultipleTabs, Self::Never];

    pub fn label(self) -> &'static str {
        match self {
            Self::ActiveWork => "Agente ou comando ativo",
            Self::MultipleTabs => "Várias abas",
            Self::Never => "Nunca",
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::ActiveWork
    }
}

/// Vertical density preset (Settings > Appearance).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockDensity {
    #[default]
    Comfortable,
    Compact,
}

impl BlockDensity {
    pub fn is_default(&self) -> bool {
        *self == Self::Comfortable
    }
}

/// When Orbit may keep the machine awake while work is running (Windows only effect).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeepAwakeMode {
    /// Only while plugged in.
    #[default]
    OnAc,
    Always,
    Never,
}

impl KeepAwakeMode {
    pub fn is_default(&self) -> bool {
        *self == Self::OnAc
    }
}

/// What Orbit does when a program rings the terminal bell (`BEL`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalBell {
    /// Ignore the bell (the behavior before this option existed).
    #[default]
    Off,
    /// Mark the tab with a bell until it is seen.
    Mark,
    /// Mark the tab and send a native notification when the tab is not in view.
    Notify,
}

impl TerminalBell {
    pub const ALL: [Self; 3] = [Self::Off, Self::Mark, Self::Notify];

    pub fn is_default(&self) -> bool {
        *self == Self::Off
    }

    /// Portuguese label; the UI translates it at display time.
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Ignorar",
            Self::Mark => "Marcar a aba",
            Self::Notify => "Marcar e notificar",
        }
    }
}

/// Preferred terminal cursor shape (Settings > Terminal).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalCursorStyle {
    #[default]
    Block,
    Beam,
    Underline,
}

impl TerminalCursorStyle {
    pub const ALL: [Self; 3] = [Self::Block, Self::Beam, Self::Underline];

    pub fn label(self) -> &'static str {
        match self {
            Self::Block => "Bloco",
            Self::Beam => "Barra",
            Self::Underline => "Sublinhado",
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::Block
    }
}

/// When pasting into the terminal asks for confirmation (Settings > Terminal).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PasteConfirmMode {
    /// Multi-line or control-carrying text, only where the program did not enable
    /// bracketed paste (cmd, PowerShell, many SSH sessions).
    #[default]
    WithoutBracketed,
    /// Multi-line or control-carrying text, even with bracketed paste.
    Always,
    Never,
}

impl PasteConfirmMode {
    pub const ALL: [Self; 3] = [Self::WithoutBracketed, Self::Always, Self::Never];

    pub fn label(self) -> &'static str {
        match self {
            Self::WithoutBracketed => "Sem bracketed paste",
            Self::Always => "Sempre",
            Self::Never => "Nunca",
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::WithoutBracketed
    }
}

/// What programs outside Orbit may do through the local API and MCP (Settings > Remote).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ApiAccess {
    /// Nothing listens.
    #[default]
    Off,
    /// See groups, terminals, files, Git and notes, without changing anything.
    Read,
    /// Also open terminals and run commands as the user.
    Full,
}

impl ApiAccess {
    pub fn is_default(&self) -> bool {
        *self == Self::Off
    }
}

/// Non-secret Orbit Remote settings persisted in `config.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteConfig {
    /// Relay base URL. Empty means the remote client is disabled.
    pub relay_url: String,
    /// Optional name announced by this desktop to paired devices.
    pub desktop_name: Option<String>,
}

impl RemoteConfig {
    pub fn sanitized(mut self) -> Self {
        self.relay_url = self.relay_url.trim().trim_end_matches('/').to_string();
        self.desktop_name = self
            .desktop_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(ToOwned::to_owned);
        self
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            font_family: DEFAULT_FONT_FAMILY.to_string(),
            font_size: DEFAULT_FONT_SIZE,
            theme: ThemeSelection::dark(),
            default_shell: None,
            vaults: Vec::new(),
            notes_template: None,
            background: BackgroundImageConfig::default(),
            remote: RemoteConfig::default(),
            language: crate::UiLanguage::default(),
            accent: None,
            block_density: BlockDensity::default(),
            always_show_block_actions: false,
            sticky_command_header: true,
            output_cards: true,
            composer_vim: false,
            command_corrections: false,
            window_opacity: 1.0,
            prompt_chips: false,
            hide_secrets_on_screen: false,
            inherit_cwd_new_tab: true,
            inherit_cwd_split: true,
            notify_long_commands: true,
            kitty_keyboard: true,
            prompt_suggestions: false,
            prompt_natural_language: false,
            notify_agent_events: true,
            away_summary: true,
            notify_pr_checks: true,
            terminal_bell: TerminalBell::Off,
            global_hotkey: true,
            url_scheme: false,
            close_confirm: CloseConfirmMode::default(),
            keep_awake: KeepAwakeMode::OnAc,
            cursor_style: TerminalCursorStyle::Block,
            cursor_blink: false,
            font_ligatures: false,
            paste_confirm: PasteConfirmMode::default(),
            focus_follows_mouse: false,
            orchestrator_provider: None,
            orchestrator_mode: OrchestratorMode::Auto,
            orchestrator_manual_profile: None,
            ssh_hosts: Vec::new(),
            ssh_auto_blocks: false,
            voice_dictation_command: None,
            restore_scrollback: true,
            custom_agents: Vec::new(),
            request_undo: true,
            activity: ActivityConfig::default(),
            worktree_setup: Default::default(),
            orchestrator_advisor: None,
            keybindings: Default::default(),
            vertical_tabs: false,
            agent_flow_panel: false,
            git_collapse_generated: true,
            claude_defaults: Default::default(),
            autonomy: Default::default(),
            usage: Default::default(),
            environment: Default::default(),
            panels: PanelVisibility::default(),
            look: Default::default(),
            lsp_trusted_folders: Vec::new(),
            api_access: ApiAccess::default(),
            pinned: Vec::new(),
        }
    }
}

/// Keep only a known accent preset ID or a valid `#rrggbb` color (normalized lowercase).
fn sanitize_accent(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(preset) = crate::theme::ACCENT_PRESETS
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(trimmed))
    {
        return Some(preset.id.to_string());
    }
    crate::theme::HexColor::parse_hex(trimmed)
        .ok()
        .map(|hex| hex.with_alpha(1.0).to_hex())
}

impl AppConfig {
    /// Clamp a font size to `[MIN_FONT_SIZE, MAX_FONT_SIZE]`, falling back to
    /// [`DEFAULT_FONT_SIZE`] for non-finite values.
    pub fn clamp_font_size(size: f32) -> f32 {
        if !size.is_finite() {
            DEFAULT_FONT_SIZE
        } else {
            size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
        }
    }

    /// Normalize all configuration fields into safe, valid ranges.
    pub fn sanitized(mut self) -> Self {
        let trimmed_font = self.font_family.trim();
        if trimmed_font.is_empty() {
            self.font_family = DEFAULT_FONT_FAMILY.to_string();
        } else if trimmed_font.len() != self.font_family.len() {
            self.font_family = trimmed_font.to_string();
        }

        self.font_size = Self::clamp_font_size(self.font_size);
        self.theme = self.theme.sanitized();
        self.accent = self.accent.as_deref().and_then(sanitize_accent);
        self.orchestrator_provider = self
            .orchestrator_provider
            .as_deref()
            .map(|v| v.trim().to_ascii_lowercase())
            .filter(|v| !v.is_empty());
        self.orchestrator_manual_profile = self
            .orchestrator_manual_profile
            .take()
            .map(ManualProfile::sanitized);
        self.ssh_hosts = std::mem::take(&mut self.ssh_hosts)
            .into_iter()
            .filter_map(crate::ssh::SavedSshHost::sanitized)
            .collect();
        self.autonomy = std::mem::take(&mut self.autonomy).sanitized();
        if let Some(a) = self.orchestrator_advisor.as_mut() {
            a.max_calls = a.call_limit();
        }
        self.environment = std::mem::take(&mut self.environment).sanitized();

        self.default_shell = self
            .default_shell
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        self.voice_dictation_command = self
            .voice_dictation_command
            .as_deref()
            .map(|s| s.chars().filter(|c| !c.is_control()).collect::<String>())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let mut deduped_vaults = Vec::with_capacity(self.vaults.len());
        for vault in self.vaults {
            let trimmed = vault.to_string_lossy().trim().to_string();
            if trimmed.is_empty() {
                continue;
            }
            let candidate = PathBuf::from(trimmed);
            let already_present = deduped_vaults.iter().any(|existing: &PathBuf| {
                #[cfg(windows)]
                {
                    existing
                        .to_string_lossy()
                        .eq_ignore_ascii_case(&candidate.to_string_lossy())
                }
                #[cfg(not(windows))]
                {
                    existing == &candidate
                }
            });
            if !already_present {
                deduped_vaults.push(candidate);
            }
        }
        self.vaults = deduped_vaults;
        self.background = self.background.sanitized();
        self.remote = self.remote.sanitized();
        self.window_opacity = clamp_window_opacity(self.window_opacity);

        self
    }

    pub fn normalized_default_shell(&self) -> Option<&str> {
        self.default_shell
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    pub fn set_font_size(&mut self, next: f32) -> bool {
        let clamped = Self::clamp_font_size(next);
        if (self.font_size - clamped).abs() < 0.01 {
            false
        } else {
            self.font_size = clamped;
            true
        }
    }

    pub fn increase_font_size(&mut self) -> bool {
        let next = ((self.font_size + FONT_SIZE_STEP) * 2.0).round() / 2.0;
        self.set_font_size(next)
    }

    pub fn decrease_font_size(&mut self) -> bool {
        let next = ((self.font_size - FONT_SIZE_STEP) * 2.0).round() / 2.0;
        self.set_font_size(next)
    }
}

/// Rendering mode for a terminal session (`blocks` vs `raw`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DisplayMode {
    #[default]
    Blocks,
    Raw,
}

impl DisplayMode {
    pub fn is_blocks(self) -> bool {
        matches!(self, Self::Blocks)
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Blocks => Self::Raw,
            Self::Raw => Self::Blocks,
        }
    }
}

/// Split direction for persisted pane layouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PersistedSplitAxis {
    Vertical,
    Horizontal,
}

/// Recursive binary tree describing a tab's `pane_grid` split layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum PersistedPaneNode {
    Pane {
        session_index: usize,
    },
    Split {
        axis: PersistedSplitAxis,
        /// Split ratio stored in thousandths (`100..=900` -> `0.10..=0.90`).
        ratio_milli: u16,
        a: Box<PersistedPaneNode>,
        b: Box<PersistedPaneNode>,
    },
}

/// Finished command block saved in `state.json` for history restoration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedBlock {
    pub id: BlockId,
    pub command: String,
    pub output: String,
    pub status: BlockStatus,
    pub exit_code: Option<i32>,
    pub cwd: Option<String>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_us: Option<u64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub bookmarked: bool,
}

impl PersistedBlock {
    /// Convert a finished [`CommandBlock`] into a [`PersistedBlock`], truncating oversized output.
    ///
    /// Returns `None` for blocks that are still running/pending.
    pub fn from_command_block(block: &CommandBlock) -> Option<Self> {
        if !block.status.is_terminal() && block.finished_at.is_none() {
            return None;
        }
        Some(Self {
            id: block.id,
            command: block.command.clone(),
            output: truncate_output_bytes(&block.output, MAX_PERSISTED_BLOCK_OUTPUT_BYTES),
            status: block.status,
            exit_code: block.exit_code,
            cwd: block.cwd.clone(),
            started_at: block.started_at,
            finished_at: block.finished_at,
            duration_us: block.duration_us,
            bookmarked: block.bookmarked,
        })
    }

    /// Reconstruct a domain [`CommandBlock`] detached from any previous PTY grid coordinates.
    pub fn to_command_block(&self) -> CommandBlock {
        CommandBlock {
            id: self.id,
            command: self.command.clone(),
            output: self.output.clone(),
            status: self.status,
            exit_code: self.exit_code,
            cwd: self.cwd.clone(),
            prompt_start_line: None,
            command_start_line: None,
            output_start_line: None,
            output_start_col: 0,
            output_end_line: None,
            started_at: self.started_at,
            finished_at: self.finished_at,
            duration_us: self.duration_us,
            bookmarked: self.bookmarked,
        }
    }

    pub fn sanitized(mut self) -> Self {
        self.output = truncate_output_bytes(&self.output, MAX_PERSISTED_BLOCK_OUTPUT_BYTES);
        self
    }
}

/// Filter, limit, and truncate a slice of [`CommandBlock`]s for persistence.
///
/// Only finished blocks are persisted, keeping at most [`MAX_PERSISTED_BLOCKS_PER_SESSION`]
/// of the most recent blocks and truncating each block's output to
/// [`MAX_PERSISTED_BLOCK_OUTPUT_BYTES`].
pub fn persist_blocks(blocks: &[CommandBlock]) -> Vec<PersistedBlock> {
    let finished: Vec<PersistedBlock> = blocks
        .iter()
        .filter_map(PersistedBlock::from_command_block)
        .collect();
    let skip = finished
        .len()
        .saturating_sub(MAX_PERSISTED_BLOCKS_PER_SESSION);
    finished.into_iter().skip(skip).collect()
}

/// Truncate `text` so its UTF-8 byte length is at most `max_bytes`, never slicing mid-codepoint.
pub fn truncate_output_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }

    if max_bytes <= TRUNCATED_MARKER.len() {
        let mut end = max_bytes;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        return text[..end].to_string();
    }

    let mut cut = max_bytes - TRUNCATED_MARKER.len();
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }

    let mut out = String::with_capacity(cut + TRUNCATED_MARKER.len());
    out.push_str(&text[..cut]);
    out.push_str(TRUNCATED_MARKER);
    out
}

/// Persisted terminal/agent session inside a tab.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PersistedSession {
    pub id: SessionId,
    pub title: String,
    pub kind: SessionKind,
    #[serde(
        default,
        deserialize_with = "crate::agent::deserialize_optional_agent_kind"
    )]
    pub agent_kind: Option<AgentKind>,
    pub agent_options: crate::agent_options::AgentRunOptions,
    pub custom_agent: Option<String>,
    /// Conversa da CLI a retomar (ver [`crate::Session::conversation`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    pub cwd: PathBuf,
    pub display_mode: DisplayMode,
    pub blocks: Vec<PersistedBlock>,
}

impl Default for PersistedSession {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4(),
            title: "Shell 1".to_string(),
            kind: SessionKind::Shell,
            agent_kind: None,
            agent_options: Default::default(),
            custom_agent: None,
            conversation: None,
            cwd: PathBuf::from("."),
            display_mode: DisplayMode::Blocks,
            blocks: Vec::new(),
        }
    }
}

impl PersistedSession {
    pub fn sanitized(mut self) -> Self {
        let skip = self
            .blocks
            .len()
            .saturating_sub(MAX_PERSISTED_BLOCKS_PER_SESSION);
        self.blocks = self
            .blocks
            .into_iter()
            .skip(skip)
            .map(PersistedBlock::sanitized)
            .collect();
        self
    }
}

/// Kind of persisted workspace tab (`terminal` with split panes vs `file` text editor).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PersistedTabKind {
    #[default]
    Terminal,
    File,
}

/// Persisted tab containing either one or more split terminal sessions or an open file editor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PersistedTab {
    pub kind: PersistedTabKind,
    pub title: String,
    pub active_session_index: usize,
    pub layout: Option<PersistedPaneNode>,
    pub sessions: Vec<PersistedSession>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_path: Option<PathBuf>,
    /// Titulo dado pelo usuario (F2); ausente quando o titulo e automatico.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_title: Option<String>,
}

impl PersistedTab {
    pub fn sanitized(mut self) -> Self {
        match self.kind {
            PersistedTabKind::Terminal => {
                self.file_path = None;
                self.custom_title = self
                    .custom_title
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty());
                self.sessions = self
                    .sessions
                    .into_iter()
                    .map(PersistedSession::sanitized)
                    .collect();
                if !self.sessions.is_empty() {
                    self.active_session_index =
                        self.active_session_index.min(self.sessions.len() - 1);
                } else {
                    self.active_session_index = 0;
                }
            }
            PersistedTabKind::File => {
                self.sessions.clear();
                self.layout = None;
                self.active_session_index = 0;
                self.file_path = self.file_path.filter(|p| !p.as_os_str().is_empty());
                self.custom_title = None;
            }
        }
        self
    }

    pub fn is_valid(&self) -> bool {
        match self.kind {
            PersistedTabKind::Terminal => !self.sessions.is_empty(),
            PersistedTabKind::File => self
                .file_path
                .as_ref()
                .is_some_and(|p| !p.as_os_str().is_empty()),
        }
    }
}

/// Persisted workspace with its open tabs and project links.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PersistedWorkspace {
    pub id: WorkspaceId,
    pub name: String,
    pub root_path: PathBuf,
    pub active_tab_index: Option<usize>,
    pub tabs: Vec<PersistedTab>,
    #[serde(default)]
    pub project_links: Vec<ProjectLink>,
    #[serde(default)]
    pub azure_devops: AzureDevOpsConfig,
    /// Last time this workspace was opened, used by the welcome screen's "Recentes".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_opened_at: Option<DateTime<Utc>>,
    /// Vaults mapped to this project as AI reference.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked_vaults: Vec<PathBuf>,
    /// Vault, folder or file links kept only on this computer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local_vault_links: Vec<VaultLink>,
    /// Vault links declared by the repository and approved on this computer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approved_vault_links: Vec<VaultApproval>,
    /// Vault chosen for a name that several configured vaults share.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub vault_choices: BTreeMap<String, PathBuf>,
    /// Perfil de ambiente escolhido para este projeto.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_profile: Option<String>,
    /// Ícone do projeto, como em [`crate::Workspace::icon`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Out of the project list, as in [`crate::Workspace::hidden`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

impl Default for PersistedWorkspace {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4(),
            name: "Local".to_string(),
            root_path: PathBuf::from("."),
            active_tab_index: None,
            tabs: Vec::new(),
            project_links: Vec::new(),
            azure_devops: AzureDevOpsConfig::default(),
            last_opened_at: None,
            linked_vaults: Vec::new(),
            local_vault_links: Vec::new(),
            approved_vault_links: Vec::new(),
            vault_choices: Default::default(),
            env_profile: None,
            icon: None,
            hidden: false,
        }
    }
}

impl PersistedWorkspace {
    pub fn sanitized(mut self) -> Self {
        if self.name.trim().is_empty() {
            self.name = "Local".to_string();
        }
        self.tabs = self
            .tabs
            .into_iter()
            .map(PersistedTab::sanitized)
            .filter(PersistedTab::is_valid)
            .collect();
        self.project_links = self
            .project_links
            .into_iter()
            .map(ProjectLink::sanitized)
            .filter(ProjectLink::is_valid)
            .collect();
        self.azure_devops = self.azure_devops.sanitized();
        self.active_tab_index = if self.tabs.is_empty() {
            None
        } else {
            Some(
                self.active_tab_index
                    .unwrap_or(0)
                    .min(self.tabs.len().saturating_sub(1)),
            )
        };
        self
    }
}

/// Root persisted application state saved in `state.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PersistedState {
    pub version: u32,
    pub active_workspace_id: Option<WorkspaceId>,
    pub workspaces: Vec<PersistedWorkspace>,
    #[serde(default)]
    pub explorer_open: bool,
    #[serde(default)]
    pub notes_open: bool,
    /// Última edição da tela de Novidades que a pessoa viu; 0 em quem vem de antes dela.
    #[serde(default)]
    pub news_seen: u32,
    #[serde(default)]
    pub side_widths: SidePanelWidths,
}

/// Width, in pixels, the person gave each side panel. `None` follows the panel's default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SidePanelWidths {
    /// Left sidebar, whatever it shows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<u16>,
    /// Live flow of the agent in the active tab.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_flow: Option<u16>,
    /// Context panel (project links).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<u16>,
    /// Inspector inside the Flow screen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flow_inspector: Option<u16>,
}

impl Default for PersistedState {
    fn default() -> Self {
        Self {
            version: STATE_SCHEMA_VERSION,
            active_workspace_id: None,
            workspaces: Vec::new(),
            explorer_open: false,
            notes_open: false,
            news_seen: 0,
            side_widths: SidePanelWidths::default(),
        }
    }
}

impl PersistedState {
    pub fn sanitized(mut self) -> Self {
        self.version = STATE_SCHEMA_VERSION;
        self.workspaces = self
            .workspaces
            .into_iter()
            .map(PersistedWorkspace::sanitized)
            .collect();
        let saved = self
            .active_workspace_id
            .and_then(|active| self.workspaces.iter().position(|w| w.id == active));
        // The project on screen is never a hidden one.
        let on_screen = saved
            .or_else(|| self.workspaces.iter().position(|w| !w.hidden))
            .unwrap_or(0);
        self.active_workspace_id = self.workspaces.get_mut(on_screen).map(|w| {
            w.hidden = false;
            w.id
        });
        self
    }
}

/// Pure, testable resolver for Orbit's configuration/state directory.
///
/// Precedence:
/// 1. `ORBIT_CONFIG_DIR` override (if set and non-empty).
/// 2. Windows: `<base_config_dir>\Orbit` (`%APPDATA%\Orbit`);
///    Linux/macOS: `<base_config_dir>/orbit` (`~/.config/orbit`).
/// 3. Fallback under `home_dir` or system temp directory.
pub fn resolve_config_dir_with(
    env_override: Option<&str>,
    base_config_dir: Option<&Path>,
    home_dir: Option<&Path>,
    is_windows: bool,
) -> PathBuf {
    if let Some(custom) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(custom);
    }

    let app_folder = if is_windows { "Orbit" } else { "orbit" };

    if let Some(base) = base_config_dir {
        return base.join(app_folder);
    }

    if let Some(home) = home_dir {
        if is_windows {
            return home.join("AppData").join("Roaming").join(app_folder);
        }
        return home.join(".config").join(app_folder);
    }

    std::env::temp_dir().join(app_folder)
}

/// Resolve Orbit's configuration and state directory for the current host OS.
pub fn resolve_config_dir() -> PathBuf {
    let env_override = std::env::var(CONFIG_DIR_ENV).ok();
    let base_dirs = BaseDirs::new();
    let base_config = base_dirs.as_ref().map(BaseDirs::config_dir);
    let home = base_dirs.as_ref().map(BaseDirs::home_dir);
    if env_override
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty())
        || base_config.is_some()
        || home.is_some()
    {
        return resolve_config_dir_with(env_override.as_deref(), base_config, home, cfg!(windows));
    }
    if let Some(proj) = ProjectDirs::from("", "", "orbit") {
        return proj.config_dir().to_path_buf();
    }
    resolve_config_dir_with(None, None, None, cfg!(windows))
}

/// Validate a saved working directory, falling back to `fallback` (or home/current dir)
/// when the saved directory no longer exists on disk.
pub fn resolve_existing_dir(saved: &Path, fallback: &Path) -> PathBuf {
    if saved.is_dir() {
        return saved.to_path_buf();
    }
    if fallback.is_dir() {
        return fallback.to_path_buf();
    }
    if let Ok(cwd) = std::env::current_dir() {
        if cwd.is_dir() {
            return cwd;
        }
    }
    if let Some(user_dirs) = UserDirs::new() {
        let home = user_dirs.home_dir();
        if home.is_dir() {
            return home.to_path_buf();
        }
    }
    PathBuf::from(".")
}

/// Atomic file-backed persistence store for `config.toml` and `state.json`.
#[derive(Debug, Clone)]
pub struct OrbitStorage {
    config_dir: PathBuf,
}

impl OrbitStorage {
    pub fn new(config_dir: impl Into<PathBuf>) -> Self {
        Self {
            config_dir: config_dir.into(),
        }
    }

    pub fn default_store() -> Self {
        Self::new(resolve_config_dir())
    }

    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    pub fn config_path(&self) -> PathBuf {
        self.config_dir.join(CONFIG_FILE_NAME)
    }

    pub fn state_path(&self) -> PathBuf {
        self.config_dir.join(STATE_FILE_NAME)
    }

    pub fn remote_path(&self) -> PathBuf {
        self.config_dir.join(REMOTE_FILE_NAME)
    }

    pub fn themes_dir(&self) -> PathBuf {
        self.config_dir.join(THEMES_DIR_NAME)
    }

    pub fn links_path(&self) -> PathBuf {
        self.config_dir.join(LINKS_FILE_NAME)
    }

    /// No `config.toml` and no `state.json` yet: Orbit is opening for the first time on this
    /// machine. Check it before anything is written.
    pub fn is_new_install(&self) -> bool {
        !self.config_path().exists() && !self.state_path().exists()
    }

    /// Load `config.toml`, gracefully falling back to [`AppConfig::default`] if missing or corrupt.
    pub fn load_config(&self) -> AppConfig {
        let path = self.config_path();
        let Ok(raw) = fs::read_to_string(&path) else {
            return AppConfig::default();
        };
        match toml::from_str::<AppConfig>(&raw) {
            Ok(cfg) => cfg.sanitized(),
            Err(_) => AppConfig::default(),
        }
    }

    /// Atomically write `config.toml`, creating the config directory if needed.
    pub fn save_config(&self, config: &AppConfig) -> io::Result<()> {
        let sanitized = config.clone().sanitized();
        let serialized = toml::to_string_pretty(&sanitized)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
        atomic_write(&self.config_path(), serialized.as_bytes())
    }

    /// Load `state.json`, returning `None` gracefully if missing or corrupt.
    pub fn load_state(&self) -> Option<PersistedState> {
        let path = self.state_path();
        let raw = fs::read_to_string(&path).ok()?;
        let parsed = serde_json::from_str::<PersistedState>(&raw).ok()?;
        Some(parsed.sanitized())
    }

    /// Atomically write `state.json`, creating the config directory if needed.
    pub fn save_state(&self, state: &PersistedState) -> io::Result<()> {
        let sanitized = state.clone().sanitized();
        let serialized = serde_json::to_vec_pretty(&sanitized)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
        atomic_write(&self.state_path(), &serialized)
    }

    pub fn scrollback_dir(&self) -> PathBuf {
        self.config_dir.join(SCROLLBACK_DIR_NAME)
    }

    fn scrollback_path(&self, session: uuid::Uuid) -> PathBuf {
        self.scrollback_dir().join(format!("{session}.ansi"))
    }

    /// Saved screen and history of a shell session (see [`Self::save_scrollbacks`]).
    pub fn load_scrollback(&self, session: uuid::Uuid) -> Option<String> {
        let raw = fs::read(self.scrollback_path(session)).ok()?;
        let text = String::from_utf8_lossy(&raw).into_owned();
        (!text.is_empty()).then_some(text)
    }

    /// Writes the `changed` sessions, one file each (owner-only on Unix, since terminal
    /// output can hold secrets), and removes the files of sessions not in `keep`.
    pub fn save_scrollbacks(
        &self,
        changed: &[(uuid::Uuid, String)],
        keep: &[uuid::Uuid],
    ) -> io::Result<()> {
        for (id, text) in changed {
            let bytes = cap_scrollback(text, MAX_SCROLLBACK_BYTES);
            atomic_write_private(&self.scrollback_path(*id), bytes.as_bytes())?;
        }
        let keep: std::collections::HashSet<String> =
            keep.iter().map(|id| format!("{id}.ansi")).collect();
        self.prune_scrollbacks(|name| keep.contains(name))
    }

    /// Removes every saved scrollback.
    pub fn clear_scrollbacks(&self) -> io::Result<()> {
        self.prune_scrollbacks(|_| false)
    }

    fn prune_scrollbacks(&self, keep: impl Fn(&str) -> bool) -> io::Result<()> {
        let entries = match fs::read_dir(self.scrollback_dir()) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".ansi") && !keep(&name) {
                let _ = fs::remove_file(entry.path());
            }
        }
        Ok(())
    }

    /// Loads the secret-bearing remote identity/device file, if it exists.
    pub fn load_remote<T: DeserializeOwned>(&self) -> io::Result<Option<T>> {
        let raw = match fs::read(self.remote_path()) {
            Ok(raw) => raw,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err),
        };
        serde_json::from_slice(&raw)
            .map(Some)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
    }

    /// Atomically writes the secret-bearing remote file with owner-only
    /// permissions on Unix.
    pub fn save_remote<T: Serialize>(&self, remote: &T) -> io::Result<()> {
        let serialized = serde_json::to_vec_pretty(remote)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
        atomic_write_private(&self.remote_path(), &serialized)
    }
}

/// Upper bound of one saved scrollback file.
pub const MAX_SCROLLBACK_BYTES: usize = 1024 * 1024;

/// Keeps the newest part of `text` within `max` bytes, cut at a line start.
fn cap_scrollback(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    match text[start..].find('\n') {
        Some(nl) => &text[start + nl + 1..],
        None => &text[start..],
    }
}

/// Write `bytes` atomically by creating a sibling temporary file, syncing it, and renaming it
/// into place so target files are never left truncated or corrupted on crash.
pub fn atomic_write(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;

    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("orbit-file");
    let pid = std::process::id();
    let seq = ATOMIC_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.{pid}.{seq}.tmp"));

    let write_res = (|| -> io::Result<()> {
        let mut file = File::create(&tmp_path)?;
        file.write_all(bytes)?;
        let _ = file.sync_all();
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    Ok(())
}

/// Atomically writes a private file, setting 0600 before it becomes visible on
/// Unix. Used for `remote.json`, which contains the desktop's private key.
pub fn atomic_write_private(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;

    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("orbit-private-file");
    let seq = ATOMIC_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.{}.{}.tmp", std::process::id(), seq));

    let write_res = (|| -> io::Result<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp_path, target) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configs_without_pinned_rail_items_still_load() {
        let old: AppConfig = toml::from_str("font_size = 15.0\n").unwrap();
        assert!(old.pinned.is_empty());
        assert_eq!(old.font_size, 15.0);
        assert!(!toml::to_string(&old).unwrap().contains("pinned"));

        let pinned: AppConfig = toml::from_str("pinned = [\"notes\", \"remote\"]\n").unwrap();
        assert_eq!(pinned.pinned, vec![RailItem::Notes, RailItem::Remote]);
    }

    #[test]
    fn unknown_pinned_rail_items_are_ignored_on_load() {
        let cfg: AppConfig = toml::from_str(
            "font_size = 15.0\npinned = [\"notes\", \"future_panel\", \"remote\", \"notes\", 42]\n",
        )
        .unwrap();
        assert_eq!(cfg.font_size, 15.0);
        assert_eq!(cfg.pinned, vec![RailItem::Notes, RailItem::Remote]);
    }

    #[test]
    fn lsp_trust_covers_the_folder_and_its_subfolders_only() {
        let mut cfg = AppConfig::default();
        let root = PathBuf::from("/home/caio/orbit");
        assert!(!cfg.lsp_trusts(&root));
        assert!(cfg.trust_lsp_folder(root.clone()));
        assert!(!cfg.trust_lsp_folder(root.join("crates")));
        assert!(cfg.lsp_trusts(&root));
        assert!(cfg.lsp_trusts(&root.join("crates")));
        assert!(!cfg.lsp_trusts(&PathBuf::from("/home/caio/orbit-fork")));
        assert!(!cfg.lsp_trusts(&PathBuf::from("/home/caio")));

        let text = toml::to_string(&cfg).unwrap();
        let back: AppConfig = toml::from_str(&text).unwrap();
        assert_eq!(back.lsp_trusted_folders, vec![root]);
        assert!(!toml::to_string(&AppConfig::default())
            .unwrap()
            .contains("lsp_trusted_folders"));
    }

    #[test]
    fn terminal_bell_is_off_by_default_and_round_trips() {
        assert_eq!(AppConfig::default().terminal_bell, TerminalBell::Off);
        let config = AppConfig {
            terminal_bell: TerminalBell::Notify,
            ..AppConfig::default()
        };
        let text = toml::to_string(&config).unwrap();
        assert!(text.contains("terminal_bell = \"notify\""), "{text}");
        let back: AppConfig = toml::from_str(&text).unwrap();
        assert_eq!(back.terminal_bell, TerminalBell::Notify);
        assert!(!toml::to_string(&AppConfig::default())
            .unwrap()
            .contains("terminal_bell"));
    }
    use chrono::Duration;
    use uuid::Uuid;

    #[test]
    fn persisted_tab_custom_title_is_optional_and_sanitized() {
        // Estado salvo antes do titulo manual: carrega sem titulo manual.
        let old: PersistedTab =
            serde_json::from_str(r#"{"kind":"terminal","title":"bash"}"#).unwrap();
        assert_eq!(old.custom_title, None);
        // Sem titulo manual o campo nao e gravado.
        assert!(!serde_json::to_string(&old)
            .unwrap()
            .contains("custom_title"));

        let tab = PersistedTab {
            custom_title: Some("  Deploy  ".to_string()),
            ..PersistedTab::default()
        };
        let json = serde_json::to_string(&tab).unwrap();
        let back: PersistedTab = serde_json::from_str(&json).unwrap();
        assert_eq!(back.sanitized().custom_title.as_deref(), Some("Deploy"));

        let blank = PersistedTab {
            custom_title: Some("   ".to_string()),
            ..PersistedTab::default()
        };
        assert_eq!(blank.sanitized().custom_title, None);
        let file = PersistedTab {
            kind: PersistedTabKind::File,
            file_path: Some(PathBuf::from("/tmp/a.rs")),
            custom_title: Some("x".to_string()),
            ..PersistedTab::default()
        };
        assert_eq!(file.sanitized().custom_title, None);
    }

    fn temp_test_dir(label: &str) -> PathBuf {
        let seq = ATOMIC_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "orbit-storage-test-{label}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn new_install_means_no_config_and_no_state() {
        let dir = temp_test_dir("new-install");
        let storage = OrbitStorage::new(&dir);
        assert!(storage.is_new_install());
        storage.save_config(&AppConfig::default()).unwrap();
        assert!(!storage.is_new_install());
        fs::remove_file(storage.config_path()).unwrap();
        fs::write(storage.state_path(), "{}").unwrap();
        assert!(!storage.is_new_install());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_config_dir_with_env_override_and_os_conventions() {
        let override_dir = resolve_config_dir_with(
            Some("  /custom/orbit-cfg  "),
            Some(Path::new("/home/dev/.config")),
            Some(Path::new("/home/dev")),
            false,
        );
        assert_eq!(override_dir, PathBuf::from("/custom/orbit-cfg"));

        // Blank ORBIT_CONFIG_DIR falls through to OS conventions
        let linux_dir = resolve_config_dir_with(
            Some("   "),
            Some(Path::new("/home/dev/.config")),
            Some(Path::new("/home/dev")),
            false,
        );
        assert_eq!(linux_dir, PathBuf::from("/home/dev/.config/orbit"));

        let win_dir = resolve_config_dir_with(
            None,
            Some(Path::new(r"C:\Users\Caio\AppData\Roaming")),
            Some(Path::new(r"C:\Users\Caio")),
            true,
        );
        assert_eq!(
            win_dir,
            PathBuf::from(r"C:\Users\Caio\AppData\Roaming").join("Orbit")
        );

        let fallback_unix =
            resolve_config_dir_with(None, None, Some(Path::new("/home/dev")), false);
        assert_eq!(fallback_unix, PathBuf::from("/home/dev/.config/orbit"));

        let fallback_win =
            resolve_config_dir_with(None, None, Some(Path::new(r"C:\Users\Caio")), true);
        assert_eq!(
            fallback_win,
            PathBuf::from(r"C:\Users\Caio")
                .join("AppData")
                .join("Roaming")
                .join("Orbit")
        );

        // Live ORBIT_CONFIG_DIR environment variable override check
        let prev = std::env::var_os(CONFIG_DIR_ENV);
        let custom_env_dir = temp_test_dir("env-override");
        std::env::set_var(CONFIG_DIR_ENV, &custom_env_dir);
        assert_eq!(resolve_config_dir(), custom_env_dir);
        match prev {
            Some(val) => std::env::set_var(CONFIG_DIR_ENV, val),
            None => std::env::remove_var(CONFIG_DIR_ENV),
        }
    }

    #[test]
    fn ssh_hosts_round_trip_without_secrets() {
        let text = r#"
font_size = 14.0

[[ssh_hosts]]
name = "prod"
host = "10.0.0.5"
user = "deploy"
port = 2222
auto_enable_blocks = true
password = "nao-deve-ser-lido"

[[ssh_hosts]]
host = "-oProxyCommand=x"
"#;
        let cfg: AppConfig = toml::from_str(text).expect("parse");
        let cfg = cfg.sanitized();
        assert_eq!(cfg.ssh_hosts.len(), 1);
        assert_eq!(cfg.ssh_hosts[0].user.as_deref(), Some("deploy"));
        assert!(cfg.ssh_hosts[0].auto_enable_blocks);
        let out = toml::to_string_pretty(&cfg).expect("serialize");
        assert!(out.contains("[[ssh_hosts]]"), "{out}");
        assert!(out.contains("auto_enable_blocks = true"), "{out}");
        assert!(!out.contains("password"), "{out}");
        assert!(!toml::to_string(&AppConfig::default())
            .expect("serialize")
            .contains("ssh_hosts"));
    }

    #[test]
    fn notes_template_is_optional_and_stays_out_of_file() {
        let old: AppConfig = toml::from_str(
            "font_family = \"JetBrains Mono\"\nfont_size = 14.0\ntheme = \"orbit-dark\"\nvaults = [\"/n\"]\n",
        )
        .expect("old config without notes_template");
        assert_eq!(old.notes_template, None);
        let text = toml::to_string(&old).expect("serialize");
        assert!(!text.contains("notes_template"), "{text}");
        let with = AppConfig {
            notes_template: Some(PathBuf::from("/n/Templates/Nota.md")),
            ..AppConfig::default()
        };
        let back: AppConfig = toml::from_str(&toml::to_string(&with).unwrap()).unwrap();
        assert_eq!(back.notes_template, with.notes_template);
    }

    #[test]
    fn inherit_cwd_defaults_true_and_stays_out_of_file() {
        let old: AppConfig = toml::from_str(
            "font_family = \"JetBrains Mono\"\nfont_size = 14.0\ntheme = \"orbit-dark\"\n",
        )
        .expect("old config");
        assert!(old.inherit_cwd_new_tab && old.inherit_cwd_split);
        let text = toml::to_string(&old).expect("serialize");
        assert!(!text.contains("inherit_cwd"), "{text}");
        let off = AppConfig {
            inherit_cwd_split: false,
            ..AppConfig::default()
        };
        let text = toml::to_string(&off).expect("serialize");
        assert!(text.contains("inherit_cwd_split = false"), "{text}");
        assert!(!text.contains("inherit_cwd_new_tab"), "{text}");
        let back: AppConfig = toml::from_str(&text).expect("roundtrip");
        assert!(back.inherit_cwd_new_tab && !back.inherit_cwd_split);
    }

    #[test]
    fn kitty_keyboard_defaults_on_and_round_trips() {
        let old: AppConfig = toml::from_str(
            "font_family = \"JetBrains Mono\"\nfont_size = 14.0\ntheme = \"orbit-dark\"\n",
        )
        .expect("old config without kitty_keyboard");
        assert!(old.kitty_keyboard);
        let text = toml::to_string(&AppConfig::default()).expect("serialize default");
        assert!(!text.contains("kitty_keyboard"), "{text}");

        let cfg = AppConfig {
            kitty_keyboard: false,
            ..AppConfig::default()
        };
        let text = toml::to_string(&cfg).expect("serialize kitty_keyboard");
        assert!(text.contains("kitty_keyboard = false"), "{text}");
        let back: AppConfig = toml::from_str(&text).expect("parse kitty_keyboard");
        assert!(!back.kitty_keyboard);
    }

    #[test]
    fn density_and_block_actions_default_and_stay_out_of_old_configs() {
        let old: AppConfig = toml::from_str(
            "font_family = \"JetBrains Mono\"\nfont_size = 14.0\ntheme = \"orbit-dark\"\n",
        )
        .expect("old config without the new fields");
        assert_eq!(old.block_density, BlockDensity::Comfortable);
        assert!(!old.always_show_block_actions);
        assert!(!old.vertical_tabs);
        // Config antiga, sem a chave dos painéis, continua mostrando todos.
        assert_eq!(old.panels, PanelVisibility::default());

        let text = toml::to_string(&AppConfig::default()).expect("serialize default");
        assert!(!text.contains("panels"), "{text}");
        assert!(!text.contains("block_density"), "{text}");
        assert!(!text.contains("always_show_block_actions"), "{text}");
        assert!(!text.contains("vertical_tabs"), "{text}");
        assert!(!old.agent_flow_panel);
        assert!(!text.contains("agent_flow_panel"), "{text}");
        assert!(old.git_collapse_generated);
        assert!(!text.contains("git_collapse_generated"), "{text}");

        let compact = AppConfig {
            block_density: BlockDensity::Compact,
            ..AppConfig::default()
        };
        let text = toml::to_string(&compact).expect("serialize compact");
        assert!(text.contains("block_density = \"compact\""), "{text}");
        let back: AppConfig = toml::from_str(&text).expect("parse compact");
        assert_eq!(back.block_density, BlockDensity::Compact);
    }

    #[test]
    fn cursor_style_and_blink_default_and_round_trip() {
        let old: AppConfig = toml::from_str(
            "font_family = \"JetBrains Mono\"\nfont_size = 14.0\ntheme = \"orbit-dark\"\n",
        )
        .expect("old config without cursor fields");
        assert_eq!(old.cursor_style, TerminalCursorStyle::Block);
        assert!(!old.cursor_blink);

        let text = toml::to_string(&AppConfig::default()).expect("serialize default");
        assert!(!text.contains("cursor_style"), "{text}");
        assert!(!text.contains("cursor_blink"), "{text}");

        for style in TerminalCursorStyle::ALL {
            let cfg = AppConfig {
                cursor_style: style,
                cursor_blink: true,
                ..AppConfig::default()
            };
            let text = toml::to_string(&cfg).expect("serialize cursor");
            assert!(text.contains("cursor_blink = true"), "{text}");
            let back: AppConfig = toml::from_str(&text).expect("parse cursor");
            assert_eq!(back.cursor_style, style);
            assert!(back.cursor_blink);
        }
        let beam = toml::to_string(&AppConfig {
            cursor_style: TerminalCursorStyle::Beam,
            ..AppConfig::default()
        })
        .expect("serialize beam");
        assert!(beam.contains("cursor_style = \"beam\""), "{beam}");
    }

    #[test]
    fn paste_confirm_defaults_to_without_bracketed_and_round_trips() {
        let old: AppConfig = toml::from_str(
            "font_family = \"JetBrains Mono\"\nfont_size = 14.0\ntheme = \"orbit-dark\"\n",
        )
        .expect("old config without paste_confirm");
        assert_eq!(old.paste_confirm, PasteConfirmMode::WithoutBracketed);
        let text = toml::to_string(&AppConfig::default()).expect("serialize default");
        assert!(!text.contains("paste_confirm"), "{text}");
        for mode in [PasteConfirmMode::Always, PasteConfirmMode::Never] {
            let text = toml::to_string(&AppConfig {
                paste_confirm: mode,
                ..AppConfig::default()
            })
            .expect("serialize paste_confirm");
            let back: AppConfig = toml::from_str(&text).expect("parse paste_confirm");
            assert_eq!(back.paste_confirm, mode);
        }
    }

    #[test]
    fn bookmarked_blocks_survive_persistence() {
        let mut block = CommandBlock::new("cargo test");
        block.status = BlockStatus::Succeeded;
        block.finished_at = Some(block.started_at);
        block.bookmarked = true;
        let persisted = PersistedBlock::from_command_block(&block).expect("finished block");
        assert!(persisted.bookmarked);
        let json = serde_json::to_string(&persisted).expect("serialize block");
        let back: PersistedBlock = serde_json::from_str(&json).expect("parse block");
        assert!(back.to_command_block().bookmarked);

        block.bookmarked = false;
        let plain = PersistedBlock::from_command_block(&block).expect("finished block");
        let json = serde_json::to_string(&plain).expect("serialize plain block");
        assert!(!json.contains("bookmarked"), "{json}");
    }

    #[test]
    fn window_opacity_defaults_opaque_clamps_and_round_trips() {
        let old: AppConfig = toml::from_str("").expect("old config without window_opacity");
        assert_eq!(old.window_opacity, 1.0);
        let text = toml::to_string(&old).expect("serialize default");
        assert!(!text.contains("window_opacity"), "{text}");

        let cfg = AppConfig {
            window_opacity: 0.8,
            ..AppConfig::default()
        };
        let text = toml::to_string(&cfg).expect("serialize window_opacity");
        assert!(text.contains("window_opacity = 0.8"), "{text}");
        let back: AppConfig = toml::from_str(&text).expect("parse window_opacity");
        assert_eq!(back.window_opacity, 0.8);

        let low: AppConfig = toml::from_str("window_opacity = 0.1").expect("parse low");
        assert_eq!(low.sanitized().window_opacity, MIN_WINDOW_OPACITY);
        assert_eq!(clamp_window_opacity(f32::NAN), 1.0);
        assert_eq!(clamp_window_opacity(3.0), 1.0);
    }

    #[test]
    fn environment_profiles_round_trip_without_secret_values() {
        assert!(AppConfig::default().environment.is_default());
        let mut profile = crate::env_profiles::foundry_template("Foundry");
        profile.vars[2].value = "should-not-persist".into();
        let cfg = AppConfig {
            environment: crate::env_profiles::EnvSettings {
                profiles: vec![profile],
                active: Some("foundry".into()),
            },
            ..AppConfig::default()
        }
        .sanitized();
        let text = toml::to_string(&cfg).expect("serialize environment");
        assert!(text.contains("[[environment.profiles]]"), "{text}");
        assert!(!text.contains("should-not-persist"), "{text}");
        let back: AppConfig = toml::from_str(&text).expect("parse environment");
        assert_eq!(back.environment.active.as_deref(), Some("Foundry"));
        assert_eq!(back.environment, cfg.environment);
    }

    #[test]
    fn hide_secrets_on_screen_defaults_off_and_round_trips() {
        let old: AppConfig = toml::from_str("theme = \"orbit-dark\"\n").expect("old config");
        assert!(!old.hide_secrets_on_screen);
        let cfg = AppConfig {
            hide_secrets_on_screen: true,
            ..AppConfig::default()
        };
        let text = toml::to_string(&cfg).expect("serialize hide_secrets_on_screen");
        assert!(text.contains("hide_secrets_on_screen = true"), "{text}");
        let back: AppConfig = toml::from_str(&text).expect("parse hide_secrets_on_screen");
        assert!(back.hide_secrets_on_screen);
    }

    #[test]
    fn output_cards_default_on_and_round_trip() {
        let old: AppConfig =
            toml::from_str("theme = \"orbit-dark\"\n").expect("old config without output_cards");
        assert!(old.output_cards);
        let text = toml::to_string(&old).expect("serialize default config");
        assert!(!text.contains("output_cards"), "{text}");
        let text = toml::to_string(&AppConfig {
            output_cards: false,
            ..AppConfig::default()
        })
        .expect("serialize output_cards");
        assert!(text.contains("output_cards = false"), "{text}");
    }

    #[test]
    fn sticky_command_header_defaults_on_and_round_trips() {
        let old: AppConfig = toml::from_str("theme = \"orbit-dark\"\n")
            .expect("old config without sticky_command_header");
        assert!(old.sticky_command_header);
        let text = toml::to_string(&old).expect("serialize default config");
        assert!(!text.contains("sticky_command_header"), "{text}");

        let cfg = AppConfig {
            sticky_command_header: false,
            ..AppConfig::default()
        };
        let text = toml::to_string(&cfg).expect("serialize sticky_command_header");
        assert!(text.contains("sticky_command_header = false"), "{text}");
        let back: AppConfig = toml::from_str(&text).expect("parse sticky_command_header");
        assert!(!back.sticky_command_header);
    }

    #[test]
    fn focus_follows_mouse_defaults_off_and_round_trips() {
        let old: AppConfig = toml::from_str(
            "font_family = \"JetBrains Mono\"\nfont_size = 14.0\ntheme = \"orbit-dark\"\n",
        )
        .expect("old config without focus_follows_mouse");
        assert!(!old.focus_follows_mouse);

        let text = toml::to_string(&AppConfig::default()).expect("serialize default");
        assert!(!text.contains("focus_follows_mouse"), "{text}");

        let cfg = AppConfig {
            focus_follows_mouse: true,
            ..AppConfig::default()
        };
        let text = toml::to_string(&cfg).expect("serialize focus_follows_mouse");
        assert!(text.contains("focus_follows_mouse = true"), "{text}");
        let back: AppConfig = toml::from_str(&text).expect("parse focus_follows_mouse");
        assert!(back.focus_follows_mouse);
    }

    #[test]
    fn close_confirm_defaults_to_active_work_and_round_trips() {
        let old: AppConfig = toml::from_str(
            "font_family = \"JetBrains Mono\"\nfont_size = 14.0\ntheme = \"orbit-dark\"\n",
        )
        .expect("old config without close_confirm");
        assert_eq!(old.close_confirm, CloseConfirmMode::ActiveWork);
        let text = toml::to_string(&AppConfig::default()).expect("serialize default");
        assert!(!text.contains("close_confirm"), "{text}");
        for mode in [CloseConfirmMode::MultipleTabs, CloseConfirmMode::Never] {
            let text = toml::to_string(&AppConfig {
                close_confirm: mode,
                ..AppConfig::default()
            })
            .expect("serialize close_confirm");
            assert!(text.contains("close_confirm"), "{text}");
            let back: AppConfig = toml::from_str(&text).expect("parse close_confirm");
            assert_eq!(back.close_confirm, mode);
        }
    }

    #[test]
    fn activity_recording_is_on_by_default_and_can_be_turned_off() {
        assert!(toml::from_str::<AppConfig>("").unwrap().activity.enabled);
        let off: AppConfig = toml::from_str("[activity]\nenabled = false\n").unwrap();
        assert!(!off.activity.enabled);
        let text = toml::to_string(&off).unwrap();
        assert!(text.contains("[activity]\nenabled = false"), "{text}");
    }

    #[test]
    fn round_trips_app_config_toml_and_clamps_font_size() {
        let dir = temp_test_dir("config-roundtrip");
        let store = OrbitStorage::new(&dir);

        let cfg = AppConfig {
            pinned: Vec::new(),
            font_family: "Fira Code".to_string(),
            font_size: 16.0,
            theme: ThemeSelection::new("nordic-frost"),
            default_shell: Some("/bin/zsh".to_string()),
            vaults: vec![PathBuf::from("/notes/main"), PathBuf::from("/notes/work")],
            notes_template: Some(PathBuf::from("/notes/main/Templates/Nota.md")),
            background: BackgroundImageConfig {
                path: Some(PathBuf::from("/wallpapers/nebula.png")),
                mode: crate::BackgroundFitMode::Contain,
                opacity: 0.85,
                overlay: 0.65,
                blur: 4.0,
                scope: crate::BackgroundScope::Window,
            },
            remote: RemoteConfig {
                relay_url: " https://relay.example.com/ ".to_string(),
                desktop_name: Some(" Orbit Desktop ".to_string()),
            },
            language: crate::UiLanguage::English,
            accent: Some(" TEAL ".to_string()),
            block_density: BlockDensity::Compact,
            always_show_block_actions: true,
            sticky_command_header: true,
            output_cards: true,
            composer_vim: false,
            command_corrections: false,
            window_opacity: 1.0,
            prompt_chips: false,
            hide_secrets_on_screen: false,
            inherit_cwd_new_tab: true,
            inherit_cwd_split: true,
            notify_long_commands: true,
            kitty_keyboard: false,
            prompt_suggestions: false,
            prompt_natural_language: false,
            notify_agent_events: true,
            away_summary: true,
            notify_pr_checks: true,
            terminal_bell: TerminalBell::Off,
            global_hotkey: true,
            url_scheme: false,
            close_confirm: CloseConfirmMode::MultipleTabs,
            keep_awake: KeepAwakeMode::Always,
            cursor_style: TerminalCursorStyle::Beam,
            cursor_blink: true,
            font_ligatures: false,
            paste_confirm: PasteConfirmMode::Always,
            focus_follows_mouse: true,
            orchestrator_provider: Some("codex".to_string()),
            orchestrator_mode: OrchestratorMode::Manual,
            orchestrator_manual_profile: Some(ManualProfile::default_for(AgentKind::Codex)),
            ssh_hosts: Vec::new(),
            ssh_auto_blocks: true,
            voice_dictation_command: Some("  whisper-dictate --lang pt  ".to_string()),
            restore_scrollback: true,
            custom_agents: Vec::new(),
            request_undo: true,
            activity: Default::default(),
            worktree_setup: Default::default(),
            orchestrator_advisor: Some(AdvisorSettings {
                max_calls: 7,
                ..AdvisorSettings::default_for(AgentKind::Codex)
            }),
            keybindings: Default::default(),
            vertical_tabs: true,
            agent_flow_panel: true,
            git_collapse_generated: false,
            claude_defaults: crate::agent_options::ClaudeDefaults {
                skip_permissions: true,
                model: Some("sonnet".into()),
                advisor: Some("opus".into()),
            },
            autonomy: crate::autonomy::AutonomyConfig {
                level: crate::autonomy::AutonomyLevel::SafeReadOnly,
                rules: crate::autonomy::AutonomyRules {
                    deny_command_prefixes: vec!["rm".into()],
                    ..Default::default()
                },
                allow_web_fetch_in_safe_mode: true,
                allow_tests_in_safe_mode: true,
            },
            usage: crate::agent_costs::UsageSettings {
                spend_alert_usd: Some(7.5),
                billing: crate::agent_costs::BillingPreference::Api,
                read_status_line: false,
                follow_agent: false,
                context_warn_pct: 45,
            },
            environment: Default::default(),
            look: Default::default(),
            panels: PanelVisibility {
                docker: true,
                ..PanelVisibility::ESSENTIAL
            },
            lsp_trusted_folders: vec![PathBuf::from("/home/caio/orbit")],
            api_access: ApiAccess::Full,
        };
        store.save_config(&cfg).expect("save config.toml");
        assert!(store.config_path().is_file());

        let loaded = store.load_config();
        assert_eq!(loaded, cfg.clone().sanitized());
        assert_eq!(loaded.remote.relay_url, "https://relay.example.com");
        assert_eq!(loaded.remote.desktop_name.as_deref(), Some("Orbit Desktop"));
        assert_eq!(loaded.accent.as_deref(), Some("teal"));
        assert_eq!(loaded.block_density, BlockDensity::Compact);
        assert!(loaded.always_show_block_actions);
        assert!(loaded.vertical_tabs);
        assert!(loaded.agent_flow_panel);
        assert!(loaded.panels.docker && !loaded.panels.notes && !loaded.panels.azure_devops);
        assert_eq!(loaded.orchestrator_provider.as_deref(), Some("codex"));
        assert_eq!(loaded.orchestrator_mode, OrchestratorMode::Manual);
        assert_eq!(
            loaded.orchestrator_manual_profile,
            Some(ManualProfile::default_for(AgentKind::Codex))
        );
        assert_eq!(loaded.orchestrator_advisor.as_ref().unwrap().max_calls, 7);
        assert_eq!(
            loaded.voice_dictation_command.as_deref(),
            Some("whisper-dictate --lang pt")
        );

        // Verify clamping and sanitization of extreme/empty/NaN values
        let extreme_low = AppConfig {
            pinned: Vec::new(),
            font_family: "   ".to_string(),
            font_size: 4.0,
            theme: ThemeSelection::new("   "),
            default_shell: Some("   ".to_string()),
            vaults: vec![
                PathBuf::from("   "),
                PathBuf::from(" /vault/a "),
                PathBuf::from("/vault/a"),
            ],
            notes_template: None,
            background: BackgroundImageConfig {
                path: Some(PathBuf::from("   ")),
                opacity: -0.5,
                overlay: 9.0,
                blur: 99.0,
                ..BackgroundImageConfig::default()
            },
            remote: RemoteConfig {
                relay_url: "   ".to_string(),
                desktop_name: Some("  ".to_string()),
            },
            language: crate::UiLanguage::default(),
            accent: Some("not-a-color".to_string()),
            block_density: BlockDensity::default(),
            always_show_block_actions: false,
            sticky_command_header: true,
            output_cards: true,
            composer_vim: false,
            command_corrections: false,
            window_opacity: 1.0,
            prompt_chips: false,
            hide_secrets_on_screen: false,
            inherit_cwd_new_tab: true,
            inherit_cwd_split: true,
            notify_long_commands: true,
            kitty_keyboard: true,
            prompt_suggestions: false,
            prompt_natural_language: false,
            notify_agent_events: true,
            away_summary: true,
            notify_pr_checks: true,
            terminal_bell: TerminalBell::Off,
            global_hotkey: true,
            url_scheme: false,
            close_confirm: CloseConfirmMode::Never,
            keep_awake: KeepAwakeMode::OnAc,
            cursor_style: TerminalCursorStyle::default(),
            cursor_blink: false,
            font_ligatures: false,
            paste_confirm: PasteConfirmMode::Never,
            focus_follows_mouse: false,
            orchestrator_provider: Some("  ".to_string()),
            orchestrator_mode: OrchestratorMode::Auto,
            orchestrator_manual_profile: None,
            ssh_hosts: Vec::new(),
            ssh_auto_blocks: false,
            voice_dictation_command: Some("  \r\n\t ".to_string()),
            restore_scrollback: true,
            custom_agents: Vec::new(),
            request_undo: true,
            activity: Default::default(),
            worktree_setup: Default::default(),
            orchestrator_advisor: Some(AdvisorSettings {
                max_calls: 0,
                ..AdvisorSettings::default_for(AgentKind::Claude)
            }),
            keybindings: Default::default(),
            vertical_tabs: false,
            agent_flow_panel: false,
            git_collapse_generated: true,
            claude_defaults: Default::default(),
            autonomy: Default::default(),
            usage: Default::default(),
            environment: Default::default(),
            look: Default::default(),
            panels: PanelVisibility::default(),
            lsp_trusted_folders: Vec::new(),
            api_access: ApiAccess::default(),
        }
        .sanitized();
        assert_eq!(
            extreme_low.orchestrator_advisor.as_ref().unwrap().max_calls,
            1
        );
        assert_eq!(extreme_low.orchestrator_provider, None);
        assert_eq!(extreme_low.accent, None);
        assert_eq!(
            AppConfig {
                accent: Some("#ABCDEF".to_string()),
                ..AppConfig::default()
            }
            .sanitized()
            .accent
            .as_deref(),
            Some("#abcdef")
        );
        assert_eq!(extreme_low.font_family, DEFAULT_FONT_FAMILY);
        assert_eq!(extreme_low.font_size, MIN_FONT_SIZE);
        assert_eq!(extreme_low.theme, ThemeSelection::dark());
        assert_eq!(extreme_low.default_shell, None);
        assert_eq!(extreme_low.vaults, vec![PathBuf::from("/vault/a")]);
        assert_eq!(extreme_low.background.path, None);
        assert_eq!(extreme_low.background.opacity, 0.0);
        assert_eq!(extreme_low.background.overlay, 1.0);
        assert_eq!(extreme_low.background.blur, crate::MAX_BACKGROUND_BLUR);
        assert_eq!(extreme_low.remote.relay_url, "");
        assert_eq!(extreme_low.remote.desktop_name, None);

        let extreme_high = AppConfig {
            font_size: 99.0,
            ..AppConfig::default()
        }
        .sanitized();
        assert_eq!(extreme_high.font_size, MAX_FONT_SIZE);

        let nan_cfg = AppConfig {
            font_size: f32::NAN,
            ..AppConfig::default()
        }
        .sanitized();
        assert_eq!(nan_cfg.font_size, DEFAULT_FONT_SIZE);

        // Saving out-of-range font_size writes clamped value
        store
            .save_config(&AppConfig {
                font_size: 42.0,
                ..AppConfig::default()
            })
            .expect("save clamped config");
        assert_eq!(store.load_config().font_size, MAX_FONT_SIZE);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remote_file_round_trips_with_owner_only_permissions() {
        let dir = temp_test_dir("remote-file");
        let store = OrbitStorage::new(&dir);
        let value = serde_json::json!({"identity": "private", "devices": []});
        store.save_remote(&value).expect("save remote file");
        assert_eq!(
            store.load_remote::<serde_json::Value>().unwrap(),
            Some(value)
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(store.remote_path())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrates_legacy_config_toml_without_background_section() {
        let dir = temp_test_dir("config-legacy-bg");
        let store = OrbitStorage::new(&dir);
        fs::create_dir_all(&dir).expect("create test dir");
        fs::write(
            store.config_path(),
            r#"
font_family = "Cascadia Mono"
font_size = 14.5
theme = "dark"
"#,
        )
        .expect("write legacy config");

        let loaded = store.load_config();
        assert_eq!(loaded.font_family, "Cascadia Mono");
        assert_eq!(loaded.font_size, 14.5);
        assert_eq!(loaded.background, BackgroundImageConfig::default());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_loads_and_prunes_session_scrollbacks() {
        let dir = temp_test_dir("scrollback");
        let store = OrbitStorage::new(&dir);
        let a = uuid::Uuid::new_v4();
        let b = uuid::Uuid::new_v4();
        assert!(store.load_scrollback(a).is_none());

        store
            .save_scrollbacks(
                &[(a, "linha a\r\n".into()), (b, "linha b\r\n".into())],
                &[a, b],
            )
            .expect("save");
        assert_eq!(store.load_scrollback(a).as_deref(), Some("linha a\r\n"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(store.scrollback_dir().join(format!("{a}.ansi")))
                .expect("meta")
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0);
        }

        store
            .save_scrollbacks(&[(b, "nova b\r\n".into())], &[b])
            .expect("save");
        assert!(store.load_scrollback(a).is_none());
        assert_eq!(store.load_scrollback(b).as_deref(), Some("nova b\r\n"));

        store.clear_scrollbacks().expect("clear");
        assert!(store.load_scrollback(b).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn caps_scrollback_at_a_line_start() {
        let text = "primeira\r\nsegunda\r\nterceira\r\n";
        assert_eq!(cap_scrollback(text, 100), text);
        assert_eq!(cap_scrollback(text, 12), "terceira\r\n");
        assert_eq!(cap_scrollback("ãããã", 3), "ã");
    }

    #[test]
    fn round_trips_persisted_state_json_with_workspaces_tabs_splits_and_blocks() {
        let dir = temp_test_dir("state-roundtrip");
        let store = OrbitStorage::new(&dir);

        let ws1_id = Uuid::new_v4();
        let ws2_id = Uuid::new_v4();
        let s1_id = Uuid::new_v4();
        let s2_id = Uuid::new_v4();
        let s3_id = Uuid::new_v4();
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();

        let mut block_ok = CommandBlock::new_at("cargo test", t0);
        block_ok.cwd = Some("/home/dev/orbit".to_string());
        block_ok.output = "test result: ok. 42 passed".to_string();
        block_ok.finish_at_with_duration(Some(0), t0 + Duration::milliseconds(850), Some(850_000));

        let mut block_err = CommandBlock::new_at("false", t0 + Duration::seconds(5));
        block_err.finish_at(Some(1), t0 + Duration::seconds(6));

        let running_block = CommandBlock::new_at("sleep 99", t0 + Duration::seconds(10));
        let persisted_blocks =
            persist_blocks(&[block_ok.clone(), block_err.clone(), running_block]);
        assert_eq!(persisted_blocks.len(), 2, "running blocks must be skipped");

        let state = PersistedState {
            version: STATE_SCHEMA_VERSION,
            active_workspace_id: Some(ws2_id),
            explorer_open: false,
            notes_open: false,
            news_seen: 1,
            side_widths: SidePanelWidths {
                left: Some(312),
                ..SidePanelWidths::default()
            },
            workspaces: vec![
                PersistedWorkspace {
                    id: ws1_id,
                    name: "Orbit".to_string(),
                    root_path: PathBuf::from("/home/dev/orbit"),
                    active_tab_index: Some(0),
                    tabs: vec![PersistedTab {
                        kind: PersistedTabKind::Terminal,
                        title: "bash: orbit".to_string(),
                        active_session_index: 1,
                        layout: Some(PersistedPaneNode::Split {
                            axis: PersistedSplitAxis::Vertical,
                            ratio_milli: 550,
                            a: Box::new(PersistedPaneNode::Pane { session_index: 0 }),
                            b: Box::new(PersistedPaneNode::Pane { session_index: 1 }),
                        }),
                        sessions: vec![
                            PersistedSession {
                                id: s1_id,
                                title: "Shell 1".to_string(),
                                kind: SessionKind::Shell,
                                agent_kind: None,
                                agent_options: Default::default(),
                                custom_agent: None,
                                conversation: None,
                                cwd: PathBuf::from("/home/dev/orbit"),
                                display_mode: DisplayMode::Blocks,
                                blocks: persisted_blocks,
                            },
                            PersistedSession {
                                id: s2_id,
                                title: "claude".to_string(),
                                kind: SessionKind::Agent,
                                agent_kind: Some(AgentKind::Claude),
                                agent_options: Default::default(),
                                custom_agent: None,
                                conversation: None,
                                cwd: PathBuf::from("/home/dev/orbit"),
                                display_mode: DisplayMode::Raw,
                                blocks: Vec::new(),
                            },
                        ],
                        file_path: None,
                        custom_title: None,
                    }],
                    project_links: vec![ProjectLink::new(
                        "Repo",
                        "https://github.com/cpracideli/orbit",
                    )],
                    azure_devops: AzureDevOpsConfig {
                        org: "andritz".to_string(),
                        project: "platform".to_string(),
                    },
                    last_opened_at: None,
                    linked_vaults: Vec::new(),
                    local_vault_links: Vec::new(),
                    approved_vault_links: Vec::new(),
                    vault_choices: Default::default(),
                    env_profile: None,
                    icon: None,
                    hidden: false,
                },
                PersistedWorkspace {
                    id: ws2_id,
                    name: "Docs".to_string(),
                    root_path: PathBuf::from("/home/dev/docs"),
                    active_tab_index: Some(0),
                    tabs: vec![PersistedTab {
                        kind: PersistedTabKind::Terminal,
                        title: "Shell 2".to_string(),
                        active_session_index: 0,
                        layout: Some(PersistedPaneNode::Pane { session_index: 0 }),
                        sessions: vec![PersistedSession {
                            id: s3_id,
                            title: "Shell 2".to_string(),
                            kind: SessionKind::Shell,
                            agent_kind: None,
                            agent_options: Default::default(),
                            custom_agent: None,
                            conversation: None,
                            cwd: PathBuf::from("/home/dev/docs"),
                            display_mode: DisplayMode::Raw,
                            blocks: Vec::new(),
                        }],
                        file_path: None,
                        custom_title: None,
                    }],
                    project_links: Vec::new(),
                    azure_devops: AzureDevOpsConfig::default(),
                    last_opened_at: None,
                    linked_vaults: Vec::new(),
                    local_vault_links: Vec::new(),
                    approved_vault_links: Vec::new(),
                    vault_choices: Default::default(),
                    env_profile: None,
                    icon: None,
                    hidden: false,
                },
            ],
        };

        store.save_state(&state).expect("save state.json");
        assert!(store.state_path().is_file());

        let loaded = store.load_state().expect("load state.json");
        assert_eq!(loaded, state);

        // Verify block restoration clears previous PTY grid line anchors
        let restored_block = loaded.workspaces[0].tabs[0].sessions[0].blocks[0].to_command_block();
        assert_eq!(restored_block.command, "cargo test");
        assert_eq!(restored_block.output, "test result: ok. 42 passed");
        assert_eq!(restored_block.exit_code, Some(0));
        assert_eq!(restored_block.status, BlockStatus::Succeeded);
        assert_eq!(restored_block.duration_us, Some(850_000));
        assert_eq!(restored_block.output_start_line, None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn system_theme_persists_across_reload() {
        let dir = temp_test_dir("system-theme");
        let store = OrbitStorage::new(&dir);
        let config = AppConfig {
            theme: ThemeSelection::system(),
            ..AppConfig::default()
        };
        store.save_config(&config).unwrap();
        assert!(store.load_config().theme.is_system());
    }

    #[test]
    fn falls_back_gracefully_for_missing_or_corrupted_files() {
        let dir = temp_test_dir("corrupt-fallback");
        let store = OrbitStorage::new(&dir);

        // Missing directory & files -> defaults / None without panicking
        assert_eq!(store.load_config(), AppConfig::default());
        assert_eq!(store.load_state(), None);

        // Write corrupt TOML and JSON
        fs::create_dir_all(&dir).expect("create temp dir");
        fs::write(store.config_path(), "font_size = [not valid toml {{{{").unwrap();
        fs::write(store.state_path(), "{broken json!!!").unwrap();

        assert_eq!(store.load_config(), AppConfig::default());
        assert_eq!(store.load_state(), None);

        // Partial valid TOML with legacy "light" theme value keeps backward compatibility
        fs::write(store.config_path(), "theme = \"light\"\n").unwrap();
        let partial = store.load_config();
        assert_eq!(partial.theme, ThemeSelection::light());
        assert_eq!(partial.font_family, DEFAULT_FONT_FAMILY);
        assert_eq!(partial.font_size, DEFAULT_FONT_SIZE);
        assert_eq!(partial.default_shell, None);

        // Legacy "dark" value maps to orbit-dark
        fs::write(store.config_path(), "theme = \"dark\"\n").unwrap();
        assert_eq!(store.load_config().theme, ThemeSelection::dark());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn truncates_block_history_count_and_multibyte_output_safely() {
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let mut raw_blocks = Vec::new();
        for i in 0..75usize {
            let mut b = CommandBlock::new_at(format!("cmd-{i}"), t0 + Duration::seconds(i as i64));
            b.output = if i == 74 {
                // Multi-byte UTF-8 string exceeding 32 KiB
                "ação-✓-".repeat(6_000)
            } else {
                format!("out-{i}")
            };
            b.finish_at(Some(0), t0 + Duration::seconds(i as i64 + 1));
            raw_blocks.push(b);
        }

        let persisted = persist_blocks(&raw_blocks);
        assert_eq!(persisted.len(), MAX_PERSISTED_BLOCKS_PER_SESSION);
        // Must keep the 50 most recent blocks (indices 25..75)
        assert_eq!(persisted.first().unwrap().command, "cmd-25");
        assert_eq!(persisted.last().unwrap().command, "cmd-74");

        let last_out = &persisted.last().unwrap().output;
        assert!(last_out.len() <= MAX_PERSISTED_BLOCK_OUTPUT_BYTES);
        assert!(last_out.ends_with(TRUNCATED_MARKER));
    }

    #[test]
    fn resolves_existing_directory_with_fallback_and_cleans_up_atomic_temps() {
        let dir = temp_test_dir("dir-and-atomic");
        fs::create_dir_all(&dir).expect("create test dir");

        let fallback = dir.clone();
        assert_eq!(resolve_existing_dir(&dir, &fallback), dir);
        let missing = dir.join("does-not-exist-subdir");
        assert_eq!(resolve_existing_dir(&missing, &fallback), fallback);

        // Repeated atomic saves must replace cleanly without leaving .tmp files behind
        let store = OrbitStorage::new(&dir);
        for size in [12.0_f32, 14.0, 16.5] {
            store
                .save_config(&AppConfig {
                    font_size: size,
                    ..AppConfig::default()
                })
                .expect("atomic save config");
        }
        assert_eq!(store.load_config().font_size, 16.5);

        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "expected no leftover .tmp files");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitizes_persisted_state_with_empty_workspaces_and_preserves_schema_version() {
        let dir = temp_test_dir("state-sanitize");
        let store = OrbitStorage::new(&dir);

        let empty_state = PersistedState {
            version: 0,
            active_workspace_id: Some(Uuid::new_v4()),
            workspaces: Vec::new(),
            explorer_open: false,
            notes_open: false,
            news_seen: 1,
            side_widths: SidePanelWidths {
                left: Some(312),
                ..SidePanelWidths::default()
            },
        };
        store.save_state(&empty_state).expect("save empty state");

        let loaded = store.load_state().expect("load sanitized state");
        assert_eq!(loaded.version, STATE_SCHEMA_VERSION);
        assert!(loaded.workspaces.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hidden_projects_are_saved_and_the_active_one_is_never_hidden() {
        let project = |hidden| PersistedWorkspace {
            hidden,
            ..PersistedWorkspace::default()
        };
        let state = PersistedState {
            workspaces: vec![project(true), project(false), project(true)],
            ..PersistedState::default()
        };
        let hidden = |s: &PersistedState| s.workspaces.iter().map(|w| w.hidden).collect::<Vec<_>>();

        // No saved project on screen: the first one in sight.
        let loaded = state.clone().sanitized();
        assert_eq!(loaded.active_workspace_id, Some(state.workspaces[1].id));
        assert_eq!(hidden(&loaded), [true, false, true]);

        let json = serde_json::to_string(&loaded).unwrap();
        assert_eq!(json.matches("\"hidden\"").count(), 2);
        assert_eq!(
            serde_json::from_str::<PersistedState>(&json).unwrap(),
            loaded
        );

        let mut on_screen = state.clone();
        on_screen.active_workspace_id = Some(state.workspaces[2].id);
        let loaded = on_screen.sanitized();
        assert_eq!(loaded.active_workspace_id, Some(state.workspaces[2].id));
        assert_eq!(hidden(&loaded), [true, false, false]);

        // Every project hidden: one has to come back.
        let mut all = state;
        all.workspaces[1].hidden = true;
        assert_eq!(hidden(&all.sanitized()), [false, true, true]);
    }

    #[test]
    fn round_trips_mixed_terminal_and_file_tabs_and_loads_legacy_state_json() {
        let dir = temp_test_dir("mixed-file-tabs");
        let store = OrbitStorage::new(&dir);

        let ws_id = Uuid::new_v4();
        let sess_id = Uuid::new_v4();
        let state = PersistedState {
            version: STATE_SCHEMA_VERSION,
            active_workspace_id: Some(ws_id),
            explorer_open: true,
            notes_open: true,
            news_seen: 1,
            side_widths: SidePanelWidths {
                left: Some(312),
                ..SidePanelWidths::default()
            },
            workspaces: vec![PersistedWorkspace {
                id: ws_id,
                name: "Orbit".to_string(),
                root_path: PathBuf::from("/home/dev/orbit"),
                active_tab_index: Some(1),
                tabs: vec![
                    PersistedTab {
                        kind: PersistedTabKind::Terminal,
                        title: "Shell 1".to_string(),
                        active_session_index: 0,
                        layout: Some(PersistedPaneNode::Pane { session_index: 0 }),
                        sessions: vec![PersistedSession {
                            id: sess_id,
                            title: "Shell 1".to_string(),
                            kind: SessionKind::Shell,
                            agent_kind: None,
                            agent_options: Default::default(),
                            custom_agent: None,
                            conversation: None,
                            cwd: PathBuf::from("/home/dev/orbit"),
                            display_mode: DisplayMode::Blocks,
                            blocks: Vec::new(),
                        }],
                        file_path: None,
                        custom_title: None,
                    },
                    PersistedTab {
                        kind: PersistedTabKind::File,
                        title: "Cargo.toml".to_string(),
                        active_session_index: 0,
                        layout: None,
                        sessions: Vec::new(),
                        file_path: Some(PathBuf::from("/home/dev/orbit/Cargo.toml")),
                        custom_title: None,
                    },
                    // Invalid file tab without path must be dropped during sanitization
                    PersistedTab {
                        kind: PersistedTabKind::File,
                        title: "Broken".to_string(),
                        active_session_index: 0,
                        layout: None,
                        sessions: Vec::new(),
                        file_path: None,
                        custom_title: None,
                    },
                ],
                project_links: Vec::new(),
                azure_devops: AzureDevOpsConfig::default(),
                last_opened_at: None,
                linked_vaults: Vec::new(),
                local_vault_links: Vec::new(),
                approved_vault_links: Vec::new(),
                vault_choices: Default::default(),
                env_profile: None,
                icon: None,
                hidden: false,
            }],
        };

        store.save_state(&state).expect("save mixed state");
        let loaded = store.load_state().expect("load mixed state");
        assert_eq!(loaded.workspaces.len(), 1);
        let tabs = &loaded.workspaces[0].tabs;
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].kind, PersistedTabKind::Terminal);
        assert_eq!(tabs[1].kind, PersistedTabKind::File);
        assert_eq!(
            tabs[1].file_path,
            Some(PathBuf::from("/home/dev/orbit/Cargo.toml"))
        );
        assert_eq!(loaded.workspaces[0].active_tab_index, Some(1));

        // Legacy v0.2.0 state JSON without `kind` or `file_path` loads as Terminal tab
        let legacy_json = format!(
            r#"{{
                "version": 1,
                "active_workspace_id": "{ws_id}",
                "workspaces": [{{
                    "id": "{ws_id}",
                    "name": "Legacy",
                    "root_path": "/tmp",
                    "active_tab_index": 0,
                    "tabs": [{{
                        "title": "Shell 1",
                        "active_session_index": 0,
                        "sessions": [{{
                            "id": "{sess_id}",
                            "title": "Shell 1",
                            "kind": "Shell",
                            "cwd": "/tmp"
                        }}]
                    }}]
                }}]
            }}"#
        );
        fs::write(store.state_path(), legacy_json).expect("write legacy json");
        let legacy_loaded = store.load_state().expect("load legacy state");
        assert_eq!(
            legacy_loaded.workspaces[0].tabs[0].kind,
            PersistedTabKind::Terminal
        );
        assert_eq!(legacy_loaded.workspaces[0].tabs[0].file_path, None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn persisted_workspace_linked_vaults_round_trip_and_default() {
        let legacy = r#"{"id":"00000000-0000-0000-0000-000000000001","name":"Orbit","root_path":"/o","active_tab_index":null,"tabs":[]}"#;
        let ws: PersistedWorkspace = serde_json::from_str(legacy).unwrap();
        assert!(ws.linked_vaults.is_empty());
        assert!(ws.local_vault_links.is_empty());
        assert!(ws.approved_vault_links.is_empty());
        assert!(ws.vault_choices.is_empty());
        let empty_json = serde_json::to_string(&ws).unwrap();
        assert!(!empty_json.contains("linked_vaults"));
        assert!(!empty_json.contains("local_vault_links"));
        assert!(!empty_json.contains("approved_vault_links"));
        assert!(!empty_json.contains("vault_choices"));

        let mut ws = ws;
        ws.linked_vaults = vec![PathBuf::from("/notes/Vault")];
        let link = VaultLink {
            vault: crate::VaultName::new("Work").unwrap(),
            target: crate::VaultTarget::Folder(crate::VaultRelPath::new("Projects/Orbit").unwrap()),
        };
        ws.local_vault_links = vec![link.clone()];
        ws.approved_vault_links = vec![VaultApproval::new(Path::new("/o"), link.clone())];
        ws.vault_choices
            .insert("Work".to_string(), PathBuf::from("/notes/Work"));
        let json = serde_json::to_string(&ws).unwrap();
        let back: PersistedWorkspace = serde_json::from_str(&json).unwrap();
        assert_eq!(back.linked_vaults, vec![PathBuf::from("/notes/Vault")]);
        assert_eq!(back.local_vault_links, vec![link]);
        assert_eq!(back.approved_vault_links.len(), 1);
        assert_eq!(
            back.vault_choices.get("Work"),
            Some(&PathBuf::from("/notes/Work"))
        );
        assert_eq!(back.sanitized().linked_vaults.len(), 1);
    }
}
