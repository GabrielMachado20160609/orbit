mod ssh_settings;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration as StdDuration;
use std::time::Instant;

mod bell;
mod closed_tabs;
mod detached;
mod env_settings;
mod first_run;
mod floating;
mod launch_configs;
mod prompt_chips;
mod suggestions;
mod vertical_tabs;

use chrono::{DateTime, Utc};
use iced::event::{self, Event};
use iced::futures::channel::mpsc;
use iced::futures::{SinkExt, Stream, StreamExt};
use iced::keyboard::key::Named;
use iced::keyboard::{self, Key};
use iced::widget::text::{LineHeight, Wrapping};
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, markdown, mouse_area, pane_grid,
    pick_list, row, scrollable, stack, text, text_editor, text_input, toggler, tooltip,
    vertical_rule, vertical_space, Column, Space,
};
use iced::{
    alignment, window, Alignment, Color, Element, Length, Padding, Pixels, Size, Subscription,
    Task, Theme,
};
use orbit_core::agent_resume::{self, LaunchMode};
use orbit_core::agent_trace::{ClaudeTraceReader, StepKind, TraceStep, TraceTurn};
use orbit_core::agent_usage::{self, ClaudeUsageReader, SessionUsage};
use orbit_core::agent_worktree::{self, IsolatedStart};
use orbit_core::codex_usage::{self, CodexUsageReader};
use orbit_core::command_history;
use orbit_core::lsp::{LspDiagnostic, LspLanguage, LspManager, LspSeverity};
use orbit_core::orchestrator_advisor::{AdvisorSettings, Role, Usage};
use orbit_core::{
    build_ai_vault_context, decode_orbit_note_url, delete_user_theme, detect_agents,
    detect_git_remote_in_dir, duplicate_theme, export_theme, import_themes_from_path,
    import_themes_from_str, normalize_theme_id, orchestrator_providers, persist_blocks,
    rename_user_theme, resolve_active_provider, resolve_existing_dir, save_as_new_theme,
    save_user_theme, suggested_github_links, ActiveCredentialPrompt, AgentKind, AgentStateMachine,
    AgentStatus, AppConfig, BackgroundScope, BlockDensity, BlockId, CommandBlock, DetectedAgent,
    DisplayMode, GitRemoteInfo, HexColor, KeepAwakeMode, LinkDetector, LinkTarget, ManualEntry,
    ManualProfile, ModelChoice, OrbitStorage, OrchestratorMode, ParsedPathLink, PasteConfirmMode,
    PersistedSession, PersistedState, PersistedTab, PersistedTabKind, PersistedWorkspace,
    ProjectLink, RemoteAgentStatus, RemoteMessage, ResolvedTheme, Session, SessionId, SessionKind,
    TaskTier, TerminalCursorStyle, ThemeCatalog, ThemeExportFormat, ThemeSelection, ThemeWatcher,
    VaultTreeKind, Workspace, WorkspaceId, WorkspaceLinkContext, DEFAULT_THEME_ID, MAX_FONT_SIZE,
    MIN_FONT_SIZE, ORBIT_NOTE_SCHEME, STATE_SCHEMA_VERSION, SUPPORTED_BACKGROUND_EXTENSIONS,
};
use orbit_pty::{LocalPtySession, Osc133Event, PtyEvent, PtyWaker, ShellConfig};
use orbit_term::{encode_paste, GridSize, TermEvent};

use crate::agent_flow;
use crate::agent_inbox;
use crate::agent_options;
use crate::agent_voice;
use crate::agents_settings;
use crate::background::{
    build_theme_from_image_async, decode_background_image_async, BackgroundImageMessage,
    BackgroundImageState,
};
use crate::block_ai::{self, BlockAi};
use crate::block_filter;
use crate::browser::{BrowserRoute, BrowserState, NativeBrowser, WEBVIEW2_MISSING_NOTICE};
use crate::close_guard::{self, CloseChoice};
use crate::command_correction;
use crate::composer::{self, ComposerState};
use crate::composer_vim::{self, VimMode};
use crate::density::DensityMetrics;
use crate::docker_panel::{self, DockerPanel};
use crate::drop_paths;
use crate::editor::{
    editor_content_height, extract_path_link_at_col, pick_open_file, resolve_path_link,
    scan_workspace_files, syntax_theme_for_tokens, EditorDocument, FileFinder, LineNumberGutter,
    WorkspaceFileEntry,
};
use crate::explorer::{FileExplorer, GitFileStatus, InlineActionOutcome};
use crate::external_editor::{self, ExternalEditor};
use crate::git_blame;
use crate::git_panel::{self, GitPanel};
use crate::git_view;
use crate::global_search;
use crate::history_search;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::link_peek;
use crate::links::{
    file_in_workspace, file_uri_path, is_blocked_link_scheme, normalize_web_url, open_url,
    open_url_after_confirmation, suspicious_hyperlink, suspicious_link, SuspiciousLink,
};
use crate::note_cells;
use crate::notes_panel::NotesPanel;
use crate::orchestrator_ui::{
    state_color, GraphCanvas, OrchestratorState, Phase, ProviderPick, RunnerConfig,
};
use crate::palette::{
    mention_for_path, BrowseSection, Command, CommandPalette, FileAction, FileActionTarget,
    PaletteGroup,
};
use crate::paste_guard::{self, PasteChoice, PendingPaste};
use crate::pdf_viewer::{self, PdfViewer};
use crate::process_panel::{self, EndAction, ProcessPanel, ProcessSort};
use crate::remote::{RemoteMsg, RemoteState, WorkerEvent};
use crate::settings_ui;
use crate::shortcuts::{match_shortcut, AppShortcut};
use crate::snippet_runner;
use crate::tab_switcher::{MruOrder, TabSwitcher};
use crate::tabs::{resolve_tab_title, FileId, TabId, TabManager, TerminalTab, ToolTabKind};
use crate::terminal::{
    bracketed_paste_submit, build_fix_prompt, cell_metrics_for_font_size, BlockAction,
    QuickSelectStep, TerminalAppearance, TerminalEvent, TerminalSession, TerminalWidget,
    FONT_PRESETS, FONT_REGULAR,
};
use crate::theme::type_scale;
use crate::theme::{self, ThemeTokens};
use crate::theme_compare::ThemeCompare;
use crate::theme_editor::{
    ThemeEditorInlineAction, ThemeEditorMessage, ThemeEditorState, ThemeIoPanel,
};
use crate::trace_flow;
use crate::window_chrome::{self, ClickTracker, DragArm, PanelFrame, ResizeEdge, ResizeSession};
use orbit_core::SubtaskState;
use orbit_remote_client::DesktopEvent;

/// Top padding (px) inside the editor widget; the line-number gutter mirrors it.
const EDITOR_PADDING_TOP: f32 = 10.0;

/// How often changed shell screens are saved for the next launch.
const SCROLLBACK_SAVE_INTERVAL: StdDuration = StdDuration::from_secs(60);
/// Scrollback lines sent ahead of the screen when the phone opens a terminal.
const REMOTE_SNAPSHOT_HISTORY: usize = 500;

/// Sections of the settings modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsSection {
    #[default]
    Appearance,
    Terminal,
    Notes,
    Orchestrator,
    Shortcuts,
    Remote,
    Agents,
}

impl SettingsSection {
    /// Ícone da seção na lista lateral das configurações.
    fn icon(self) -> Icon {
        match self {
            Self::Appearance => Icon::Image,
            Self::Terminal => Icon::Terminal,
            Self::Agents => Icon::Agent,
            Self::Notes => Icon::FileText,
            Self::Orchestrator => Icon::GitFork,
            Self::Shortcuts => Icon::Zap,
            Self::Remote => Icon::Smartphone,
        }
    }

    const ALL: [SettingsSection; 7] = [
        SettingsSection::Appearance,
        SettingsSection::Terminal,
        SettingsSection::Agents,
        SettingsSection::Notes,
        SettingsSection::Orchestrator,
        SettingsSection::Shortcuts,
        SettingsSection::Remote,
    ];

    fn label(self) -> &'static str {
        match self {
            SettingsSection::Appearance => tr("Aparência"),
            SettingsSection::Terminal => "Terminal",
            SettingsSection::Notes => tr("Notas"),
            SettingsSection::Orchestrator => tr("Orquestrador"),
            SettingsSection::Shortcuts => tr("Atalhos"),
            SettingsSection::Remote => tr("Remoto"),
            SettingsSection::Agents => tr("Agentes"),
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            SettingsSection::Appearance => tr("Tudo aqui é aplicado na hora."),
            SettingsSection::Terminal => {
                tr("Shell padrão, cursor, conexões SSH e arquivos de configuração.")
            }
            SettingsSection::Notes => tr("Vaults Obsidian usados em notas e daily notes."),
            SettingsSection::Orchestrator => tr("Modelos do modo Advisor e limite de chamadas."),
            SettingsSection::Shortcuts => tr("Clique em Alterar e pressione a nova combinação."),
            SettingsSection::Remote => tr("Orbit Remoto: parear e controlar o celular."),
            SettingsSection::Agents => tr("CLIs de agente detectados e cadastrados por você."),
        }
    }
}

/// Opcoes que a busca das configuracoes encontra, na ordem em que aparecem nas paginas.
/// Rolagem do corpo das Configurações (o atalho para as variáveis de ambiente desce até elas).
const SETTINGS_BODY_SCROLL: &str = "orbit-settings-body";

const SETTINGS_INDEX: &[settings_ui::SettingEntry<SettingsSection>] = {
    use settings_ui::SettingEntry as E;
    use SettingsSection::{
        Agents as G, Appearance as A, Notes as N, Orchestrator as O, Remote as R, Shortcuts as S,
        Terminal as T,
    };
    &[
        E {
            section: S,
            label: "Atalhos de teclado",
            description: "Troque a combinação de cada atalho do Orbit.",
            keywords: "atalho atalhos teclado tecla combinacao keybinding keybindings ctrl",
        },
        E {
            section: A,
            label: "Tema",
            description: "Escuro, claro, do sistema ou outro tema instalado.",
            keywords:
                "theme cores modo escuro claro dark light personalizar editor importar exportar",
        },
        E {
            section: A,
            label: "Cor de destaque",
            description: "Foco, seleção, item ativo e ação primária.",
            keywords: "acento accent azul cor",
        },
        E {
            section: A,
            label: "Ligaduras",
            description: "Junta => != -> em um só desenho no terminal.",
            keywords: "ligadura ligaduras ligatures font fonte fira code cascadia jetbrains",
        },
        E {
            section: A,
            label: "Fonte do terminal",
            description: "Fonte monoespaçada do terminal e do editor.",
            keywords: "font fonte jetbrains mono tamanho",
        },
        E {
            section: A,
            label: "Densidade dos blocos",
            description: "Espaçamento vertical de blocos, árvore de arquivos e listas.",
            keywords: "compacto confortavel espacamento density",
        },
        E {
            section: A,
            label: "Ações dos blocos sempre visíveis",
            description: "Barra de ações no bloco mais recente sem passar o mouse.",
            keywords: "botoes blocos acoes",
        },
        E {
            section: A,
            label: "Opacidade da janela",
            description: "Deixa a área de trabalho aparecer atrás do Orbit.",
            keywords: "transparencia transparente transparency opacity janela window vidro",
        },
        E {
            section: A,
            label: "Imagem de fundo",
            description: "Imagem atrás do terminal, com opacidade.",
            keywords: "background wallpaper papel de parede opacidade",
        },
        E {
            section: A,
            label: "Barra de abas vertical",
            description: "Abas numa coluna à esquerda em vez da barra superior.",
            keywords: "abas tabs vertical lateral coluna esquerda",
        },
        E {
            section: A,
            label: "Idioma",
            description: "Idioma dos textos da interface.",
            keywords: "idioma language lingua portugues ingles english traducao",
        },
        E {
            section: T,
            label: "Shell padrão",
            description: "Usado em novas abas, splits e workspaces.",
            keywords: "shell bash zsh pwsh powershell cmd fish",
        },
        E {
            section: T,
            label: "Nova aba herda a pasta atual",
            description: "A aba nova abre na pasta da sessão ativa.",
            keywords: "pasta inicial diretorio cwd",
        },
        E {
            section: T,
            label: "Novo split herda a pasta atual",
            description: "O painel dividido abre na pasta do painel em foco.",
            keywords: "pasta inicial diretorio cwd divisao painel",
        },
        E {
            section: T,
            label: "Forma do cursor",
            description: "Bloco, barra ou sublinhado.",
            keywords: "cursor caret bloco barra sublinhado beam underline",
        },
        E {
            section: T,
            label: "Cursor piscando",
            description: "Pisca apenas no painel em foco.",
            keywords: "cursor piscar blink",
        },
        E {
            section: T,
            label: "Confirmar ao colar várias linhas",
            description: "Prévia antes de colar texto com quebras de linha ou controles.",
            keywords: "colar paste multilinha linhas bracketed seguranca confirmar clipboard",
        },
        E {
            section: T,
            label: "Modo Vim no compositor",
            description: "Modos normal e de inserção do Vim no compositor de prompt.",
            keywords: "vim vi modo normal inserir hjkl editor compositor prompt teclas",
        },
        E {
            section: T,
            label: "Sugerir correção de comando",
            description: "Escreve no prompt o programa mais parecido quando o comando não existe.",
            keywords: "correcao corrigir typo erro digitacao comando nao encontrado 127 did you mean",
        },
        E {
            section: T,
            label: "Cabeçalho fixo do bloco ao rolar",
            description: "Comando do bloco preso no topo ao rolar a saída.",
            keywords: "sticky cabecalho fixo rolagem scroll bloco comando",
        },
        E {
            section: T,
            label: "Notificar comandos longos",
            description: "Aviso do sistema quando um comando de 10 s ou mais termina.",
            keywords: "notificacao notificacoes alerta aviso",
        },
        E {
            section: T,
            label: "Protocolo de teclado Kitty",
            description: "Distingue Shift+Enter, Ctrl+I e Tab nos programas que pedem.",
            keywords: "teclado kitty csi u atalho shift enter neovim helix",
        },
        E {
            section: T,
            label: "Notificar agentes",
            description: "Aviso quando um agente passa a aguardar você ou é encerrado.",
            keywords: "notificacao notificacoes alerta aviso aguardando",
        },
        E {
            section: T,
            label: "Testar notificação",
            description: "Dispara uma notificação de exemplo.",
            keywords: "notificacao notificacoes",
        },
        E {
            section: T,
            label: "Abrir endereços orbit://",
            description: "Deixa Raycast, Alfred e lançadores abrirem pastas e abas no Orbit.",
            keywords: "url endereco link raycast alfred lancador deep link protocolo orbit://",
        },
        E {
            section: T,
            label: "Confirmar ao fechar",
            description: "Pergunta antes de fechar com agente ou comando rodando.",
            keywords: "fechar aba janela sair confirmar agente comando ativo encerrar",
        },
        E {
            section: T,
            label: "Manter o computador acordado",
            description: "Evita a suspensão enquanto um agente trabalha ou um comando longo roda.",
            keywords: "energia suspensao dormir sleep windows acordado",
        },
        E {
            section: T,
            label: "Diretório de configuração e temas",
            description: "config.toml, state.json e themes/*.toml.",
            keywords: "pasta arquivos config toml",
        },
        E {
            section: N,
            label: "Vaults de notas (Obsidian)",
            description: "Pastas com arquivos .md para notas do projeto e daily notes.",
            keywords: "obsidian vault notas markdown daily",
        },
        E {
            section: R,
            label: "Acesso remoto",
            description: "Liga o Orbit Remoto pelo relay.",
            keywords: "remoto celular mobile relay",
        },
        E {
            section: R,
            label: "Parear dispositivo",
            description: "Código QR para parear o celular.",
            keywords: "qr celular parear pareamento",
        },
        E {
            section: R,
            label: "Dispositivos pareados",
            description: "Revogar o acesso de um celular.",
            keywords: "revogar celular",
        },
        E {
            section: R,
            label: "Notificações push",
            description: "Avisos no celular pareado.",
            keywords: "push celular notificacao notificacoes",
        },
        E {
            section: G,
            label: "Agentes detectados no PATH",
            description: "Claude Code, Codex, Gemini e agy encontrados neste computador.",
            keywords: "agentes cli path detectar reescanear claude codex gemini agy",
        },
        E {
            section: G,
            label: "Variáveis de ambiente",
            description: "Perfis de variáveis para terminais e agentes, como o Microsoft Foundry.",
            keywords: "ambiente variaveis env environment perfil profile foundry azure anthropic chave api key segredo",
        },
        E {
            section: G,
            label: "Agentes personalizados",
            description: "Cadastrar um CLI próprio que aparece no iniciador de agentes.",
            keywords: "agente personalizado custom cadastrar adicionar comando cli aider",
        },
        E {
            section: O,
            label: "Modo Advisor",
            description: "Executor barato, conselheiro forte e limite de chamadas do orquestrador.",
            keywords: "orquestrador orchestrator advisor conselheiro executor modelo barato limite chamadas",
        },
    ]
};

/// Fase do download/instalacao da atualizacao.
#[derive(Debug, Clone, PartialEq, Eq)]
enum UpdatePhase {
    Idle,
    Downloading(u8),
    Ready(PathBuf),
}

#[derive(Debug, Clone)]
pub enum Message {
    SelectWorkspace(WorkspaceId),
    ToggleNewWorkspaceForm,
    CancelNewWorkspaceForm,
    NewWorkspaceNameChanged(String),
    NewWorkspacePathChanged(String),
    /// Abre o seletor de pasta do sistema para o novo workspace; `true` cria o workspace
    /// assim que uma pasta for escolhida ("Abrir pasta"), `false` so preenche o campo.
    BrowseNewWorkspaceFolder(bool),
    NewWorkspaceFolderPicked(Option<PathBuf>, bool),
    ConfirmNewWorkspace,
    RemoveWorkspace(WorkspaceId),
    SelectSession(SessionId),
    /// Fecha a sessão pela barra lateral, com a mesma confirmação do fechar aba/painel.
    CloseSession(SessionId),
    SidebarSessionHover(Option<SessionId>),
    SidebarSessionMenu(SessionId),
    NewSession(SessionKind),

    // Welcome (empty) screen
    WelcomeMoveFocus(isize),
    WelcomeActivate,

    // Tabs & Splits
    NewTab,
    SelectTab(TabId),
    /// Alternador Ctrl+Tab: relogio do atraso, Tab/Shift+Tab, Esc, Ctrl solto e clique.
    TabSwitcherTick,
    TabSwitcherStep(bool),
    TabSwitcherCancel,
    TabSwitcherRelease,
    TabSwitcherPick(TabId),
    CloseTab(TabId),
    FocusPane(pane_grid::Pane),
    /// Mouse entrou no corpo de um painel (foco segue o mouse, se ligado).
    HoverPane(pane_grid::Pane),
    ResizePane(pane_grid::ResizeEvent),
    ClosePane(pane_grid::Pane),

    // Global Shortcuts & Command Palette
    Shortcut(AppShortcut),
    ExecuteCommand(Command),
    PaletteOpen,
    PaletteClose,
    /// `Esc`: leaves the file submenu, or closes the palette.
    PaletteEscape,
    /// `Tab` on a highlighted file: opens its action submenu.
    PaletteFileActionsEnter,
    /// `Shift+Tab`: back from the submenu to the file search.
    PaletteFileActionsLeave,
    PaletteFileChanged(PathBuf, bool),
    PaletteFilesIndexed(PathBuf, Vec<WorkspaceFileEntry>),
    PaletteQueryChanged(String),
    PaletteMoveSelection(isize),
    PaletteExecuteSelected,
    WindowFocusChanged(window::Id, bool),
    WindowResized(window::Id, Size),
    WindowCloseRequested(window::Id),
    /// Escolha no diálogo "fechar com agente ou comando ativo".
    CloseGuard(CloseChoice),
    SetCloseConfirm(orbit_core::storage::CloseConfirmMode),
    /// Abas destacadas em janelas proprias.
    Detached(detached::DetachedMsg),
    /// Aba de terminal flutuando sobre o layout.
    Floating(floating::FloatMsg),
    // Own window chrome (undecorated window, minimal layout v2)
    MainWindowResolved(Option<window::Id>),
    TitleBarPressed,
    TitleBarPointerMoved,
    TitleBarReleased,
    WindowMinimize,
    WindowToggleMaximize,
    WindowCloseButton,
    WindowMaximizedChanged(bool),
    WindowControlHover(Option<WindowControl>),
    WindowResizeStart(ResizeEdge),
    ManualResizeBegin(ResizeEdge),
    ManualResizeReady(ResizeEdge, Option<iced::Point>, Size),
    ManualResizeMove(iced::Point),
    ManualResizeEnd,
    TabHover(Option<TabId>),
    SetAccent(Option<String>),
    SetBlockDensity(BlockDensity),
    SetAlwaysShowBlockActions(bool),
    SetStickyCommandHeader(bool),
    SetComposerVim(bool),
    SetCommandCorrections(bool),
    /// Opacidade da janela em porcentagem (50 a 100).
    SetWindowOpacity(f32),
    SetPromptChips(bool),
    SetHideSecretsOnScreen(bool),
    SetPromptSuggestions(bool),
    SetPromptNaturalLanguage(bool),
    SetVerticalTabs(bool),
    SetPanels(orbit_core::PanelVisibility),
    SetUiLanguage(orbit_core::UiLanguage),
    FirstRunClose,
    SetInheritCwdNewTab(bool),
    SetNotifyLongCommands(bool),
    SetNotifyAgentEvents(bool),
    SetTerminalBell(orbit_core::TerminalBell),
    /// Compacta o histórico antigo de sessões paradas fora da aba visível.
    CompactIdleScrollback,
    /// Abre o histórico completo (arquivo compactado + scrollback) num buffer.
    OpenFullScrollback(SessionId),
    SetGlobalHotkey(bool),
    /// Registra ou desfaz o Orbit como programa dos enderecos `orbit://`.
    SetUrlScheme(bool),
    /// Endereco `orbit://` vindo da linha de comando ou de outro processo `orbit`.
    DeepLink(String),
    /// Digita (sem Enter) o texto pendente de um `orbit://new-tab` na aba.
    DeepLinkType(SessionId),
    GlobalHotkey(crate::global_hotkey::Event),
    SetKeepAwake(KeepAwakeMode),
    SetCursorStyle(TerminalCursorStyle),
    SetCursorBlink(bool),
    SetFontLigatures(bool),
    SetPasteConfirm(PasteConfirmMode),
    SetFocusFollowsMouse(bool),
    SetKittyKeyboard(bool),
    /// Alterna a fase do cursor piscante (so com `cursor_blink` ligado).
    CursorBlinkTick,
    TestNotification,
    SetInheritCwdSplit(bool),
    SetRestoreScrollback(bool),
    SaveScrollbackTick,
    TitleSettleTick,
    Noop,

    // Settings & Themes
    OpenSettings,
    OpenSettingsNotes,
    SettingsSelectSection(SettingsSection),
    SettingsQuery(String),
    SettingsQuerySubmit,
    ShortcutSettings(crate::shortcut_settings::Msg),
    CloseSettings,
    SettingsEscape,
    SelectTheme(String),
    PreviewThemeEnter(String),
    PreviewThemeExit(String),
    /// Comparar tema: Alt (modificadores nas Configuracoes) e o botao "Comparar" segurado.
    ThemeCompareModifiers(keyboard::Modifiers),
    ThemeCompareHold,
    ThemeCompareRelease,
    ReloadThemesNow,
    ThemeWatchTick,
    ConfigWatchTick,
    /// Sincroniza texto com o LSP (debounce) e atualiza diagnosticos.
    LspTick,
    LspToggleList,
    LspJump(FileId, usize, usize),
    SystemThemeTick,
    SystemThemeDetected(bool),
    ThemeEditor(ThemeEditorMessage),
    BackgroundImage(BackgroundImageMessage),
    SetFontFamilyInput(String),
    SelectFontPreset(String),
    DecreaseFontSize,
    IncreaseFontSize,
    SetDefaultShellInput(String),
    SelectShellPreset(Option<String>),
    ResetSettingsDefaults,

    // Blocks Mode
    ToggleBlocksMode,

    // Local Agents
    OpenAgentPicker,
    ToggleAgentInbox,
    AgentInbox(agent_inbox::Msg),
    ToggleOrchestratorMenu,
    OrchestratorProviderSelected(String),
    OrchestratorSetMode(OrchestratorMode),
    OrchestratorAdvisorEdit(crate::advisor_settings::AdvisorEdit),
    OrchestratorOpenSettings,
    OrchestratorProfileProvider(TaskTier, ProviderPick),
    OrchestratorProfileModel(TaskTier, ModelChoice),
    OrchestratorOverrideProvider(String, ProviderPick),
    OrchestratorOverrideModel(String, ModelChoice),
    OrchestratorOverrideClear(String),
    OrchestratorConfirm,
    OrchestratorTaskInput(String),
    OrchestratorStart,
    OrchestratorTick,
    OrchestratorSelect(String),
    OrchestratorGraphView(crate::orchestrator_ui::GraphView),
    OrchestratorStop,
    OrchestratorRerun,
    OrchestratorStopNode(String),
    OrchestratorRerunNode(String),
    OrchestratorOpenRun(String),
    OrchestratorNew,
    OrchestratorSummaryAction(text_editor::Action),
    CloseAgentPicker,
    RescanAgents,
    AgentPickerMoveSelection(isize),
    AgentPickerLaunchSelected,
    AgentPickerToggleIsolation,
    IsolatedAgentReady(AgentKind, Result<IsolatedStart, String>),
    LaunchAgent(AgentKind),
    AgentStatusTick,
    AgentUsageTick,
    AgentUsageLoaded(Vec<(SessionId, UsageReader, Option<SessionUsage>)>),
    /// Botão do microfone pressionado (ou clicado) na aba de agente ativa.
    VoicePress,
    /// Botão do microfone solto, ou o mouse saiu dele.
    VoiceRelease,
    /// Repete Espaço enquanto o microfone do Claude está pressionado.
    AgentRunOpen,
    AgentRunClose,
    AgentRunNoop,
    AgentRunTick,
    /// Liga ou desliga o painel do fluxo ao vivo (Ctrl+Shift+L).
    AgentFlowToggle,
    AgentFlowTick,
    AgentFlowLoaded(SessionId, Box<ClaudeTraceReader>, bool),
    /// Abre ou fecha o detalhe de um passo no painel do fluxo.
    AgentFlowSelect(String),
    /// Abre ou junta de novo um grupo de ferramentas no painel do fluxo.
    AgentFlowToggleGroup(String),
    AgentRunLoaded(SessionId, Box<ClaudeTraceReader>, bool),
    AgentRunSelect(String),
    /// Escolhe um pedido na lista da tela do fluxo (índice em `turns`).
    AgentRunTurn(usize),
    AgentRunFilter(trace_flow::RunFilter),
    AgentRunMode(trace_flow::FlowMode),
    AgentRunToggleGroup(String),
    FocusAgentNotification(SessionId),
    DismissAgentNotification(SessionId),

    // Built-in Text Editor & File Finder
    OpenFileDialog,
    FileDialogPicked(Option<PathBuf>),
    QuickOpenClose,
    QuickOpenQueryChanged(String),
    QuickOpenMoveSelection(isize),
    QuickOpenConfirm,
    QuickOpenIndexed(PathBuf, Vec<WorkspaceFileEntry>),
    OpenFilePath {
        path: PathBuf,
        line: Option<usize>,
        col: Option<usize>,
    },
    SelectFile(FileId),
    EditorAction(FileId, text_editor::Action),
    EditorSaveActive,
    VirtualSavePicked(FileId, Option<PathBuf>),
    ScrollbackPicked(Option<PathBuf>, String),
    ScrollbackSaved(Result<PathBuf, String>),
    NoticeDismiss,
    UpdateChecked {
        manual: bool,
        status: crate::update_check::UpdateStatus,
    },
    UpdateOpenRelease,
    /// Clique no aviso: baixa, instala ou abre a release conforme o estado.
    UpdateAction,
    UpdateDownloadProgress(u8),
    UpdateDownloadDone(PathBuf),
    UpdateDownloadFailed(String),
    UpdateNoticeClear(u64),
    /// The Enter sent from the phone for this session waited long enough to be written.
    RemoteEnterDue(SessionId),
    EditorToggleFind,
    /// Periodic check that keeps the Git Blame cache in step with the active file.
    GitBlameTick,
    GitBlameLoaded(
        git_blame::BlameRequest,
        Option<Vec<orbit_core::git::BlameLine>>,
    ),
    CopyBlameHash(String),
    /// Liga ou desliga a prévia (Markdown, JSON, CSV) do arquivo ativo.
    EditorTogglePreview,
    EditorPreview(FileId, crate::file_preview::Msg),
    /// Visualizador de imagem numa aba de arquivo.
    ImageView(FileId, crate::image_viewer::Msg),
    EditorCloseFind,
    EditorFindQueryChanged(String),
    EditorFindNext,
    EditorFindPrev,
    EditorFindToggleCase,
    /// Mostra ou esconde a linha de substituicao da busca do editor.
    EditorToggleReplace,
    EditorReplaceChanged(String),
    /// Substitui a ocorrencia atual e vai para a proxima.
    EditorReplaceOne,
    EditorReplaceAll,
    /// `Ctrl+Z`: desfaz a ultima colagem de link ou substituicao, se nada foi editado depois.
    EditorUndoReplace,
    DirtyCloseSaveAndProceed,
    DirtyCloseDiscardAndProceed,
    DirtyCloseCancel,
    LinkOpenConfirm,
    LinkOpenCancel,
    EditorScrolled(FileId, scrollable::Viewport),
    EditorFindSubmit,
    TermSearchQueryChanged(String),
    TermSearchSubmit,
    TermSearchNext,
    TermSearchPrev,
    TermSearchToggleRegex,
    TermSearchClose,
    /// Letra digitada na seleção rápida (`true` com Shift: cola no prompt em vez de copiar).
    QuickSelectKey(char, bool),
    QuickSelectBackspace,
    QuickSelectClose,
    ModifiersChanged(keyboard::Modifiers),

    // File Explorer
    ExplorerRefresh,
    ExplorerHover(bool),
    /// Cursor entrou (`true`) ou saiu de uma linha do explorador.
    ExplorerRowHover(PathBuf, bool),
    /// Botão esquerdo pressionado (com o instante do evento) enquanto o cursor estava
    /// sobre uma linha do explorador.
    ExplorerPointerPressed(Instant),
    ExplorerDragReleased,
    /// Clique (com o instante) enquanto um arrasto do explorador está pendente.
    ExplorerDragPressed(Instant),
    /// Arquivo solto de fora do Orbit sobre a janela (um por arquivo).
    FileDropped(window::Id, PathBuf),
    ExplorerToggleDir(PathBuf),
    ExplorerOpenFile(PathBuf),
    ExplorerStartNewFile(Option<PathBuf>),
    ExplorerStartNewFolder(Option<PathBuf>),
    ExplorerStartRename(PathBuf),
    ExplorerInlineInputChanged(String),
    ExplorerInlineSubmit,
    ExplorerInlineCancel,
    /// Edicao inline do titulo da aba (F2).
    TabRenameChanged(String),
    TabRenameConfirm,
    TabRenameCancel,
    ExplorerDelete(PathBuf),
    ExplorerOpenTerminalAt(PathBuf),
    ExplorerOpenInExternalEditor(PathBuf),

    // Smart Links & Project Links
    OpenProjectLinksModal,
    CloseProjectLinksModal,
    /// Tab/Shift+Tab entre os campos de um diálogo.
    FocusMove(crate::keyboard_focus::FocusMove),
    OpenProjectLinkUrl(String),
    ProjectLinkNameChanged(String),
    ProjectLinkUrlChanged(String),
    ProjectLinkStartEdit(uuid::Uuid),
    ProjectLinkCancelEdit,
    ProjectLinkSave,
    ProjectLinkRemove(uuid::Uuid),
    ProjectLinkApplyGitHubSuggestions,
    ProjectLinkAzureOrgChanged(String),
    ProjectLinkAzureProjectChanged(String),
    ProjectLinkSaveAzureConfig,
    ReloadLinkRules,

    // Notes / Obsidian Vaults
    SettingsVaultInputChanged(String),
    SettingsNotesTemplate(crate::notes_panel::TemplateChoice),
    SshSettings(ssh_settings::SshSettingsMsg),
    EnvSettings(env_settings::EnvSettingsMsg),
    SettingsAddVault,
    SettingsPickVaultFolder,
    AgentsSettings(agents_settings::Msg),
    LaunchCustomAgent(String),
    SettingsVaultFolderPicked(Option<PathBuf>),
    SettingsRemoveVault(usize),
    SettingsSetPrimaryVault(usize),
    NotesSearchChanged(String),
    NotesToggleTag(String),
    NotesToggleFolder(PathBuf),
    NotesSelectVault(Option<usize>),
    NotesToggleLinkVault(usize),
    NotesClearTagFilter,
    NotesBeginTagRename,
    NotesTagRenameFromChanged(String),
    NotesTagRenameToChanged(String),
    NotesConfirmTagRename,
    NotesCancelTagRename,
    NotesSelectNote(PathBuf),
    NotesCloseActiveNote,
    NotesToggleEdit(bool),
    NotesEditorAction(text_editor::Action),
    /// `Ctrl+V` no editor de notas: lê o clipboard e cola (URL sobre seleção vira link).
    NotesPaste,
    NotesPasteText(Option<String>),
    NotesUndoLinkPaste,
    /// `Ctrl+V` num arquivo Markdown do editor nativo.
    EditorPaste(FileId),
    EditorPasteText(FileId, Option<String>),
    ComposerAction(text_editor::Action),
    ComposerSend,
    ComposerClose,
    /// Comando `!` do compositor do agente terminou: (sessao, execucao, resultado).
    ComposerLocalFinished(SessionId, u64, Option<crate::bang_command::LocalOutput>),
    ComposerLocalRemove(SessionId, u64),
    ComposerLocalCopy(SessionId, u64),
    ComposerSuggestionNext,
    ComposerSuggestionPrev,
    ComposerSuggestionAccept,
    ComposerSuggestionDismiss,
    ComposerSuggestionPick(usize),
    NotesSaveActive,
    NotesOpenInEditorTab(PathBuf),
    NotesOpenInObsidian,
    NotesMarkdownLinkClicked(markdown::Url),
    /// Command of a note's shell block: run it (`true`) or type it at the prompt.
    NotesRunCommand(String, bool),
    NotesOpenProjectNote,
    NotesOpenDailyNote,
    NotesBeginCreate,
    NotesNewInputChanged(String),
    NotesSubmitCreate,
    NotesCancelCreate,
    NotesRescan,

    // Integrated browser panel & WebView2 bridge
    BrowserAddressChanged(String),
    BrowserNavigateSubmit,
    BrowserNavigateUrl(String),
    BrowserBack,
    BrowserForward,
    BrowserReload,
    BrowserShowNativeWindow,
    BrowserHideNativeWindow,
    BrowserOpenExternalCurrent,
    BrowserSelectHistory(usize),
    BrowserEventsTick,
    /// `HWND` da janela principal, para o WebView embutido ser filho dela.
    BrowserParentWindow(Option<isize>),
    /// Area da aba do navegador onde a pagina embutida e desenhada.
    BrowserViewport(crate::browser::Viewport),
    /// Clique fora da pagina embutida: o teclado volta para o Orbit.
    BrowserFocusOrbit,

    // Activity Bar & Layout
    ActivitySelect(ActivityItem),

    // Terminal & PTY
    Terminal(SessionId, TerminalEvent),
    ClipboardPaste(SessionId, Option<String>),
    /// Escolha no diálogo de confirmação do colar (várias linhas ou controles).
    PasteGuard(PasteChoice),
    ComposerPaste,
    ComposerVim(composer_vim::VimCommand),
    ComposerPasteImage(Option<PathBuf>),
    ComposerPasteText(Option<String>),
    /// Painel Git (paleta: "Git", Ctrl+Shift+G).
    Git(git_panel::Msg),
    /// Area de Git em tela cheia (menu lateral).
    GitView(git_view::Msg),
    History(history_search::Msg),
    BlockFilter(block_filter::Msg),
    Global(global_search::Msg),
    BlockAi(block_ai::Msg),
    Docker(docker_panel::Msg),
    AgentOptions(agent_options::Msg),
    OpenAgentOptions(SessionId),
    /// Prévia rápida de link (Shift+clique num link do terminal).
    Peek(link_peek::Msg),
    SnippetRunner(crate::snippet_runner::Msg),
    /// Previa de PDF numa aba de arquivo.
    Pdf(FileId, pdf_viewer::Msg),
    /// Painel do Azure DevOps (paleta: "Azure DevOps: itens do sprint").
    Azure(crate::azure_panel::Msg),
    // Painel de processos (paleta: "Processos")
    ProcessesClose,
    ProcessesNoop,
    ProcessesTick,
    ProcessesQuery(String),
    ProcessesSort(ProcessSort),
    ProcessesEnd(SessionId, u32),
    ProcessesKilled(u32, bool),
    SendInterrupt,
    ClearTerminal,
    PtyWakeupReady(mpsc::UnboundedSender<()>),
    PollPty,

    // Orbit Remote (see remote.rs / remote_settings.rs)
    Remote(RemoteMsg),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityItem {
    Sessions,
    Files,
    Git,
    Notes,
    Orchestrator,
    Browser,
}

/// One of the custom title-bar window controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowControl {
    Minimize,
    Maximize,
    Close,
}

/// Link suspeito ou nao-http aguardando confirmacao antes de abrir.
struct PendingLinkOpen {
    url: String,
    external: bool,
    suspicious: SuspiciousLink,
}

#[derive(Debug, Clone)]
enum DirtyCloseAction {
    CloseTab {
        tab_id: TabId,
        file_id: FileId,
    },
    CloseWindow {
        window_id: window::Id,
        dirty_files: Vec<FileId>,
    },
}

pub struct OrbitApp {
    storage: OrbitStorage,
    config: AppConfig,
    theme_catalog: ThemeCatalog,
    theme_watcher: ThemeWatcher,
    config_watcher: orbit_core::config_reload::ConfigWatcher,
    active_theme_id: String,
    /// Last detected OS preference (only refreshed while the "system" theme is selected).
    os_dark: bool,
    active_theme_name: String,
    active_tokens: ThemeTokens,
    preview_theme_id: Option<String>,
    /// Comparacao temporaria (Alt sobre um tema ou botao "Comparar"); nunca salva.
    theme_compare: ThemeCompare,
    theme_editor: ThemeEditorState,
    background_image: BackgroundImageState,
    /// A janela principal foi criada transparente (opacidade abaixo de 100% ao abrir).
    window_transparent: bool,
    appearance: TerminalAppearance,
    workspaces: Vec<Workspace>,
    active_workspace: WorkspaceId,
    workspace_tabs: HashMap<WorkspaceId, TabManager>,
    editors: HashMap<FileId, EditorDocument>,
    git_blame: git_blame::GitBlame,
    /// Prévias ligadas por arquivo (o editor de texto volta quando sai daqui).
    previews: HashMap<FileId, crate::file_preview::FilePreview>,
    /// Abas de arquivo que mostram uma imagem em vez do editor de texto.
    image_viewers: HashMap<FileId, crate::image_viewer::ImageViewer>,
    /// Abas de arquivo que mostram um PDF (somente leitura) em vez do editor de texto.
    pdf_viewers: HashMap<FileId, PdfViewer>,
    file_finder: FileFinder,
    explorer: FileExplorer,
    explorer_hovered: bool,
    /// Linha do explorador sob o cursor, para começar um arrasto até o terminal.
    explorer_hover_row: Option<PathBuf>,
    /// Quando o cursor saiu dessa linha. Mensagens de assinatura chegam depois das do
    /// widget, então o clique pode ser processado após a saída que ele mesmo causou.
    explorer_hover_left: Option<Instant>,
    explorer_drag: Option<drop_paths::ExplorerDrag>,
    notes: NotesPanel,
    /// Compositor de prompt multilinha (Ctrl+Shift+I) e rascunhos por sessao.
    composer: ComposerState,
    /// Painel de processos das sessoes (coleta em thread propria, so enquanto aberto).
    processes: ProcessPanel,
    /// Painel Git: status e diff do repositorio da sessao ativa.
    git: GitPanel,
    git_view: git_view::GitView,
    history: history_search::HistorySearch,
    /// Saved command history per workspace, for the gray prompt suggestion.
    saved_history: suggestions::SavedHistory,
    /// Filtro de linhas da saída de um bloco (ver `block_filter`).
    block_filter: block_filter::BlockFilter,
    global: global_search::GlobalSearch,
    block_ai: BlockAi,
    docker: DockerPanel,
    agent_options: agent_options::AgentOptionsDialog,
    peek: link_peek::LinkPeek,
    snippets: Vec<orbit_core::snippets::Snippet>,
    snippet_runner: crate::snippet_runner::SnippetRunner,
    azure: crate::azure_panel::AzurePanel,
    keep_awake: crate::keep_awake::KeepAwake,
    /// Fase atual do cursor piscante (`true` = metade visivel do ciclo).
    cursor_blink_visible: bool,
    browser: BrowserState,
    native_browser: NativeBrowser,
    ssh_form: ssh_settings::SshForm,
    env_form: env_settings::EnvForm,
    active_activity: ActivityItem,
    sidebar_visible: bool,
    inspector_visible: bool,
    /// Modo foco (paleta Ctrl+K): esconde sidebar, rail de atividades, inspetor
    /// e abas, com zoom de fonte no painel focado. Nao persistido.
    focus_mode: FocusModeState,
    /// Fechamento aguardando confirmação porque ainda há agente ou comando rodando.
    pending_close: Option<close_guard::PendingClose<TabId, pane_grid::Pane, window::Id>>,
    /// Guia do primeiro uso aberto (primeira abertura ou paleta).
    first_run_open: bool,
    pending_dirty_close: Option<DirtyCloseAction>,
    pending_link_open: Option<PendingLinkOpen>,
    /// Colar aguardando confirmação (texto com várias linhas ou caracteres de controle).
    pending_paste: Option<PendingPaste<SessionId>>,
    /// Gerenciadores LSP por raiz de workspace (iniciados sob demanda).
    lsp: HashMap<PathBuf, LspManager>,
    /// Arquivos abertos no LSP e a raiz do gerenciador que os atende.
    lsp_files: HashMap<FileId, PathBuf>,
    /// Arquivos editados desde o ultimo envio ao servidor.
    lsp_pending: HashSet<FileId>,
    lsp_diags: HashMap<FileId, Vec<LspDiagnostic>>,
    lsp_list_open: bool,
    modifiers: keyboard::Modifiers,
    /// Abas usadas por ultimo (por workspace) e o alternador Ctrl+Tab.
    tab_mru: MruOrder,
    tab_switcher: TabSwitcher,
    ptys: HashMap<SessionId, LocalPtySession>,
    terminals: HashMap<SessionId, TerminalSession>,
    session_status: HashMap<SessionId, String>,
    /// Input queued for freshly started agents until their TUI is ready to read it.
    pending_agent_input: HashMap<SessionId, (Vec<u8>, Instant)>,
    /// Keeps the phone's Enter apart from the text before it (see remote_input).
    remote_input: crate::remote_input::RemoteInputPacer<SessionId>,
    /// Consumo de tokens por sessao de agente, lido dos logs locais da CLI.
    agent_usage: HashMap<SessionId, SessionUsage>,
    usage_readers: HashMap<SessionId, UsageReader>,
    /// Grafo da execucao da aba do Claude, aberto pela barra de status ou pela paleta.
    agent_run: Option<AgentRunPanel>,
    /// Fluxo ao vivo da aba do Claude ativa, no painel ao lado do terminal.
    agent_flow: Option<AgentFlowPanel>,
    /// Aba do Claude em que o microfone está pressionado; o sinal para a thread que repete o
    /// Espaço.
    voice_hold: Option<(SessionId, Arc<AtomicBool>)>,
    /// Última vez que o Orbit digitou `/voice hold` (evita repetir com o atalho segurado).
    voice_enable_sent: Option<Instant>,
    /// Quando cada agente foi iniciado; liga a aba do Codex ao rollout criado depois disso.
    agent_launched_at: HashMap<SessionId, DateTime<Utc>>,
    usage_polling: bool,
    /// Sessoes ja avisadas de contexto perto do limite (sai quando o uso volta a cair).
    context_warned: HashSet<SessionId>,
    session_titles: HashMap<SessionId, String>,
    /// Títulos OSC esperando parar de mudar antes de ir para a aba (veja `title_settle`).
    title_settle: crate::title_settle::TitleSettle<SessionId>,
    session_shells: HashMap<SessionId, String>,
    session_display_modes: HashMap<SessionId, DisplayMode>,
    session_inner_bounds: HashMap<SessionId, (f32, f32)>,
    last_grid_size: GridSize,
    window_size: Size,
    window_focused: bool,
    main_window_id: Option<window::Id>,
    /// A janela foi escondida pelo atalho global.
    window_hidden: bool,
    /// Texto de um `orbit://new-tab?text=` esperando o primeiro prompt da aba nova.
    deep_link_typed: HashMap<SessionId, String>,
    detached: detached::DetachedWindows,
    floating: floating::FloatingPanel,
    window_maximized: bool,
    title_clicks: ClickTracker,
    title_drag: DragArm,
    manual_resize: Option<ResizeSession>,
    hovered_tab: Option<TabId>,
    /// Sessão sob o mouse na lista da barra lateral (mostra o botão de fechar).
    hovered_sidebar_session: Option<SessionId>,
    /// Sessão com o menu do botão direito aberto na barra lateral.
    sidebar_menu_session: Option<SessionId>,
    /// Aba com o titulo em edicao (F2) e o texto digitado.
    tab_rename: Option<(TabId, String)>,
    hovered_window_control: Option<WindowControl>,
    /// Keyboard focus inside the welcome screen's "Começar" rows (0..3).
    welcome_focus: usize,
    workspace_counter: usize,
    session_counter: usize,
    default_display_mode: DisplayMode,
    block_notice: Option<String>,
    /// Programas do PATH para a correção de comandos, com a hora da leitura.
    path_commands: Option<(Instant, Vec<String>)>,
    /// Correção à espera do próximo prompt de cada sessão.
    pending_corrections: HashMap<SessionId, (String, Instant)>,
    /// Texto do aviso de `config.toml` rejeitado, para limpar só esse aviso quando o arquivo
    /// volta a ser válido. Comparar com o texto exibido não depende do idioma da mensagem.
    config_error_notice: Option<String>,
    /// Aba de terminal com transmissao de entrada ativa (broadcast). Escopo por
    /// aba e nao persistido: ao reabrir o app comeca desligado, por seguranca.
    broadcast_tab: Option<TabId>,
    /// Nova versao detectada: (versao, url da release).
    update_available: Option<(String, String)>,
    /// Asset do executavel Windows da release detectada.
    update_download: Option<crate::update_check::DownloadInfo>,
    update_phase: UpdatePhase,
    /// Retorno temporario da verificacao manual na barra de status.
    update_notice: Option<String>,
    update_notice_gen: u64,
    palette: CommandPalette,
    detected_agents: Vec<DetectedAgent>,
    /// Agentes cadastrados com o programa resolvido no PATH (atualizado ao reescanear).
    custom_agent_paths: Vec<(orbit_core::custom_agents::CustomAgent, Option<PathBuf>)>,
    agents_form: agents_settings::AgentsForm,
    agent_trackers: HashMap<SessionId, AgentStateMachine>,
    notifier: crate::notify::Notifier,
    agent_picker_open: bool,
    agent_inbox_open: bool,
    agent_picker_selected: usize,
    /// Abrir o agente do iniciador numa worktree própria.
    agent_picker_isolate: bool,
    pulse_phase: bool,
    settings_open: bool,
    orchestrator_menu_open: bool,
    orchestrator: OrchestratorState,
    settings_section: SettingsSection,
    /// Texto da busca no topo das configuracoes.
    settings_query: String,
    /// Shortcut being rebound in Settings > Atalhos (waiting for a key press).
    shortcut_recording: Option<AppShortcut>,
    shortcut_notice: Option<String>,
    settings_font_input: String,
    settings_shell_input: String,
    settings_vault_input: String,
    settings_vault_error: Option<String>,
    new_workspace_form_open: bool,
    new_workspace_name_input: String,
    new_workspace_path_input: String,
    new_workspace_error: Option<String>,
    new_workspace_name_input_id: text_input::Id,
    link_detector: LinkDetector,
    workspace_remotes: HashMap<WorkspaceId, Option<GitRemoteInfo>>,
    workspace_git_branches: HashMap<WorkspaceId, Option<String>>,
    active_link_context: WorkspaceLinkContext,
    project_links_open: bool,
    project_link_name_input: String,
    project_link_url_input: String,
    project_link_editing_id: Option<uuid::Uuid>,
    project_link_error: Option<String>,
    azure_org_input: String,
    azure_project_input: String,
    pty_wakeup_tx: Arc<Mutex<Option<mpsc::UnboundedSender<()>>>>,
    remote: RemoteState,
    /// Cursor position of each shell session at its last scrollback save.
    scrollback_saved: HashMap<SessionId, (i64, usize)>,
    /// Sessões que tocaram o sino fora de vista; a aba mostra um sino até ser vista.
    bell_marks: HashSet<SessionId>,
    /// Abas e painéis fechados, para o Ctrl+Shift+T (ver `closed_tabs`).
    closed_tabs: closed_tabs::ClosedStack,
}

struct PendingSessionRestore {
    session_id: SessionId,
    kind: SessionKind,
    agent_kind: Option<AgentKind>,
    custom_agent: Option<String>,
    cwd: PathBuf,
    blocks: Vec<CommandBlock>,
}

/// A project task runs in the focused session only when it is a live shell;
/// otherwise (agent tab, no session) a new shell tab is opened first.
/// Short name of a vault: its folder name.
fn vault_label(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string())
}

fn needs_new_shell_tab(active_kind: Option<SessionKind>, has_pty: bool) -> bool {
    !(active_kind == Some(SessionKind::Shell) && has_pty)
}

/// Estado do modo foco: `saved` guarda (sidebar, inspetor) como estavam ao
/// ligar, para restaurar exatamente ao desligar. `None` = desligado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct FocusModeState {
    saved: Option<(bool, bool)>,
}

impl FocusModeState {
    fn is_on(&self) -> bool {
        self.saved.is_some()
    }

    /// Alterna o modo foco mexendo na visibilidade da sidebar e do inspetor:
    /// ligar guarda o estado atual e esconde os dois; desligar restaura o
    /// estado guardado (mudancas feitas com o modo ligado sao descartadas).
    fn toggle(&mut self, sidebar_visible: &mut bool, inspector_visible: &mut bool) {
        match self.saved.take() {
            Some((sidebar, inspector)) => {
                *sidebar_visible = sidebar;
                *inspector_visible = inspector;
            }
            None => {
                self.saved = Some((*sidebar_visible, *inspector_visible));
                *sidebar_visible = false;
                *inspector_visible = false;
            }
        }
    }
}

/// O hover pode mover o foco para o painel sob o mouse?
///
/// So com a opcao ligada, a janela em foco, nenhum overlay capturando o
/// teclado (paleta, configuracoes, busca...) e o painel ainda nao focado.
/// Arrastar uma selecao nao chega aqui: o widget do terminal captura o
/// `CursorMoved` durante o arrasto, entao o `on_enter` do painel vizinho
/// nem dispara no meio da selecao.
fn hover_focus_allowed(
    enabled: bool,
    window_focused: bool,
    overlay_open: bool,
    already_focused: bool,
) -> bool {
    enabled && window_focused && !overlay_open && !already_focused
}

/// Escala de fonte do painel focado com o modo foco ligado.
const FOCUS_ZOOM_SCALE: f32 = 1.2;
/// A janela transparente depende do driver grafico. No Windows o wgpu do Iced 0.13 so
/// oferece superficie opaca, e a janela ficaria apenas mais escura.
const WINDOW_OPACITY_SUPPORTED: bool = !cfg!(windows);

/// Aparencia com zoom do modo foco: fonte maior (respeitando o teto da
/// configuracao) e metricas de celula recalculadas, sem tocar na aparencia
/// global nem nos outros paineis.
fn focus_zoom_appearance(appearance: TerminalAppearance) -> TerminalAppearance {
    let font_size = (appearance.font_size * FOCUS_ZOOM_SCALE).min(MAX_FONT_SIZE);
    let (cell_width, cell_height) = cell_metrics_for_font_size(font_size);
    TerminalAppearance {
        font_size,
        cell_width,
        cell_height,
        ..appearance
    }
}

/// Sessoes que recebem uma entrada digitada em `origin`.
///
/// Com a transmissao (broadcast) desligada, ativa em outra aba ou com a origem
/// fora dos paineis da aba ativa, so a propria origem recebe. Ligada na aba
/// ativa, recebem todos os paineis da aba com PTY vivo (so terminais: abas de
/// arquivo/ferramenta nao tem sessoes), com a origem incluida uma unica vez.
/// Paineis de agente nunca sao alvo: a entrada transmitida nao deve virar
/// prompt/comando para um agente. E se a origem for um painel de agente, nao
/// transmite nada: digitar para o agente nao pode vazar para os shells.
fn broadcast_targets(
    broadcast_tab: Option<TabId>,
    active_tab_id: Option<TabId>,
    origin: SessionId,
    pane_sessions: &[SessionId],
    has_pty: impl Fn(SessionId) -> bool,
    is_agent: impl Fn(SessionId) -> bool,
) -> Vec<SessionId> {
    let broadcasting = broadcast_tab.is_some()
        && broadcast_tab == active_tab_id
        && pane_sessions.contains(&origin)
        && !is_agent(origin);
    if !broadcasting {
        return vec![origin];
    }
    let mut targets: Vec<SessionId> = Vec::new();
    for &sid in pane_sessions {
        if has_pty(sid) && !is_agent(sid) && !targets.contains(&sid) {
            targets.push(sid);
        }
    }
    // A origem sempre recebe, mesmo se o PTY dela ja tiver encerrado (a
    // escrita vira no-op em write_to_pty, como sem transmissao).
    if !targets.contains(&origin) {
        targets.insert(0, origin);
    }
    targets
}

impl OrbitApp {
    pub fn new() -> (Self, Task<Message>) {
        let storage = OrbitStorage::default_store();
        let first_run = storage.is_new_install();
        let mut config = storage.load_config();
        if first_run {
            // Modo essencial: os painéis menos usados ligam em Configurações > Aparência.
            config.panels = orbit_core::PanelVisibility::ESSENTIAL;
        }
        crate::i18n::apply_preference(config.language);
        crate::shortcuts::set_overrides(&config.keybindings);
        let mut remote = RemoteState::load(storage.config_dir());
        if config.remote.relay_url.is_empty() && !remote.settings.relay_url.is_empty() {
            config.remote.relay_url = remote.settings.relay_url.clone();
            if let Err(err) = storage.save_config(&config) {
                remote.save_error = Some(trf(
                    "Não foi possível migrar config.toml do Remoto: {err}",
                    &[("err", &err)],
                ));
            }
        }
        remote.configure(&config.remote);
        let drafts_dir = storage.config_dir().join("drafts");
        let themes_dir = storage.themes_dir();
        let theme_catalog = ThemeCatalog::load_or_seed(&themes_dir);
        let theme_watcher = ThemeWatcher::new(&themes_dir);
        let config_watcher =
            orbit_core::config_reload::ConfigWatcher::new(storage.config_dir(), &themes_dir);
        let (link_detector, _link_warnings) = LinkDetector::load_or_seed(&storage.links_path());
        let os_dark = if config.theme.is_system() {
            orbit_core::system_prefers_dark()
        } else {
            true
        };
        let initial_theme = theme_catalog.resolve_or_default(config.theme.resolved_id(os_dark));
        let active_theme_id = initial_theme.id.clone();
        let active_theme_name = initial_theme.name.clone();
        let window_transparent = WINDOW_OPACITY_SUPPORTED && config.window_opacity < 1.0;
        let active_tokens =
            ThemeTokens::from_resolved(&apply_accent(initial_theme, config.accent.as_deref()))
                .with_window_opacity(if window_transparent {
                    config.window_opacity
                } else {
                    1.0
                });
        let theme_editor = ThemeEditorState::new(initial_theme);
        let appearance = TerminalAppearance::from_config_and_tokens(&config, active_tokens);
        let fallback_cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));

        let detected_agents = detect_agents();
        let mut palette = CommandPalette::new();
        palette.set_panels(config.panels);
        palette.set_detected_agents(&detected_agents);
        palette.set_themes(theme_catalog.themes());
        let initial_agent_sel = first_available_agent_index(&detected_agents);

        let settings_font_input = config.font_family.clone();
        let settings_shell_input = config.default_shell.clone().unwrap_or_default();

        let mut workspaces = Vec::new();
        let mut workspace_tabs = HashMap::new();
        let mut editors = HashMap::new();
        let mut image_viewers = HashMap::new();
        let mut pdf_viewers: HashMap<FileId, PdfViewer> = HashMap::new();
        let mut restored_files: Vec<(FileId, PathBuf)> = Vec::new();
        let mut session_display_modes = HashMap::new();
        let mut pending_restores = Vec::new();
        let mut active_workspace = None;
        let mut total_sessions = 0usize;
        let mut explorer_open = false;
        let mut notes_open = false;

        if let Some(persisted) = storage.load_state() {
            explorer_open = persisted.explorer_open;
            notes_open = persisted.notes_open;
            for pws in persisted.workspaces {
                let ws_cwd = resolve_existing_dir(&pws.root_path, &fallback_cwd);
                let mut ws = Workspace {
                    id: pws.id,
                    name: pws.name,
                    cwd: ws_cwd.clone(),
                    sessions: Vec::new(),
                    project_links: pws.project_links,
                    azure_devops: pws.azure_devops,
                    created_at: Utc::now(),
                    last_opened_at: pws.last_opened_at,
                    linked_vaults: pws.linked_vaults,
                };
                let mut tab_mgr = TabManager::new();

                for ptab in pws.tabs {
                    match ptab.kind {
                        PersistedTabKind::File => {
                            if let Some(path) = ptab.file_path {
                                if crate::image_viewer::is_image_path(&path) {
                                    if let Ok(viewer) = crate::image_viewer::ImageViewer::open(
                                        uuid::Uuid::new_v4(),
                                        path,
                                    ) {
                                        let file_id = viewer.id;
                                        image_viewers.insert(file_id, viewer);
                                        tab_mgr.push_restored_file_tab(file_id);
                                    }
                                } else if pdf_viewer::is_pdf_path(&path) {
                                    if let Ok(viewer) = PdfViewer::open(uuid::Uuid::new_v4(), path)
                                    {
                                        let file_id = viewer.id;
                                        pdf_viewers.insert(file_id, viewer);
                                        tab_mgr.push_restored_file_tab(file_id);
                                    }
                                } else if let Ok(doc) = EditorDocument::from_file(path) {
                                    let file_id = doc.id;
                                    editors.insert(file_id, doc);
                                    restored_files.push((file_id, ws_cwd.clone()));
                                    tab_mgr.push_restored_file_tab(file_id);
                                }
                            }
                        }
                        PersistedTabKind::Terminal => {
                            let mut tab_session_ids = Vec::new();
                            for psess in ptab.sessions {
                                let sess_cwd = resolve_existing_dir(&psess.cwd, &ws_cwd);
                                let restored_blocks: Vec<CommandBlock> =
                                    psess.blocks.iter().map(|b| b.to_command_block()).collect();
                                let session = Session {
                                    id: psess.id,
                                    workspace_id: ws.id,
                                    title: psess.title,
                                    kind: psess.kind,
                                    agent_kind: psess.agent_kind,
                                    agent_options: psess.agent_options.clone(),
                                    custom_agent: psess.custom_agent.clone(),
                                    cwd: sess_cwd.clone(),
                                    blocks: restored_blocks.clone(),
                                    active_block_id: None,
                                    created_at: Utc::now(),
                                };
                                ws.sessions.push(session);
                                tab_session_ids.push(psess.id);
                                session_display_modes.insert(psess.id, psess.display_mode);
                                pending_restores.push(PendingSessionRestore {
                                    session_id: psess.id,
                                    kind: psess.kind,
                                    agent_kind: psess.agent_kind,
                                    custom_agent: psess.custom_agent,
                                    cwd: sess_cwd,
                                    blocks: restored_blocks,
                                });
                                total_sessions += 1;
                            }

                            if let Some(mut tab) = TerminalTab::from_persisted(
                                &tab_session_ids,
                                ptab.layout.as_ref(),
                                ptab.active_session_index,
                                ptab.title,
                            ) {
                                tab.set_custom_title(ptab.custom_title.as_deref().unwrap_or(""));
                                tab_mgr.push_restored_tab(tab);
                            }
                        }
                    }
                }

                if let Some(active_idx) = pws.active_tab_index {
                    tab_mgr.select_tab_index(active_idx);
                }

                let ws_id = ws.id;
                workspaces.push(ws);
                workspace_tabs.insert(ws_id, tab_mgr);
            }

            if !workspaces.is_empty() {
                active_workspace = persisted
                    .active_workspace_id
                    .filter(|id| workspaces.iter().any(|w| w.id == *id))
                    .or_else(|| workspaces.first().map(|w| w.id));
            }
        }

        if workspaces.is_empty() {
            let default_name = fallback_cwd
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("Local")
                .to_string();

            let workspace = Workspace::new(default_name, fallback_cwd.clone());
            let workspace_id = workspace.id;

            workspace_tabs.insert(workspace_id, TabManager::new());
            workspaces.push(workspace);
            active_workspace = Some(workspace_id);
        }

        let active_workspace_id = active_workspace.expect("at least one workspace exists");
        if let Some(ws) = workspaces.iter_mut().find(|w| w.id == active_workspace_id) {
            ws.last_opened_at = Some(Utc::now());
        }
        let active_ws_cwd = workspaces
            .iter()
            .find(|w| w.id == active_workspace_id)
            .map(|w| w.cwd.clone())
            .unwrap_or_else(|| PathBuf::from("."));
        palette.set_workspace_root(active_ws_cwd.clone());
        let explorer = FileExplorer::new(active_ws_cwd, explorer_open);
        let notes = NotesPanel::new(&config.vaults, notes_open);
        let workspace_counter = workspaces.len().max(1);
        let session_counter = total_sessions.max(1);

        let mut app = Self {
            storage,
            config,
            theme_catalog,
            theme_watcher,
            config_watcher,
            active_theme_id,
            os_dark,
            active_theme_name,
            active_tokens,
            preview_theme_id: None,
            theme_compare: ThemeCompare::default(),
            theme_editor,
            background_image: BackgroundImageState::new(),
            window_transparent,
            appearance,
            workspaces,
            active_workspace: active_workspace_id,
            workspace_tabs,
            editors,
            git_blame: git_blame::GitBlame::default(),
            previews: HashMap::new(),
            image_viewers,
            pdf_viewers,
            file_finder: FileFinder::new(),
            explorer,
            explorer_hovered: false,
            explorer_hover_row: None,
            explorer_hover_left: None,
            explorer_drag: None,
            notes,
            composer: ComposerState::new().with_drafts_dir(drafts_dir),
            processes: ProcessPanel::default(),
            git: GitPanel::default(),
            git_view: git_view::GitView::default(),
            history: history_search::HistorySearch::default(),
            saved_history: HashMap::new(),
            block_filter: block_filter::BlockFilter::default(),
            global: global_search::GlobalSearch::default(),
            block_ai: BlockAi::default(),
            docker: DockerPanel::default(),
            agent_options: agent_options::AgentOptionsDialog::default(),
            peek: link_peek::LinkPeek::default(),
            snippets: Vec::new(),
            snippet_runner: Default::default(),
            azure: crate::azure_panel::AzurePanel::default(),
            keep_awake: crate::keep_awake::KeepAwake::default(),
            cursor_blink_visible: true,
            browser: BrowserState::new(),
            native_browser: NativeBrowser::new(),
            ssh_form: ssh_settings::SshForm::default(),
            env_form: env_settings::EnvForm::default(),
            active_activity: ActivityItem::Sessions,
            sidebar_visible: false,
            inspector_visible: false,
            focus_mode: FocusModeState::default(),
            pending_close: None,
            first_run_open: first_run,
            pending_dirty_close: None,
            pending_link_open: None,
            pending_paste: None,
            lsp: HashMap::new(),
            lsp_files: HashMap::new(),
            lsp_pending: HashSet::new(),
            lsp_diags: HashMap::new(),
            lsp_list_open: false,
            modifiers: keyboard::Modifiers::empty(),
            tab_mru: MruOrder::default(),
            tab_switcher: TabSwitcher::default(),
            ptys: HashMap::new(),
            terminals: HashMap::new(),
            session_status: HashMap::new(),
            pending_agent_input: HashMap::new(),
            remote_input: Default::default(),
            agent_usage: HashMap::new(),
            usage_readers: HashMap::new(),
            agent_run: None,
            agent_flow: None,
            voice_hold: None,
            voice_enable_sent: None,
            agent_launched_at: HashMap::new(),
            usage_polling: false,
            context_warned: HashSet::new(),
            session_titles: HashMap::new(),
            title_settle: Default::default(),
            session_shells: HashMap::new(),
            session_display_modes,
            session_inner_bounds: HashMap::new(),
            last_grid_size: GridSize::new(115, 36),
            window_size: Size::new(1280.0, 800.0),
            window_focused: true,
            main_window_id: None,
            window_hidden: false,
            deep_link_typed: HashMap::new(),
            detached: detached::DetachedWindows::default(),
            floating: floating::FloatingPanel::default(),
            window_maximized: false,
            title_clicks: ClickTracker::default(),
            title_drag: DragArm::default(),
            manual_resize: None,
            hovered_tab: None,
            hovered_sidebar_session: None,
            sidebar_menu_session: None,
            tab_rename: None,
            hovered_window_control: None,
            welcome_focus: 0,
            workspace_counter,
            session_counter,
            default_display_mode: DisplayMode::Blocks,
            block_notice: None,
            path_commands: None,
            pending_corrections: HashMap::new(),
            config_error_notice: None,
            broadcast_tab: None,
            update_available: None,
            update_download: None,
            update_phase: UpdatePhase::Idle,
            update_notice: None,
            update_notice_gen: 0,
            palette,
            detected_agents,
            custom_agent_paths: Vec::new(),
            agents_form: agents_settings::AgentsForm::default(),
            agent_trackers: HashMap::new(),
            notifier: crate::notify::Notifier::default(),
            agent_picker_open: false,
            agent_inbox_open: false,
            agent_picker_selected: initial_agent_sel,
            agent_picker_isolate: false,
            pulse_phase: false,
            settings_open: false,
            orchestrator_menu_open: false,
            orchestrator: {
                let mut st = OrchestratorState::default();
                st.load_history();
                st
            },
            settings_section: SettingsSection::default(),
            settings_query: String::new(),
            shortcut_recording: None,
            shortcut_notice: None,
            settings_font_input,
            settings_shell_input,
            settings_vault_input: String::new(),
            settings_vault_error: None,
            new_workspace_form_open: false,
            new_workspace_name_input: String::new(),
            new_workspace_path_input: String::new(),
            new_workspace_error: None,
            new_workspace_name_input_id: text_input::Id::unique(),
            link_detector,
            workspace_remotes: HashMap::new(),
            workspace_git_branches: HashMap::new(),
            active_link_context: WorkspaceLinkContext::default(),
            project_links_open: false,
            project_link_name_input: String::new(),
            project_link_url_input: String::new(),
            project_link_editing_id: None,
            project_link_error: None,
            azure_org_input: String::new(),
            azure_project_input: String::new(),
            pty_wakeup_tx: Arc::new(Mutex::new(None)),
            remote,
            scrollback_saved: HashMap::new(),
            bell_marks: HashSet::new(),
            closed_tabs: closed_tabs::ClosedStack::default(),
        };

        app.refresh_active_workspace_links_state();
        app.config.custom_agents =
            orbit_core::custom_agents::sanitize(std::mem::take(&mut app.config.custom_agents));
        app.refresh_custom_agents();
        app.reload_snippets(false);
        // Antes de reabrir as sessões: elas já nascem com o perfil de ambiente ativo.
        if let Some(warning) = app.apply_env_profile() {
            app.block_notice = Some(warning);
        }

        for item in pending_restores {
            match item.kind {
                SessionKind::Shell => {
                    app.init_session_runtime(item.session_id, item.cwd);
                    if !item.blocks.is_empty() {
                        if let Some(term) = app.terminals.get_mut(&item.session_id) {
                            term.restore_blocks(item.blocks);
                        }
                    }
                    app.restore_session_scrollback(item.session_id);
                }
                SessionKind::Agent => {
                    if let Some(custom) = item.custom_agent {
                        app.start_custom_agent_runtime(item.session_id, &custom, item.cwd);
                    } else {
                        app.restore_agent_runtime(item.session_id, item.agent_kind, item.cwd);
                    }
                }
            }
        }

        for (file_id, root) in restored_files {
            app.lsp_open_file(file_id, root);
        }
        let pdf_tasks: Vec<Task<Message>> = app
            .pdf_viewers
            .iter_mut()
            .map(|(id, viewer)| {
                let id = *id;
                viewer.start().map(move |msg| Message::Pdf(id, msg))
            })
            .collect();
        app.sync_terminal_focus();
        let mut startup_tasks = vec![
            Task::batch(pdf_tasks),
            app.spawn_background_decode_task(),
            window::open(crate::main_window_settings(app.window_transparent))
                .1
                .map(|id| Message::MainWindowResolved(Some(id))),
        ];
        if !cfg!(test) && std::env::var_os(crate::update_check::DISABLE_ENV).is_none() {
            startup_tasks.push(Self::update_check_task(false));
        }
        let startup_task = Task::batch(startup_tasks);
        (app, startup_task)
    }

    fn update_check_task(manual: bool) -> Task<Message> {
        Task::perform(crate::update_check::check_async(), move |status| {
            Message::UpdateChecked { manual, status }
        })
    }

    pub fn title(&self, window: window::Id) -> String {
        if let Some(title) = self.detached_title(window) {
            return title;
        }
        let ws_name = self.active_workspace().map(|w| w.name.as_str());
        let tab_title = if let Some(file_id) = self.active_file_id() {
            self.editors.get(&file_id).map(|doc| {
                if doc.is_dirty() {
                    format!("* {}", doc.file_name())
                } else {
                    doc.file_name()
                }
            })
        } else {
            self.active_session_id().and_then(|sid| {
                self.session_ref(sid)
                    .map(|s| self.session_display_title(sid, &s.title))
            })
        };
        format_window_title(ws_name, tab_title.as_deref())
    }

    pub fn theme(&self, _window: window::Id) -> Theme {
        theme::orbit_theme_from_tokens(&self.active_theme_id, self.active_tokens)
    }

    /// Fundo limpo da janela: transparente quando ela foi criada translucida, para a
    /// opacidade dos paineis deixar a area de trabalho aparecer.
    pub fn window_style(&self, theme: &Theme) -> iced::daemon::Appearance {
        use iced::daemon::DefaultStyle;
        let mut appearance = theme.default_style();
        if self.window_transparent && self.effective_window_opacity() < 1.0 {
            appearance.background_color = Color::TRANSPARENT;
        }
        appearance
    }

    fn view_window_opacity_row(
        &self,
        narrow: bool,
        density: DensityMetrics,
    ) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        if !WINDOW_OPACITY_SUPPORTED {
            return settings_ui::settings_row(
                tr("Opacidade da janela"),
                tr("Ainda não funciona no Windows: a biblioteca gráfica só desenha janelas opacas."),
                ui_text(tr("Indisponível"), tokens)
                    .size(12)
                    .color(tokens.text_muted)
                    .into(),
                narrow,
                density,
                tokens,
            );
        }
        let pct = self.config.window_opacity * 100.0;
        let hint = if self.config.window_opacity < 1.0 && !self.window_transparent {
            tr("Reinicie o Orbit para a janela ficar transparente.")
        } else {
            tr("Deixa a área de trabalho aparecer atrás do Orbit. No Linux, precisa de um compositor de janelas.")
        };
        let control = column![
            row![
                horizontal_space(),
                ui_text(format!("{pct:.0}%"), tokens)
                    .size(12)
                    .color(tokens.text_muted),
            ],
            iced::widget::slider(50.0..=100.0, pct, Message::SetWindowOpacity)
                .step(5.0_f32)
                .width(Length::Fill)
                .style(theme::settings_row_slider(tokens.accent)),
        ]
        .spacing(4)
        .width(Length::Fixed(180.0));
        settings_ui::settings_row(
            tr("Opacidade da janela"),
            hint,
            control.into(),
            narrow,
            density,
            tokens,
        )
    }

    /// Opacidade aplicada agora: so vale quando a janela foi criada transparente.
    fn effective_window_opacity(&self) -> f32 {
        if self.window_transparent {
            self.config.window_opacity
        } else {
            1.0
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let pty_sub = Subscription::run(pty_wakeup_stream);
        let event_sub = if self.detached.focused().is_some() {
            event::listen_with(detached::listen_detached_events)
        } else if self.tab_switcher.is_active() {
            event::listen_with(listen_tab_switcher_events)
        } else if self.pending_close.is_some() {
            event::listen_with(listen_close_guard_events)
        } else if self.pending_dirty_close.is_some() {
            event::listen_with(listen_dirty_close_events)
        } else if self.pending_link_open.is_some() {
            event::listen_with(listen_link_confirm_events)
        } else if self.pending_paste.is_some() {
            event::listen_with(listen_paste_guard_events)
        } else if self.first_run_open {
            event::listen_with(first_run::listen_first_run_events)
        } else if self.block_ai.is_open() {
            event::listen_with(listen_block_ai_events)
        } else if self.peek.is_open() {
            event::listen_with(listen_peek_events)
        } else if self.settings_open && self.shortcut_recording.is_some() {
            event::listen_with(listen_shortcut_recording_events)
        } else if self.settings_open {
            event::listen_with(listen_settings_events)
        } else if self.agent_run.is_some() {
            event::listen_with(listen_agent_run_events)
        } else if self.processes.is_open() {
            event::listen_with(listen_processes_events)
        } else if self.snippet_runner.is_open() {
            event::listen_with(listen_snippet_events)
        } else if self.git.is_open() {
            event::listen_with(listen_git_events)
        } else if self.git_view.has_dialog() && self.git_tab_active() {
            event::listen_with(listen_git_view_dialog_events)
        } else if self.history.is_open() {
            event::listen_with(listen_history_events)
        } else if self.block_filter.is_open() {
            event::listen_with(listen_block_filter_events)
        } else if self.global.is_open() {
            event::listen_with(listen_global_events)
        } else if self.docker.is_open() {
            event::listen_with(listen_docker_events)
        } else if self.agent_options.is_open() {
            event::listen_with(listen_agent_options_events)
        } else if self.azure.is_open() {
            event::listen_with(listen_azure_events)
        } else if self.project_links_open {
            event::listen_with(listen_project_links_events)
        } else if self.agent_picker_open {
            event::listen_with(listen_agent_picker_events)
        } else if self.agent_inbox_open {
            event::listen_with(listen_agent_inbox_events)
        } else if self.file_finder.is_open() {
            event::listen_with(listen_file_finder_events)
        } else if self.palette.is_open() {
            event::listen_with(listen_palette_events)
        } else if self.explorer.has_inline_action() {
            event::listen_with(listen_explorer_inline_events)
        } else if self.active_editor().is_some_and(|d| d.find_open) {
            event::listen_with(listen_editor_find_events)
        } else if self.quick_select_open() {
            event::listen_with(listen_quick_select_events)
        } else if self.terminal_search_open() {
            event::listen_with(listen_terminal_search_events)
        } else if self.tab_rename.is_some() {
            event::listen_with(listen_tab_rename_events)
        } else if self.welcome_visible() {
            event::listen_with(listen_welcome_events)
        } else {
            event::listen_with(listen_app_events)
        };
        let theme_watch_sub =
            iced::time::every(StdDuration::from_millis(1000)).map(|_| Message::ThemeWatchTick);

        let config_watch_sub =
            iced::time::every(StdDuration::from_millis(200)).map(|_| Message::ConfigWatchTick);

        let mut subs = vec![pty_sub, event_sub, theme_watch_sub, config_watch_sub];
        if self.floating.tracks_pointer() {
            subs.push(event::listen_with(floating::listen_float_pointer));
        }
        if self.config.theme.is_system() {
            subs.push(
                iced::time::every(StdDuration::from_secs(3)).map(|_| Message::SystemThemeTick),
            );
        }
        if self.has_usage_tracked_session() {
            subs.push(iced::time::every(AGENT_USAGE_INTERVAL).map(|_| Message::AgentUsageTick));
        }
        if self.tab_switcher.is_active() && !self.tab_switcher.is_visible() {
            subs.push(
                iced::time::every(StdDuration::from_millis(30)).map(|_| Message::TabSwitcherTick),
            );
        }
        if self.needs_agent_tick() {
            subs.push(
                iced::time::every(StdDuration::from_millis(500)).map(|_| Message::AgentStatusTick),
            );
        }
        if self.config.cursor_blink {
            subs.push(
                iced::time::every(StdDuration::from_millis(530)).map(|_| Message::CursorBlinkTick),
            );
        }
        if self.agent_run.is_some() {
            subs.push(iced::time::every(AGENT_RUN_INTERVAL).map(|_| Message::AgentRunTick));
        }
        if self.agent_flow_shown() {
            subs.push(iced::time::every(AGENT_FLOW_INTERVAL).map(|_| Message::AgentFlowTick));
        }
        if self.processes.is_open() && process_panel::SUPPORTED {
            // Apenas drena o canal da thread de coleta (a coleta em si ocorre a cada 2 s).
            subs.push(
                iced::time::every(StdDuration::from_millis(500)).map(|_| Message::ProcessesTick),
            );
        }
        if self.git.is_open() {
            subs.push(
                iced::time::every(git_panel::REFRESH_INTERVAL)
                    .map(|_| Message::Git(git_panel::Msg::Tick)),
            );
        }
        if self.git_tab_active() {
            subs.push(
                iced::time::every(git_view::REFRESH_INTERVAL)
                    .map(|_| Message::GitView(git_view::Msg::Tick)),
            );
        }
        if self.docker.is_open() {
            subs.push(
                iced::time::every(docker_panel::REFRESH_INTERVAL)
                    .map(|_| Message::Docker(docker_panel::Msg::Tick)),
            );
        }
        if self.git_blame.enabled() && self.active_editor().is_some() {
            subs.push(
                iced::time::every(StdDuration::from_millis(500)).map(|_| Message::GitBlameTick),
            );
        }
        if !self.lsp_files.is_empty() {
            subs.push(iced::time::every(StdDuration::from_millis(500)).map(|_| Message::LspTick));
        }
        if !self.title_settle.is_empty() {
            subs.push(
                iced::time::every(crate::title_settle::TICK).map(|_| Message::TitleSettleTick),
            );
        }
        if self.config.restore_scrollback && !self.terminals.is_empty() {
            subs.push(
                iced::time::every(SCROLLBACK_SAVE_INTERVAL).map(|_| Message::SaveScrollbackTick),
            );
        }
        if self.native_browser.is_running() {
            subs.push(
                iced::time::every(StdDuration::from_millis(250))
                    .map(|_| Message::BrowserEventsTick),
            );
        }
        if self.native_browser.is_embedded() {
            subs.push(event::listen_with(listen_browser_focus_events));
        }
        if self.orchestrator.is_active() {
            subs.push(
                iced::time::every(StdDuration::from_millis(120)).map(|_| Message::OrchestratorTick),
            );
        }
        subs.push(self.remote.subscription().map(Message::Remote));
        subs.push(
            iced::time::every(StdDuration::from_secs(60)).map(|_| Message::CompactIdleScrollback),
        );
        subs.push(
            crate::global_hotkey::subscription(self.config.global_hotkey)
                .map(Message::GlobalHotkey),
        );
        if self.config.url_scheme {
            subs.push(
                crate::deep_link::subscription(self.storage.config_dir().to_path_buf())
                    .map(Message::DeepLink),
            );
        }
        if self.manual_resize.is_some() {
            subs.push(event::listen_with(listen_manual_resize_events));
        }
        if self.title_drag.is_armed() {
            subs.push(event::listen_with(listen_title_drag_events));
        }
        if self.explorer_hover_row.is_some() && self.explorer_hover_left.is_none() {
            subs.push(event::listen_with(listen_explorer_press_events));
        }
        if self
            .explorer_drag
            .as_ref()
            .is_some_and(drop_paths::ExplorerDrag::is_dragging)
        {
            subs.push(event::listen_with(listen_explorer_drag_events));
        }
        Subscription::batch(subs)
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SelectWorkspace(workspace_id) => {
                if let Some(cwd) = self
                    .workspaces
                    .iter()
                    .find(|w| w.id == workspace_id)
                    .map(|w| w.cwd.clone())
                {
                    self.active_workspace = workspace_id;
                    if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == workspace_id) {
                        ws.last_opened_at = Some(Utc::now());
                    }
                    self.palette.set_workspace_root(cwd.clone());
                    self.explorer.set_root(cwd);
                    self.refresh_active_workspace_links_state();
                    self.sync_active_tool_tab();
                    self.acknowledge_focused_agent();
                    self.sync_terminal_focus();
                    self.persist_state();
                    return self.sync_git_view();
                }
            }
            Message::WelcomeMoveFocus(delta) => {
                const WELCOME_ACTIONS: isize = 3;
                self.welcome_focus =
                    ((self.welcome_focus as isize + delta).rem_euclid(WELCOME_ACTIONS)) as usize;
            }
            Message::WelcomeActivate => {
                let message = match self.welcome_focus {
                    0 => Message::BrowseNewWorkspaceFolder(true),
                    1 => Message::NewTab,
                    _ => Message::OpenAgentPicker,
                };
                return self.update(message);
            }
            Message::ToggleNewWorkspaceForm => {
                self.active_activity = ActivityItem::Sessions;
                self.sidebar_visible = true;
                if self.new_workspace_form_open {
                    self.close_new_workspace_form();
                } else {
                    return self.open_new_workspace_form();
                }
            }
            Message::CancelNewWorkspaceForm => {
                self.close_new_workspace_form();
            }
            Message::NewWorkspaceNameChanged(name) => {
                self.new_workspace_name_input = name;
                self.new_workspace_error = None;
            }
            Message::NewWorkspacePathChanged(path) => {
                self.new_workspace_path_input = path;
                self.new_workspace_error = None;
            }
            Message::BrowseNewWorkspaceFolder(create) => {
                return self.browse_new_workspace_folder(create);
            }
            Message::NewWorkspaceFolderPicked(Some(path), create) => {
                self.new_workspace_path_input = path.display().to_string();
                self.new_workspace_error = None;
                if create {
                    self.confirm_new_workspace();
                }
            }
            Message::NewWorkspaceFolderPicked(None, _) => {}
            Message::ConfirmNewWorkspace => {
                self.confirm_new_workspace();
            }
            Message::RemoveWorkspace(workspace_id) => {
                self.remove_workspace(workspace_id);
            }
            Message::CloseSession(session_id) => {
                self.sidebar_menu_session = None;
                self.close_session_from_sidebar(session_id);
            }
            Message::SidebarSessionHover(session) => {
                self.hovered_sidebar_session = session;
                if self.sidebar_menu_session != session {
                    self.sidebar_menu_session = None;
                }
            }
            Message::SidebarSessionMenu(session_id) => {
                self.sidebar_menu_session = if self.sidebar_menu_session == Some(session_id) {
                    None
                } else {
                    Some(session_id)
                };
            }
            Message::SelectSession(session_id) => {
                self.sidebar_menu_session = None;
                if let Some(tabs) = self.active_tabs_mut() {
                    tabs.focus_session(session_id);
                }
                self.acknowledge_focused_agent();
                self.sync_terminal_focus();
                self.persist_state();
            }
            Message::NewSession(kind) => match kind {
                SessionKind::Shell => self.open_new_tab(SessionKind::Shell),
                SessionKind::Agent => self.open_agent_picker(),
            },
            Message::NewTab => {
                self.open_new_tab(SessionKind::Shell);
            }
            Message::TabSwitcherTick => {
                self.tab_switcher.tick(Instant::now());
                self.sync_terminal_focus();
            }
            Message::TabSwitcherStep(backwards) => self.tab_switcher.step(backwards),
            Message::TabSwitcherCancel => {
                self.tab_switcher.cancel();
                self.sync_terminal_focus();
            }
            Message::TabSwitcherRelease => {
                self.modifiers = keyboard::Modifiers::empty();
                return self.finish_tab_switcher();
            }
            Message::TabSwitcherPick(tab_id) => {
                self.tab_switcher.select(tab_id);
                return self.finish_tab_switcher();
            }
            Message::SelectTab(tab_id) => {
                if let Some(tabs) = self.active_tabs_mut() {
                    tabs.select_tab(tab_id);
                }
                self.sync_active_tool_tab();
                self.acknowledge_focused_agent();
                self.sync_terminal_focus();
                self.persist_state();
                if self.active_file_id().is_some() {
                    return focus_code_editor();
                }
                if self.git_view.needs_repo() {
                    return self.sync_git_view();
                }
            }
            Message::CloseTab(tab_id) => {
                self.request_close_tab(tab_id);
            }
            Message::FocusPane(pane) => {
                self.floating.set_focused(false);
                if let Some(tabs) = self.active_tabs_mut() {
                    tabs.focus_pane(pane);
                }
                self.acknowledge_focused_agent();
                self.sync_terminal_focus();
                self.persist_state();
            }
            Message::HoverPane(pane) => {
                let already_focused = self
                    .active_tab()
                    .and_then(|tab| tab.terminal_parts())
                    .is_some_and(|(_, focused_pane, _)| focused_pane == pane);
                if hover_focus_allowed(
                    self.config.focus_follows_mouse,
                    self.window_focused,
                    self.input_overlay_active(),
                    already_focused,
                ) {
                    if let Some(tabs) = self.active_tabs_mut() {
                        tabs.focus_pane(pane);
                    }
                    self.acknowledge_focused_agent();
                    self.sync_terminal_focus();
                    self.persist_state();
                }
            }
            Message::ResizePane(event) => {
                if let Some(tabs) = self.active_tabs_mut() {
                    tabs.resize_pane(event);
                }
                self.persist_state();
            }
            Message::TabRenameChanged(value) => {
                if let Some((_, draft)) = self.tab_rename.as_mut() {
                    *draft = value;
                }
            }
            Message::TabRenameConfirm => {
                if let Some((tab_id, draft)) = self.tab_rename.take() {
                    let renamed = self
                        .workspace_tabs
                        .values_mut()
                        .find_map(|tabs| tabs.tab_mut_by_id(tab_id))
                        .map(|tab| tab.set_custom_title(&draft))
                        .is_some();
                    if renamed {
                        self.persist_state();
                    }
                }
                self.sync_terminal_focus();
            }
            Message::TabRenameCancel => {
                self.tab_rename = None;
                self.sync_terminal_focus();
            }
            Message::ClosePane(pane) => {
                self.close_pane(pane);
            }
            // Ctrl+Tab segurado: alternador das abas recentes (com remapeamento sem Ctrl,
            // segue a troca em sequencia).
            Message::Shortcut(shortcut @ (AppShortcut::NextTab | AppShortcut::PrevTab))
                if self.modifiers.control() =>
            {
                return self.press_tab_switcher(shortcut == AppShortcut::PrevTab);
            }
            Message::Shortcut(shortcut) => {
                return self.handle_shortcut(shortcut);
            }
            Message::ExecuteCommand(command) => {
                return self.execute_command(command);
            }
            Message::SnippetRunner(msg) => {
                let outcome = self.snippet_runner.update(msg);
                return self.apply_snippet_outcome(outcome);
            }
            Message::PaletteOpen => {
                self.refresh_ssh_targets();
                self.reload_snippets(true);
                self.agent_picker_open = false;
                self.close_settings();
                self.file_finder.close();
                self.clear_theme_preview();
                self.palette.open();
                self.sync_terminal_focus();
                let index = self.index_palette_files();
                return Task::batch([text_input::focus(self.palette.input_id()), index]);
            }
            Message::PaletteEscape => {
                if !self.palette.leave_file_actions() {
                    return self.update(Message::PaletteClose);
                }
            }
            Message::PaletteFileActionsEnter => {
                if self.palette.enter_file_actions() {
                    if let Some(target) = self.palette.file_action_target() {
                        let path = target.path.clone();
                        let Some(root) = self.active_workspace_root() else {
                            return Task::none();
                        };
                        return Task::perform(
                            async move {
                                let probe = path.clone();
                                let changed = git_panel::run_blocking(move || {
                                    let file = dunce::canonicalize(&probe).unwrap_or(probe);
                                    crate::explorer::load_git_status(&root).contains_key(&file)
                                })
                                .await
                                .unwrap_or(false);
                                (path, changed)
                            },
                            |(path, changed)| Message::PaletteFileChanged(path, changed),
                        );
                    }
                }
            }
            Message::PaletteFileActionsLeave => {
                self.palette.leave_file_actions();
            }
            Message::PaletteFileChanged(path, changed) => {
                self.palette.set_file_action_changed(&path, changed);
            }
            Message::PaletteFilesIndexed(root, files) => {
                self.palette.set_workspace_files(&root, files);
            }
            Message::PaletteClose => {
                self.palette.close();
                self.clear_theme_preview();
                self.sync_terminal_focus();
                if self.active_file_id().is_some() {
                    return focus_code_editor();
                }
            }
            Message::PaletteQueryChanged(query) => {
                self.palette.set_query(query);
                self.sync_palette_theme_preview();
            }
            Message::PaletteMoveSelection(delta) => {
                self.palette.move_selection(delta);
                self.sync_palette_theme_preview();
            }
            Message::PaletteExecuteSelected => {
                if let Some(command) = self.palette.selected_command() {
                    return self.execute_command(command);
                }
                self.palette.close();
                self.clear_theme_preview();
                self.sync_terminal_focus();
            }
            Message::WindowFocusChanged(window, focused) => {
                if self.detached.set_focused(window, focused) {
                    self.sync_terminal_focus();
                    return Task::none();
                }
                self.window_focused = focused;
                if !focused && self.theme_compare.reset() {
                    self.sync_active_theme_live();
                }
                if focused {
                    self.window_hidden = false;
                }
                if !focused {
                    self.modifiers = keyboard::Modifiers::empty();
                    self.tab_switcher.cancel();
                }
                self.sync_terminal_focus();
            }
            Message::WindowResized(window, size) => {
                if self.detached.get(window).is_some() {
                    return Task::none();
                }
                self.window_size = size;
                let maximized_query = self.main_window_id.map_or_else(Task::none, |id| {
                    window::get_maximized(id).map(Message::WindowMaximizedChanged)
                });
                if self
                    .background_image
                    .record_window_resize(size, &self.config.background)
                {
                    return Task::batch([self.spawn_background_decode_task(), maximized_query]);
                }
                return maximized_query;
            }
            Message::MainWindowResolved(id) => {
                self.main_window_id = id;
                if let Some(id) = id {
                    let browser =
                        crate::browser::parent_window_task(id).map(Message::BrowserParentWindow);
                    return match crate::deep_link::take_pending() {
                        Some(link) => Task::batch([browser, self.handle_deep_link(&link)]),
                        None => browser,
                    };
                }
            }
            Message::TitleBarPressed => {
                let Some(id) = self.main_window_id else {
                    return Task::none();
                };
                if self.title_clicks.register(Instant::now()) {
                    self.title_drag.disarm();
                    return window::toggle_maximize(id);
                }
                self.title_drag.arm();
            }
            Message::TitleBarPointerMoved => {
                if self.title_drag.take_on_motion() {
                    if let Some(id) = self.main_window_id {
                        return window::drag(id);
                    }
                }
            }
            Message::TitleBarReleased => {
                self.title_drag.disarm();
            }
            Message::WindowMinimize => {
                self.hovered_window_control = None;
                if let Some(id) = self.main_window_id {
                    return window::minimize(id, true);
                }
            }
            Message::WindowToggleMaximize => {
                if let Some(id) = self.main_window_id {
                    return window::toggle_maximize(id);
                }
            }
            Message::WindowCloseButton => {
                if let Some(id) = self.main_window_id {
                    return self.update(Message::WindowCloseRequested(id));
                }
            }
            Message::WindowMaximizedChanged(maximized) => {
                self.window_maximized = maximized;
            }
            Message::WindowControlHover(control) => {
                self.hovered_window_control = control;
            }
            Message::WindowResizeStart(edge) => {
                if let Some(id) = self.main_window_id {
                    return window::run_with_handle(id, move |handle| {
                        window_chrome::begin_native_resize(handle, edge)
                    })
                    .map(move |native| {
                        if native {
                            Message::Noop
                        } else {
                            Message::ManualResizeBegin(edge)
                        }
                    });
                }
            }
            Message::ManualResizeBegin(edge) => {
                if let Some(id) = self.main_window_id {
                    return window::get_position(id).then(move |pos| {
                        window::get_size(id)
                            .map(move |size| Message::ManualResizeReady(edge, pos, size))
                    });
                }
            }
            Message::ManualResizeReady(edge, pos, size) => {
                self.manual_resize = Some(ResizeSession::new(
                    edge,
                    pos.unwrap_or(iced::Point::ORIGIN),
                    size,
                ));
            }
            Message::ManualResizeMove(cursor) => {
                let (Some(id), Some(session)) = (self.main_window_id, self.manual_resize.as_mut())
                else {
                    return Task::none();
                };
                let before = session.current_pos;
                if let Some((pos, size)) = session.update(cursor, window_chrome::MIN_WINDOW_SIZE) {
                    let resize = window::resize(id, size);
                    if pos != before {
                        return Task::batch([window::move_to(id, pos), resize]);
                    }
                    return resize;
                }
            }
            Message::ManualResizeEnd => {
                self.manual_resize = None;
            }
            Message::TabHover(tab) => {
                self.hovered_tab = tab;
            }
            Message::SetAccent(accent) => {
                self.config.accent = accent;
                self.config = std::mem::take(&mut self.config).sanitized();
                self.persist_config();
                self.apply_config_live(false);
            }
            Message::ToggleOrchestratorMenu => {
                self.orchestrator_menu_open = !self.orchestrator_menu_open;
            }
            Message::OrchestratorProviderSelected(id) => {
                self.orchestrator_menu_open = false;
                let known = orchestrator_providers(&self.detected_agents)
                    .into_iter()
                    .any(|p| p.id == id && p.available);
                if known && self.config.orchestrator_provider.as_deref() != Some(id.as_str()) {
                    self.config.orchestrator_provider = Some(id);
                    self.persist_config();
                }
            }
            Message::OrchestratorSetMode(mode) => {
                if !self.orchestrator.is_active() && self.config.orchestrator_mode != mode {
                    self.config.orchestrator_mode = mode;
                    self.persist_config();
                }
            }
            Message::OrchestratorAdvisorEdit(edit) => {
                let mut settings = self.advisor_settings();
                crate::advisor_settings::apply(&mut settings, edit);
                self.config.orchestrator_advisor = Some(settings);
                self.persist_config();
            }
            Message::OrchestratorOpenSettings => {
                self.settings_open = true;
                self.settings_section = SettingsSection::Orchestrator;
                self.sync_terminal_focus();
            }
            Message::OrchestratorProfileProvider(tier, pick) => {
                let mut profile = self.manual_profile();
                profile.set(
                    tier,
                    ManualEntry::new(pick.kind, &orbit_core::model_for(pick.kind, tier)),
                );
                self.config.orchestrator_manual_profile = Some(profile);
                self.persist_config();
            }
            Message::OrchestratorProfileModel(tier, model) => {
                let mut profile = self.manual_profile();
                let provider = profile.entry(tier).provider.clone();
                profile.set(
                    tier,
                    ManualEntry {
                        provider,
                        model: model.model,
                        effort: model.effort,
                    },
                );
                self.config.orchestrator_manual_profile = Some(profile);
                self.persist_config();
            }
            Message::OrchestratorOverrideProvider(id, pick) => {
                if let Some(tier) = self.orchestrator.subtask_tier(&id) {
                    let entry =
                        ManualEntry::new(pick.kind, &orbit_core::model_for(pick.kind, tier));
                    self.orchestrator.set_override(&id, entry);
                }
            }
            Message::OrchestratorOverrideModel(id, model) => {
                if let Some(tier) = self.orchestrator.subtask_tier(&id) {
                    let kind = self
                        .orchestrator
                        .cfg
                        .as_ref()
                        .map(|c| c.resolve_model(&id, tier).0);
                    if let Some(kind) = kind {
                        self.orchestrator
                            .set_override(&id, ManualEntry::new(kind, &model));
                    }
                }
            }
            Message::OrchestratorOverrideClear(id) => {
                self.orchestrator.clear_override(&id);
            }
            Message::OrchestratorConfirm => {
                self.orchestrator.confirm_run();
            }
            Message::OrchestratorTaskInput(value) => {
                self.orchestrator.task_input = value;
            }
            Message::OrchestratorStart => {
                let task = self.orchestrator.task_input.trim().to_string();
                if task.is_empty() || self.orchestrator.is_active() {
                    return Task::none();
                }
                let providers = orchestrator_providers(&self.detected_agents);
                let active = resolve_active_provider(
                    &providers,
                    self.config.orchestrator_provider.as_deref(),
                )
                .cloned();
                let cwd = self
                    .active_workspace()
                    .map(|w| w.cwd.clone())
                    .or_else(|| std::env::current_dir().ok())
                    .unwrap_or_else(|| PathBuf::from("."));
                if let Some(mut cfg) = RunnerConfig::resolve(active.as_ref(), cwd) {
                    if self.config.orchestrator_mode == OrchestratorMode::Manual {
                        let profile = self
                            .config
                            .orchestrator_manual_profile
                            .clone()
                            .unwrap_or_else(|| ManualProfile::default_for(cfg.kind));
                        cfg = cfg.with_manual(profile, &providers);
                    } else if self.config.orchestrator_mode == OrchestratorMode::Advisor {
                        let settings = self
                            .config
                            .orchestrator_advisor
                            .clone()
                            .unwrap_or_else(|| AdvisorSettings::default_for(cfg.kind));
                        cfg = cfg.with_advisor(settings, &providers);
                    }
                    let vaults = self.active_linked_vaults();
                    if !vaults.is_empty() {
                        let name = self
                            .active_workspace()
                            .map(|w| w.name.clone())
                            .unwrap_or_default();
                        let context = build_ai_vault_context(&vaults, &name, Some(&task), 6000);
                        cfg = cfg.with_vault_context(context, vaults);
                    }
                    self.orchestrator.start(cfg, task, providers);
                }
            }
            Message::OrchestratorTick => {
                self.orchestrator.poll(Instant::now());
            }
            Message::OrchestratorSelect(id) => {
                self.orchestrator.selected = Some(id);
            }
            Message::OrchestratorGraphView(v) => {
                self.orchestrator.graph_view = v;
            }
            Message::OrchestratorStop => {
                self.orchestrator.stop();
            }
            Message::OrchestratorRerun => {
                if self.orchestrator.is_viewing() {
                    // Past run: dispatch a fresh run with the same task.
                    self.orchestrator.task_input = self.orchestrator.task.clone();
                    return self.update(Message::OrchestratorStart);
                }
                if !self.orchestrator.is_active() {
                    self.orchestrator.rerun();
                }
            }
            Message::OrchestratorStopNode(id) => {
                self.orchestrator.stop_node(&id);
            }
            Message::OrchestratorRerunNode(id) => {
                self.orchestrator.rerun_node(&id);
            }
            Message::OrchestratorOpenRun(id) => {
                if let Some(rec) = self
                    .orchestrator
                    .history
                    .iter()
                    .find(|r| r.id == id)
                    .cloned()
                {
                    self.orchestrator.open_record(&rec, Instant::now());
                }
            }
            Message::OrchestratorNew => {
                self.orchestrator.reset();
            }
            Message::OrchestratorSummaryAction(action) => {
                // Read-only: allow selection/scroll, never edits.
                if !action.is_edit() {
                    self.orchestrator.summary_content.perform(action);
                }
            }
            Message::SetBlockDensity(density) => {
                if self.config.block_density != density {
                    self.config.block_density = density;
                    self.persist_config();
                    self.apply_config_live(true);
                }
            }
            Message::SetInheritCwdNewTab(on) => {
                if self.config.inherit_cwd_new_tab != on {
                    self.config.inherit_cwd_new_tab = on;
                    self.persist_config();
                }
            }
            Message::SetNotifyLongCommands(on) => {
                if self.config.notify_long_commands != on {
                    self.config.notify_long_commands = on;
                    self.persist_config();
                }
            }
            Message::SetNotifyAgentEvents(on) => {
                if self.config.notify_agent_events != on {
                    self.config.notify_agent_events = on;
                    self.persist_config();
                }
            }
            Message::SetTerminalBell(mode) => {
                if self.config.terminal_bell != mode {
                    self.config.terminal_bell = mode;
                    if mode == orbit_core::TerminalBell::Off {
                        self.bell_marks.clear();
                    }
                    self.persist_config();
                }
            }
            Message::CompactIdleScrollback => {
                self.compact_idle_scrollback();
                return self.expire_remote_shares();
            }
            Message::OpenFullScrollback(sid) => return self.open_full_scrollback(sid),
            Message::SetGlobalHotkey(on) => {
                if self.config.global_hotkey != on {
                    self.config.global_hotkey = on;
                    self.persist_config();
                }
            }
            Message::GlobalHotkey(event) => return self.handle_global_hotkey(event),
            Message::SetUrlScheme(on) => {
                if self.config.url_scheme != on {
                    match crate::deep_link::set_registered(on) {
                        Ok(()) => {
                            self.config.url_scheme = on;
                            self.persist_config();
                        }
                        Err(err) => {
                            self.block_notice = Some(trf(
                                "Não foi possível registrar os endereços orbit://: {err}",
                                &[("err", &err)],
                            ));
                        }
                    }
                }
            }
            Message::DeepLink(raw) => return self.handle_deep_link(&raw),
            Message::DeepLinkType(session_id) => self.type_deep_link_text(session_id),
            Message::SetKeepAwake(mode) => {
                if self.config.keep_awake != mode {
                    self.config.keep_awake = mode;
                    self.persist_config();
                    self.refresh_keep_awake();
                }
            }
            Message::SetCursorStyle(style) => {
                if self.config.cursor_style != style {
                    self.config.cursor_style = style;
                    self.cursor_blink_visible = true;
                    self.persist_config();
                    self.apply_config_live(false);
                }
            }
            Message::SetFontLigatures(on) => {
                if self.config.font_ligatures != on {
                    self.config.font_ligatures = on;
                    self.persist_config();
                    self.apply_config_live(false);
                }
            }
            Message::SetCursorBlink(on) => {
                if self.config.cursor_blink != on {
                    self.config.cursor_blink = on;
                    self.cursor_blink_visible = true;
                    self.persist_config();
                    self.apply_config_live(false);
                }
            }
            Message::SetPasteConfirm(mode) => {
                if self.config.paste_confirm != mode {
                    self.config.paste_confirm = mode;
                    self.persist_config();
                }
            }
            Message::SetFocusFollowsMouse(on) => {
                if self.config.focus_follows_mouse != on {
                    self.config.focus_follows_mouse = on;
                    self.persist_config();
                }
            }
            Message::SetKittyKeyboard(on) => {
                if self.config.kitty_keyboard != on {
                    self.config.kitty_keyboard = on;
                    self.persist_config();
                    self.apply_config_live(false);
                }
            }
            Message::CursorBlinkTick => {
                if self.config.cursor_blink {
                    self.cursor_blink_visible = !self.cursor_blink_visible;
                    for term in self.terminals.values_mut() {
                        term.invalidate_cache();
                    }
                }
            }
            Message::TestNotification => {
                crate::notify::deliver(crate::notify::sample());
            }
            Message::SetRestoreScrollback(on) => {
                if self.config.restore_scrollback != on {
                    self.config.restore_scrollback = on;
                    self.persist_config();
                    if on {
                        self.save_scrollbacks(false);
                    } else {
                        self.scrollback_saved.clear();
                        let _ = self.storage.clear_scrollbacks();
                    }
                }
            }
            Message::SaveScrollbackTick => self.save_scrollbacks(true),
            Message::TitleSettleTick => self.apply_settled_titles(),
            Message::SetInheritCwdSplit(on) => {
                if self.config.inherit_cwd_split != on {
                    self.config.inherit_cwd_split = on;
                    self.persist_config();
                }
            }
            Message::SetVerticalTabs(on) => {
                if self.config.vertical_tabs != on {
                    self.config.vertical_tabs = on;
                    self.persist_config();
                }
            }
            Message::SetPanels(panels) => {
                if self.config.panels != panels {
                    self.config.panels = panels;
                    self.palette.set_panels(panels);
                    self.persist_config();
                }
            }
            Message::SetUiLanguage(language) => {
                if self.config.language != language {
                    self.config.language = language;
                    crate::i18n::apply_preference(language);
                    self.persist_config();
                }
            }
            Message::SetComposerVim(on) => {
                if self.config.composer_vim != on {
                    self.config.composer_vim = on;
                    self.persist_config();
                    self.composer.vim = composer_vim::VimState::default();
                }
            }
            Message::SetCommandCorrections(on) => {
                if self.config.command_corrections != on {
                    self.config.command_corrections = on;
                    self.persist_config();
                    if !on {
                        self.pending_corrections.clear();
                    }
                }
            }
            Message::SetWindowOpacity(pct) => {
                let next = orbit_core::clamp_window_opacity(pct.round() / 100.0);
                if (self.config.window_opacity - next).abs() > f32::EPSILON {
                    self.config.window_opacity = next;
                    self.persist_config();
                    self.apply_config_live(false);
                }
            }
            Message::SetPromptSuggestions(on) => {
                if self.config.prompt_suggestions != on {
                    self.config.prompt_suggestions = on;
                    self.persist_config();
                    if !on {
                        for term in self.terminals.values_mut() {
                            term.set_ghost_suggestion(None);
                        }
                    }
                }
            }
            Message::SetPromptNaturalLanguage(on) => {
                if self.config.prompt_natural_language != on {
                    self.config.prompt_natural_language = on;
                    self.persist_config();
                }
            }
            Message::SetStickyCommandHeader(on) => {
                if self.config.sticky_command_header != on {
                    self.config.sticky_command_header = on;
                    self.persist_config();
                    self.apply_config_live(false);
                }
            }
            Message::SetPromptChips(on) => {
                if self.config.prompt_chips != on {
                    self.config.prompt_chips = on;
                    self.persist_config();
                    self.apply_config_live(false);
                    self.refresh_all_prompt_chips();
                }
            }
            Message::SetHideSecretsOnScreen(on) => {
                if self.config.hide_secrets_on_screen != on {
                    self.config.hide_secrets_on_screen = on;
                    self.persist_config();
                    self.apply_config_live(false);
                }
            }
            Message::SetAlwaysShowBlockActions(on) => {
                if self.config.always_show_block_actions != on {
                    self.config.always_show_block_actions = on;
                    self.persist_config();
                    self.apply_config_live(false);
                }
            }
            Message::WindowCloseRequested(window_id) => {
                if self.detached.get(window_id).is_some() {
                    return self.reattach_window(window_id);
                }
                if self.pending_close.is_none() && self.pending_dirty_close.is_none() {
                    let candidates = self.window_close_candidates();
                    let affected =
                        close_guard::affected(self.config.close_confirm, &candidates, true);
                    if !affected.is_empty() {
                        self.pending_close = Some(close_guard::PendingClose {
                            target: close_guard::Target::Window(window_id),
                            affected,
                        });
                        self.sync_terminal_focus();
                        return Task::none();
                    }
                }
                return self.close_window_checking_dirty(window_id);
            }
            Message::CloseGuard(choice) => {
                let Some(pending) = self.pending_close.take() else {
                    return Task::none();
                };
                if choice == CloseChoice::Proceed {
                    match pending.target {
                        close_guard::Target::Tab(tab_id) => self.close_tab_checking_dirty(tab_id),
                        close_guard::Target::Pane(None) => self.close_focused_pane_now(),
                        close_guard::Target::Pane(Some(pane)) => self.close_pane_now(pane),
                        close_guard::Target::Window(window_id) => {
                            return self.close_window_checking_dirty(window_id);
                        }
                    }
                }
                self.sync_terminal_focus();
                if self.active_file_id().is_some() {
                    return focus_code_editor();
                }
            }
            Message::SetCloseConfirm(mode) => {
                if self.config.close_confirm != mode {
                    self.config.close_confirm = mode;
                    self.persist_config();
                }
            }
            Message::Noop => {}
            Message::OpenSettings => {
                return self.open_settings();
            }
            Message::OpenSettingsNotes => {
                let task = self.open_settings();
                self.settings_section = SettingsSection::Notes;
                return task;
            }
            Message::SettingsSelectSection(section) => {
                self.settings_section = section;
                self.settings_query.clear();
                self.shortcut_recording = None;
                self.shortcut_notice = None;
            }
            Message::ShortcutSettings(msg) => self.handle_shortcut_settings(msg),
            Message::SettingsQuery(query) => self.settings_query = query,
            Message::SettingsQuerySubmit => {
                if let Some(first) =
                    settings_ui::search(SETTINGS_INDEX, &self.settings_query).first()
                {
                    self.settings_section = first.section;
                    self.settings_query.clear();
                }
            }
            Message::CloseSettings => {
                self.close_settings();
            }
            Message::SettingsEscape => {
                if !self.settings_query.is_empty() {
                    self.settings_query.clear();
                } else if !self.theme_editor.handle_escape() {
                    self.close_settings();
                }
            }
            Message::SelectTheme(theme_id) => {
                self.select_theme(&theme_id);
            }
            Message::PreviewThemeEnter(theme_id) => {
                if self.theme_compare.hover_enter(&theme_id) {
                    self.sync_active_theme_live();
                }
                if !self.theme_editor.has_live_draft() {
                    self.preview_theme_id = Some(theme_id);
                    self.sync_active_theme_live();
                }
            }
            Message::PreviewThemeExit(theme_id) => {
                if self.theme_compare.hover_exit(&theme_id) {
                    self.sync_active_theme_live();
                }
                if self.preview_theme_id.as_deref() == Some(theme_id.as_str()) {
                    self.preview_theme_id = None;
                    self.sync_active_theme_live();
                }
            }
            Message::ReloadThemesNow => {
                self.reload_themes_from_disk();
            }
            Message::ThemeCompareModifiers(modifiers) => {
                self.modifiers = modifiers;
                if self.theme_compare.set_alt(modifiers.alt()) {
                    self.sync_active_theme_live();
                }
            }
            Message::ThemeCompareHold => {
                if self.theme_compare.press() {
                    self.sync_active_theme_live();
                }
            }
            Message::ThemeCompareRelease => {
                if self.theme_compare.release() {
                    self.sync_active_theme_live();
                }
            }
            Message::SystemThemeTick => {
                if self.config.theme.is_system() {
                    return Task::perform(async { orbit_core::system_prefers_dark() }, |dark| {
                        Message::SystemThemeDetected(dark)
                    });
                }
            }
            Message::SystemThemeDetected(dark) => {
                if self.config.theme.is_system() && self.os_dark != dark {
                    self.os_dark = dark;
                    self.sync_active_theme_live();
                }
            }
            Message::ThemeWatchTick => {
                if self.theme_watcher.poll() {
                    self.reload_themes_from_disk();
                }
                // Running blocks show a live "em execução · m:ss" clock in the cached canvas.
                for term in self.terminals.values_mut() {
                    if term.has_running_block() {
                        term.invalidate_cache();
                    }
                }
                self.refresh_keep_awake();
            }
            Message::Detached(msg) => return self.handle_detached(msg),
            Message::Floating(msg) => return self.handle_floating(msg),
            Message::ConfigWatchTick => {
                let trigger = self.config_watcher.poll();
                if trigger.themes {
                    self.reload_themes_from_disk();
                }
                if trigger.config {
                    self.reload_config_from_disk();
                }
                self.prune_floating_panel();
                return self.prune_detached_windows();
            }
            Message::ThemeEditor(editor_msg) => {
                return self.handle_theme_editor_message(editor_msg);
            }
            Message::Remote(msg) => {
                if matches!(msg, RemoteMsg::OpenSettings) {
                    self.settings_open = true;
                    self.settings_section = SettingsSection::Remote;
                    self.sync_terminal_focus();
                    return Task::none();
                }
                if matches!(msg, RemoteMsg::CopyPairingLink) {
                    if let crate::remote::PairingUi::Showing { offer, .. } = &self.remote.pairing {
                        return iced::clipboard::write(offer.pairing_url.clone());
                    }
                }
                let protocol_message = match &msg {
                    RemoteMsg::Worker(
                        generation,
                        WorkerEvent::Event(DesktopEvent::MessageReceived { device_id, message }),
                    ) if self.remote.accepts_generation(*generation) => {
                        Some((device_id.clone(), message.clone()))
                    }
                    _ => None,
                };
                let (workspaces, trackers) = (&self.workspaces, &self.agent_trackers);
                let snapshot = || {
                    crate::remote::workspace_summaries(workspaces, |id| {
                        trackers.get(&id).map(AgentStateMachine::status)
                    })
                };
                let old_url = self.config.remote.relay_url.clone();
                let mut tasks = vec![self.remote.update(msg, snapshot).map(Message::Remote)];
                let next_url = self.remote.settings.relay_url.clone();
                if next_url != old_url {
                    self.config.remote.relay_url = next_url;
                    if let Err(err) = self.storage.save_config(&self.config) {
                        self.remote.save_error = Some(trf(
                            "Não foi possível salvar config.toml: {err}",
                            &[("err", &err)],
                        ));
                    }
                }
                if let Some((device_id, message)) = protocol_message {
                    tasks.push(self.handle_remote_message(device_id, message));
                }
                if let Some(ready) = self.remote.take_share_ready() {
                    tasks.push(self.on_share_link_ready(ready));
                }
                return Task::batch(tasks);
            }
            Message::BackgroundImage(bg_msg) => {
                return self.handle_background_image_message(bg_msg);
            }
            Message::SetFontFamilyInput(font_name) => {
                self.settings_font_input = font_name.clone();
                let trimmed = font_name.trim();
                let next_family = if trimmed.is_empty() {
                    orbit_core::DEFAULT_FONT_FAMILY.to_string()
                } else {
                    trimmed.to_string()
                };
                if self.config.font_family != next_family {
                    self.config.font_family = next_family;
                    self.apply_config_live(false);
                    self.persist_config();
                }
            }
            Message::SelectFontPreset(preset) => {
                self.settings_font_input = preset.clone();
                self.config.font_family = preset;
                self.apply_config_live(false);
                self.persist_config();
            }
            Message::DecreaseFontSize => {
                if self.config.decrease_font_size() {
                    self.apply_config_live(true);
                    self.persist_config();
                }
            }
            Message::IncreaseFontSize => {
                if self.config.increase_font_size() {
                    self.apply_config_live(true);
                    self.persist_config();
                }
            }
            Message::SetDefaultShellInput(shell) => {
                self.settings_shell_input = shell.clone();
                let normalized = shell.trim();
                let next = if normalized.is_empty() {
                    None
                } else {
                    Some(normalized.to_string())
                };
                if self.config.default_shell != next {
                    self.config.default_shell = next;
                    self.persist_config();
                }
            }
            Message::SelectShellPreset(preset) => {
                self.settings_shell_input = preset.clone().unwrap_or_default();
                self.config.default_shell = preset;
                self.persist_config();
            }
            Message::ResetSettingsDefaults => {
                let defaults = AppConfig::default();
                let size_changed = (self.config.font_size - defaults.font_size).abs() >= 0.01;
                self.config = defaults;
                self.preview_theme_id = None;
                let default_theme = self
                    .theme_catalog
                    .resolve_or_default(self.base_theme_id())
                    .clone();
                self.theme_editor.sync_to_theme(&default_theme);
                self.background_image.clear();
                self.settings_font_input = self.config.font_family.clone();
                self.settings_shell_input = self.config.default_shell.clone().unwrap_or_default();
                self.settings_vault_input.clear();
                self.settings_vault_error = None;
                self.notes.rescan(&self.config.vaults);
                self.apply_config_live(size_changed);
                self.persist_config();
            }
            Message::ToggleBlocksMode => {
                self.toggle_blocks_mode();
            }
            Message::OpenAgentPicker => {
                self.open_agent_picker();
            }
            Message::CloseAgentPicker => {
                self.agent_picker_open = false;
                self.sync_terminal_focus();
            }
            Message::RescanAgents => {
                self.rescan_agents();
            }
            Message::AgentPickerMoveSelection(delta) => {
                self.move_agent_picker_selection(delta);
            }
            Message::AgentPickerLaunchSelected => {
                if let Some(agent) = self.detected_agents.get(self.agent_picker_selected) {
                    if agent.is_available() {
                        let kind = agent.kind;
                        return self.launch_from_picker(kind);
                    }
                } else if let Some((agent, Some(_))) = self
                    .custom_agent_paths
                    .get(self.agent_picker_selected - self.detected_agents.len())
                {
                    let id = agent.id.clone();
                    self.launch_custom_agent(&id);
                }
            }
            Message::AgentPickerToggleIsolation => {
                self.agent_picker_isolate = !self.agent_picker_isolate;
            }
            Message::IsolatedAgentReady(kind, result) => match result {
                Ok(start) => {
                    if self.launch_agent_at(kind, Some(start.start_dir)).is_some() {
                        let iso = start.isolation;
                        self.block_notice = Some(trf(
                            "Agente isolado na branch {branch} em {worktree}",
                            &[
                                ("branch", &iso.branch),
                                ("worktree", &iso.worktree.display()),
                            ],
                        ));
                    }
                }
                Err(err) => {
                    self.block_notice = Some(trf(
                        "Não foi possível isolar o agente: {err}",
                        &[("err", &err)],
                    ));
                }
            },
            Message::LaunchCustomAgent(id) => self.launch_custom_agent(&id),
            Message::FirstRunClose => self.close_first_run(),
            Message::AgentsSettings(msg) => {
                if agents_settings::update(
                    &mut self.agents_form,
                    msg,
                    &mut self.config.custom_agents,
                    &mut self.config.claude_defaults,
                ) {
                    self.persist_config();
                    self.refresh_custom_agents();
                }
            }
            Message::LaunchAgent(kind) => {
                return self.launch_from_picker(kind);
            }
            Message::AgentUsageTick => return self.poll_agent_usage(),
            Message::AgentUsageLoaded(results) => {
                self.usage_polling = false;
                for (sid, reader, usage) in results {
                    if self.session_ref(sid).is_none() {
                        continue;
                    }
                    self.usage_readers.insert(sid, reader);
                    if let Some(usage) = usage {
                        self.warn_agent_context(sid, &usage);
                        self.agent_usage.insert(sid, usage);
                    }
                }
            }
            Message::AgentStatusTick => {
                self.tick_agent_statuses();
                self.flush_pending_agent_input();
                let mut remote_tasks = Vec::new();
                let statuses: Vec<(String, RemoteAgentStatus)> = self
                    .agent_trackers
                    .iter()
                    .map(|(session_id, tracker)| {
                        (
                            session_id.to_string(),
                            RemoteAgentStatus::from(tracker.status()),
                        )
                    })
                    .collect();
                for (session_id, status) in statuses {
                    remote_tasks.push(
                        self.remote
                            .push_wakeup(&session_id, status)
                            .map(Message::Remote),
                    );
                    for (device_id, message) in
                        self.remote.status_notifications(&session_id, status)
                    {
                        remote_tasks.push(
                            self.remote
                                .send_task(device_id, message)
                                .map(Message::Remote),
                        );
                    }
                }
                if !remote_tasks.is_empty() {
                    return Task::batch(remote_tasks);
                }
            }
            Message::ToggleAgentInbox => self.toggle_agent_inbox(),
            Message::AgentInbox(agent_inbox::Msg::Jump(session_id)) => {
                self.agent_inbox_open = false;
                self.focus_session_anywhere(session_id);
            }
            Message::AgentInbox(agent_inbox::Msg::Close) => {
                self.agent_inbox_open = false;
                self.sync_terminal_focus();
            }
            Message::AgentInbox(agent_inbox::Msg::Noop) => {}
            Message::FocusAgentNotification(session_id) => {
                self.focus_session_anywhere(session_id);
            }
            Message::DismissAgentNotification(session_id) => {
                if let Some(tracker) = self.agent_trackers.get_mut(&session_id) {
                    tracker.dismiss_notification();
                }
            }
            Message::OpenFileDialog => {
                return self.trigger_open_file_dialog();
            }
            Message::FileDialogPicked(Some(path)) => {
                return self.open_file_in_active_workspace(path, None, None);
            }
            Message::FileDialogPicked(None) => {}
            Message::QuickOpenClose => {
                self.file_finder.close();
                self.sync_terminal_focus();
                if self.active_file_id().is_some() {
                    return focus_code_editor();
                }
            }
            Message::QuickOpenQueryChanged(query) => {
                self.file_finder.set_query(query);
            }
            Message::QuickOpenMoveSelection(delta) => {
                self.file_finder.move_selection(delta);
            }
            Message::QuickOpenConfirm => {
                let target = self.file_finder.selected_target();
                self.file_finder.close();
                self.sync_terminal_focus();
                if let Some((path, line)) = target {
                    return self.open_file_in_active_workspace(path, line, None);
                }
            }
            Message::QuickOpenIndexed(root, files) => {
                self.file_finder.set_indexed_files(&root, files);
            }
            Message::OpenFilePath { path, line, col } => {
                return self.open_file_in_active_workspace(path, line, col);
            }
            Message::SelectFile(file_id) => {
                if let Some(tabs) = self.active_tabs_mut() {
                    tabs.focus_file(file_id);
                }
                self.sync_terminal_focus();
                self.persist_state();
                return focus_code_editor();
            }
            Message::EditorAction(file_id, action) => {
                let lh = self.editor_line_height();
                if let Some(doc) = self.editors.get_mut(&file_id) {
                    match action {
                        text_editor::Action::Scroll { lines } => {
                            return scrollable::scroll_by(
                                doc.scroll_id.clone(),
                                scrollable::AbsoluteOffset {
                                    x: 0.0,
                                    y: lines as f32 * lh,
                                },
                            );
                        }
                        text_editor::Action::Click(_) => {
                            doc.perform(action);
                            if (self.modifiers.control() || self.modifiers.command())
                                && !self.modifiers.alt()
                            {
                                let external = self.modifiers.shift();
                                return self.open_link_from_editor(file_id, external);
                            }
                        }
                        text_editor::Action::Drag(_) => {
                            doc.perform(action);
                        }
                        other => {
                            if other.is_edit() && self.lsp_files.contains_key(&file_id) {
                                self.lsp_pending.insert(file_id);
                            }
                            doc.perform(other);
                            if let Some(offset) =
                                doc.cursor_scroll_adjustment(lh, EDITOR_PADDING_TOP)
                            {
                                return scrollable::scroll_to(doc.scroll_id.clone(), offset);
                            }
                        }
                    }
                }
            }
            Message::EditorSaveActive => {
                return self.save_active_editor();
            }
            Message::VirtualSavePicked(id, Some(path)) => {
                let result = self.editors.get_mut(&id).map(|d| d.save_as(path));
                match result {
                    Some(Ok(())) => {
                        self.block_notice = None;
                        self.persist_state();
                        if self.explorer.is_open() {
                            self.explorer.refresh_git_status();
                        }
                    }
                    Some(Err(err)) => self.block_notice = Some(err),
                    None => {}
                }
            }
            Message::VirtualSavePicked(_, None) => {}
            Message::ScrollbackPicked(Some(path), text) => {
                return Task::perform(
                    async move {
                        std::fs::write(&path, text)
                            .map(|()| path.clone())
                            .map_err(|e| trf("Não foi possível salvar a saída: {e}", &[("e", &e)]))
                    },
                    Message::ScrollbackSaved,
                );
            }
            Message::ScrollbackPicked(None, _) => {}
            Message::NoticeDismiss => self.block_notice = None,
            Message::UpdateChecked { manual, status } => {
                use crate::update_check::UpdateStatus;
                match status {
                    UpdateStatus::Available {
                        version,
                        url,
                        download,
                    } => {
                        // Nao reinicia um download em andamento nem descarta um pronto.
                        if matches!(self.update_phase, UpdatePhase::Idle)
                            || self.update_available.as_ref().map(|(v, _)| v) != Some(&version)
                        {
                            self.update_phase = UpdatePhase::Idle;
                            self.update_download = download;
                        }
                        self.update_available = Some((version, url));
                        self.update_notice = None;
                    }
                    UpdateStatus::UpToDate if manual => {
                        self.update_available = None;
                        return self.flash_update_notice(tr("Você está na versão mais recente"));
                    }
                    UpdateStatus::Failed if manual => {
                        return self
                            .flash_update_notice(tr("Não foi possível verificar atualizações"));
                    }
                    UpdateStatus::UpToDate | UpdateStatus::Failed => {}
                }
            }
            Message::UpdateOpenRelease => {
                let url = self
                    .update_available
                    .as_ref()
                    .map(|(_, url)| url.clone())
                    .unwrap_or_else(|| crate::update_check::RELEASES_URL.to_string());
                self.open_web_url(&url, false);
            }
            Message::UpdateAction => {
                let Some((version, _)) = self.update_available.clone() else {
                    return Task::none();
                };
                match (&self.update_phase, self.update_download.clone()) {
                    (UpdatePhase::Downloading(_), _) => {}
                    (UpdatePhase::Ready(_), _) => {
                        let UpdatePhase::Ready(path) = &self.update_phase else {
                            return Task::none();
                        };
                        match crate::update_install::install_on_windows(path) {
                            Ok(()) => {
                                if let Some(id) = self.main_window_id {
                                    return self.finalize_window_close(id);
                                }
                                return iced::exit();
                            }
                            Err(err) => return self.flash_update_notice(&err),
                        }
                    }
                    (UpdatePhase::Idle, Some(info)) => {
                        self.update_phase = UpdatePhase::Downloading(0);
                        let stream =
                            crate::update_install::download_stream(info.url, version, info.size);
                        return Task::run(stream, |event| match event {
                            crate::update_install::DownloadEvent::Progress(p) => {
                                Message::UpdateDownloadProgress(p)
                            }
                            crate::update_install::DownloadEvent::Done(path) => {
                                Message::UpdateDownloadDone(path)
                            }
                            crate::update_install::DownloadEvent::Failed(err) => {
                                Message::UpdateDownloadFailed(err)
                            }
                        });
                    }
                    _ => return self.update(Message::UpdateOpenRelease),
                }
            }
            Message::UpdateDownloadProgress(pct) => {
                if let UpdatePhase::Downloading(p) = &mut self.update_phase {
                    *p = pct;
                }
            }
            Message::UpdateDownloadDone(path) => {
                if crate::update_check::platform_asset_name().is_some() {
                    self.update_phase = UpdatePhase::Ready(path);
                } else {
                    self.update_phase = UpdatePhase::Idle;
                    self.update_download = None;
                    let name = path.display().to_string();
                    return self.flash_update_notice(&trf(
                        "Atualização baixada em {name}; instalação automática só no Windows",
                        &[("name", &name)],
                    ));
                }
            }
            Message::UpdateDownloadFailed(err) => {
                self.update_phase = UpdatePhase::Idle;
                return self
                    .flash_update_notice(&trf("Falha na atualização: {err}", &[("err", &err)]));
            }
            Message::UpdateNoticeClear(generation) => {
                if generation == self.update_notice_gen {
                    self.update_notice = None;
                }
            }
            Message::RemoteEnterDue(session_id) => {
                if !self.ptys.contains_key(&session_id) {
                    self.remote_input.forget(session_id);
                    return Task::none();
                }
                let plan = self.remote_input.enter_due(session_id, Instant::now());
                return self.run_remote_input_plan(session_id, plan);
            }
            Message::ScrollbackSaved(Ok(path)) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.block_notice = Some(trf("Saída salva em {name}", &[("name", &name)]));
            }
            Message::ScrollbackSaved(Err(err)) => self.block_notice = Some(err),
            Message::EditorToggleFind => {
                return self.open_find_in_active_editor();
            }
            Message::EditorTogglePreview => self.toggle_editor_preview(),
            Message::GitBlameTick => return self.refresh_git_blame(),
            Message::GitBlameLoaded(request, lines) => {
                self.git_blame.finish(request, lines);
            }
            Message::CopyBlameHash(hash) => {
                if let Some(doc) = self.active_editor_mut() {
                    doc.status_notice = Some(tr("Hash copiado").to_string());
                }
                return iced::clipboard::write(hash);
            }
            Message::ImageView(file_id, msg) => {
                if let Some(viewer) = self.image_viewers.get_mut(&file_id) {
                    viewer.update(msg);
                }
            }
            Message::EditorPreview(file_id, msg) => {
                if let Some(preview) = self.previews.get_mut(&file_id) {
                    if let crate::file_preview::Outcome::OpenUrl(url) = preview.update(msg) {
                        self.open_web_url(&url, self.modifiers.shift());
                    }
                }
            }
            Message::LspTick => self.lsp_tick(),
            Message::LspToggleList => {
                self.lsp_list_open = !self.lsp_list_open;
            }
            Message::LspJump(file_id, line, col) => {
                self.lsp_list_open = false;
                let lh = self.editor_line_height();
                if let Some(doc) = self.editors.get_mut(&file_id) {
                    let offset = doc.goto_line_and_col(line + 1, Some(col + 1), 0, lh);
                    return Task::batch([
                        scrollable::scroll_to(doc.scroll_id.clone(), offset),
                        focus_code_editor(),
                    ]);
                }
            }
            Message::EditorCloseFind => {
                if self.lsp_list_open {
                    self.lsp_list_open = false;
                    return focus_code_editor();
                }
                if let Some(doc) = self.active_editor_mut() {
                    doc.close_find();
                    return focus_code_editor();
                }
            }
            Message::EditorFindQueryChanged(query) => {
                let lh = self.editor_line_height();
                if let Some(doc) = self.active_editor_mut() {
                    doc.set_find_query(query);
                    let scroll_id = doc.scroll_id.clone();
                    if let Some(offset) = doc.focus_current_match(lh) {
                        return scrollable::scroll_to(scroll_id, offset);
                    }
                }
            }
            Message::EditorFindNext => {
                let lh = self.editor_line_height();
                if let Some(doc) = self.active_editor_mut() {
                    let scroll_id = doc.scroll_id.clone();
                    if let Some(offset) = doc.select_next_match(lh) {
                        return scrollable::scroll_to(scroll_id, offset);
                    }
                }
            }
            Message::EditorFindPrev => {
                let lh = self.editor_line_height();
                if let Some(doc) = self.active_editor_mut() {
                    let scroll_id = doc.scroll_id.clone();
                    if let Some(offset) = doc.select_prev_match(lh) {
                        return scrollable::scroll_to(scroll_id, offset);
                    }
                }
            }
            Message::EditorFindToggleCase => {
                let lh = self.editor_line_height();
                if let Some(doc) = self.active_editor_mut() {
                    doc.toggle_find_case_sensitive();
                    let scroll_id = doc.scroll_id.clone();
                    if let Some(offset) = doc.focus_current_match(lh) {
                        return scrollable::scroll_to(scroll_id, offset);
                    }
                }
            }
            Message::EditorToggleReplace => {
                if let Some(doc) = self.active_editor_mut() {
                    doc.toggle_replace();
                    if doc.replace_open {
                        return text_input::focus(doc.replace_input_id.clone());
                    }
                    return text_input::focus(doc.find_input_id.clone());
                }
            }
            Message::EditorReplaceChanged(value) => {
                if let Some(doc) = self.active_editor_mut() {
                    doc.set_replace_text(value);
                }
            }
            Message::EditorReplaceOne => {
                return self.editor_replace_step(|doc, lh| doc.replace_current(lh));
            }
            Message::EditorReplaceAll => {
                return self.editor_replace_step(|doc, lh| {
                    (doc.replace_all(lh) > 0)
                        .then(|| doc.cursor_scroll_adjustment(lh, EDITOR_PADDING_TOP))
                        .flatten()
                        .or(Some(scrollable::AbsoluteOffset {
                            x: 0.0,
                            y: doc.viewport_y,
                        }))
                });
            }
            Message::EditorUndoReplace => {
                // A ultima colagem de link e a ultima substituicao nunca convivem (cada uma
                // limpa a outra), entao um so `Ctrl+Z` serve as duas.
                if let Some(doc) = self.active_editor_mut() {
                    if doc.undo_link_paste() {
                        return Task::none();
                    }
                }
                return self.editor_replace_step(|doc, lh| doc.undo_replace(lh));
            }
            Message::DirtyCloseSaveAndProceed => {
                return self.resolve_dirty_close(true);
            }
            Message::DirtyCloseDiscardAndProceed => {
                return self.resolve_dirty_close(false);
            }
            Message::DirtyCloseCancel => {
                self.pending_dirty_close = None;
                self.sync_terminal_focus();
                if self.active_file_id().is_some() {
                    return focus_code_editor();
                }
            }
            Message::LinkOpenConfirm => {
                if let Some(pending) = self.pending_link_open.take() {
                    self.open_web_url_confirmed(&pending.url, pending.external);
                }
                self.sync_terminal_focus();
                if self.active_file_id().is_some() {
                    return focus_code_editor();
                }
            }
            Message::LinkOpenCancel => {
                self.pending_link_open = None;
                self.sync_terminal_focus();
                if self.active_file_id().is_some() {
                    return focus_code_editor();
                }
            }
            Message::EditorScrolled(file_id, viewport) => {
                if let Some(doc) = self.editors.get_mut(&file_id) {
                    doc.viewport_y = viewport.absolute_offset().y;
                    doc.viewport_h = viewport.bounds().height;
                }
            }
            Message::EditorFindSubmit => {
                let msg = if self.modifiers.shift() {
                    Message::EditorFindPrev
                } else {
                    Message::EditorFindNext
                };
                return self.update(msg);
            }
            Message::TermSearchQueryChanged(query) => {
                if let Some(term) = self.active_terminal_mut() {
                    term.set_search_query(query);
                }
            }
            Message::TermSearchSubmit => {
                let forward = !self.modifiers.shift();
                if let Some(term) = self.active_terminal_mut() {
                    term.search_step(forward);
                }
            }
            Message::TermSearchNext => {
                if let Some(term) = self.active_terminal_mut() {
                    term.search_step(true);
                }
            }
            Message::TermSearchPrev => {
                if let Some(term) = self.active_terminal_mut() {
                    term.search_step(false);
                }
            }
            Message::TermSearchToggleRegex => {
                if let Some(term) = self.active_terminal_mut() {
                    term.toggle_search_regex();
                }
            }
            Message::TermSearchClose => {
                if let Some(term) = self.active_terminal_mut() {
                    term.close_search();
                }
                self.sync_terminal_focus();
            }
            Message::QuickSelectKey(c, paste) => return self.quick_select_key(c, paste),
            Message::QuickSelectBackspace => {
                if let Some(term) = self.active_terminal_mut() {
                    term.quick_select_backspace();
                }
            }
            Message::QuickSelectClose => {
                if let Some(term) = self.active_terminal_mut() {
                    term.close_quick_select();
                }
                self.sync_terminal_focus();
            }
            Message::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers;
                // Ctrl solto antes de o listener do alternador assumir (toque rapido).
                if self.tab_switcher.is_active() && !modifiers.control() {
                    return self.finish_tab_switcher();
                }
            }
            Message::ExplorerHover(h) => {
                self.explorer_hovered = h;
            }
            Message::ExplorerRowHover(path, entered) => {
                if entered {
                    self.explorer_hover_row = Some(path);
                    self.explorer_hover_left = None;
                } else if self.explorer_hover_row.as_ref() == Some(&path) {
                    self.explorer_hover_left = Some(Instant::now());
                }
            }
            Message::ExplorerPointerPressed(at) => {
                let still_over = self.explorer_hover_left.is_none_or(|left| left > at);
                self.explorer_drag = self
                    .explorer_hover_row
                    .clone()
                    .filter(|_| still_over)
                    .map(|path| drop_paths::ExplorerDrag::new(path, at));
            }
            Message::ExplorerDragPressed(at) => {
                if let Some(drag) = self.explorer_drag.as_mut() {
                    drag.on_later_press(at);
                }
            }
            Message::ExplorerDragReleased => {
                // Soltou fora de um terminal (ou foi só um clique): o DropHere do terminal,
                // quando houver, é processado antes desta mensagem e já levou o arrasto.
                if let Some(drag) = self.explorer_drag.as_mut() {
                    drag.release();
                }
            }
            Message::FileDropped(window, path) => {
                let target = if self.detached.get(window).is_some() {
                    self.detached_window_session(window)
                } else if self.input_overlay_active() {
                    None
                } else if self.floating_focused_session().is_some() {
                    self.floating_focused_session()
                } else {
                    self.active_session_id()
                };
                if let Some(session_id) = target {
                    self.type_dropped_paths(session_id, &[path]);
                }
            }
            Message::ExplorerRefresh => {
                self.explorer.refresh();
            }
            Message::ExplorerToggleDir(path) => {
                self.explorer.toggle_dir(&path);
            }
            Message::ExplorerOpenFile(path) => {
                self.explorer.select(path.clone());
                return self.open_file_in_active_workspace(path, None, None);
            }
            Message::ExplorerStartNewFile(parent) => {
                self.explorer.start_new_file(parent);
                self.sync_terminal_focus();
                return text_input::focus(self.explorer.inline_input_id());
            }
            Message::ExplorerStartNewFolder(parent) => {
                self.explorer.start_new_folder(parent);
                self.sync_terminal_focus();
                return text_input::focus(self.explorer.inline_input_id());
            }
            Message::ExplorerStartRename(path) => {
                self.explorer.start_rename(path);
                self.sync_terminal_focus();
                return text_input::focus(self.explorer.inline_input_id());
            }
            Message::ExplorerInlineInputChanged(value) => {
                self.explorer.set_inline_input(value);
            }
            Message::ExplorerInlineCancel => {
                self.explorer.cancel_inline_action();
                self.sync_terminal_focus();
            }
            Message::ExplorerInlineSubmit => match self.explorer.commit_inline_action() {
                Ok(InlineActionOutcome::CreatedFile(path)) => {
                    self.apply_note_template_to_new_file(&path);
                    return self.open_file_in_active_workspace(path, None, None);
                }
                Ok(InlineActionOutcome::Renamed { old_path, new_path }) => {
                    for doc in self.editors.values_mut() {
                        if doc.path == old_path {
                            doc.path = new_path.clone();
                        } else if let Ok(rel) = doc.path.strip_prefix(&old_path) {
                            doc.path = new_path.join(rel);
                        }
                    }
                    self.sync_terminal_focus();
                    self.persist_state();
                }
                Ok(InlineActionOutcome::CreatedFolder(_)) | Ok(InlineActionOutcome::None) => {
                    self.sync_terminal_focus();
                }
                Err(err) => {
                    self.explorer.set_error(err);
                }
            },
            Message::ExplorerDelete(path) => {
                if let Err(err) = self.explorer.delete_to_trash(&path) {
                    self.explorer.set_error(err);
                }
            }
            Message::ExplorerOpenInExternalEditor(path) => {
                match ExternalEditor::first_installed() {
                    Some(editor) => self.open_in_external_editor(editor, &path, None),
                    None => self.block_notice = Some(external_editor::none_installed_notice()),
                }
            }
            Message::ExplorerOpenTerminalAt(dir) => {
                let target = if dir.is_dir() {
                    dir
                } else {
                    dir.parent()
                        .map(std::path::Path::to_path_buf)
                        .unwrap_or_else(|| self.explorer.root().to_path_buf())
                };
                self.open_new_tab_in_dir(SessionKind::Shell, target);
            }
            Message::OpenProjectLinksModal => {
                self.open_project_links_modal();
            }
            Message::CloseProjectLinksModal => {
                self.project_links_open = false;
                self.project_link_error = None;
                self.sync_terminal_focus();
            }
            Message::FocusMove(direction) => {
                return crate::keyboard_focus::focus_task(direction);
            }
            Message::OpenProjectLinkUrl(url) => {
                let external = self.modifiers.shift();
                self.open_web_url(&url, external);
            }
            Message::ProjectLinkNameChanged(name) => {
                self.project_link_name_input = name;
                self.project_link_error = None;
            }
            Message::ProjectLinkUrlChanged(url) => {
                self.project_link_url_input = url;
                self.project_link_error = None;
            }
            Message::ProjectLinkStartEdit(link_id) => {
                if let Some(link) = self
                    .active_workspace()
                    .and_then(|ws| ws.project_links.iter().find(|l| l.id == link_id))
                    .cloned()
                {
                    self.project_link_editing_id = Some(link.id);
                    self.project_link_name_input = link.name;
                    self.project_link_url_input = link.url;
                    self.project_link_error = None;
                }
            }
            Message::ProjectLinkCancelEdit => {
                self.project_link_editing_id = None;
                self.project_link_name_input.clear();
                self.project_link_url_input.clear();
                self.project_link_error = None;
            }
            Message::ProjectLinkSave => {
                self.save_project_link_form();
            }
            Message::ProjectLinkRemove(link_id) => {
                if let Some(ws) = self.active_workspace_mut() {
                    ws.project_links.retain(|l| l.id != link_id);
                }
                if self.project_link_editing_id == Some(link_id) {
                    self.project_link_editing_id = None;
                    self.project_link_name_input.clear();
                    self.project_link_url_input.clear();
                }
                self.refresh_active_workspace_links_state();
                self.persist_state();
            }
            Message::ProjectLinkApplyGitHubSuggestions => {
                self.apply_github_suggested_links();
            }
            Message::ProjectLinkAzureOrgChanged(org) => {
                self.azure_org_input = org;
            }
            Message::ProjectLinkAzureProjectChanged(project) => {
                self.azure_project_input = project;
            }
            Message::ProjectLinkSaveAzureConfig => {
                let org = self.azure_org_input.trim().to_string();
                let project = self.azure_project_input.trim().to_string();
                if let Some(ws) = self.active_workspace_mut() {
                    ws.azure_devops.org = org;
                    ws.azure_devops.project = project;
                }
                self.refresh_active_workspace_links_state();
                self.mark_all_terminals_dirty();
                self.persist_state();
                self.block_notice = Some(tr("Configuração Azure DevOps salva").to_string());
            }
            Message::ReloadLinkRules => {
                self.reload_link_rules_from_disk();
            }
            Message::SshSettings(msg) => return self.handle_ssh_settings(msg),
            Message::EnvSettings(msg) => return self.handle_env_settings(msg),
            Message::SettingsVaultInputChanged(val) => {
                self.settings_vault_input = val;
                self.settings_vault_error = None;
            }
            Message::SettingsNotesTemplate(choice) => {
                self.config.notes_template = choice.path;
                self.persist_config();
            }
            Message::SettingsAddVault => {
                let raw = self.settings_vault_input.trim().to_string();
                if raw.is_empty() {
                    self.settings_vault_error =
                        Some(tr("Informe o caminho da pasta do vault").to_string());
                } else {
                    self.add_vault_path(PathBuf::from(raw));
                }
            }
            Message::SettingsPickVaultFolder => {
                let start_dir = self
                    .config
                    .vaults
                    .first()
                    .cloned()
                    .or_else(|| self.active_workspace_root());
                return Task::perform(
                    pick_vault_folder(start_dir),
                    Message::SettingsVaultFolderPicked,
                );
            }
            Message::SettingsVaultFolderPicked(Some(path)) => {
                self.add_vault_path(path);
            }
            Message::SettingsVaultFolderPicked(None) => {}
            Message::SettingsRemoveVault(idx) => {
                if idx < self.config.vaults.len() {
                    let removed = self.config.vaults.remove(idx);
                    // No dead reference: drop the vault from every project that mapped it.
                    let mut unlinked = false;
                    for ws in &mut self.workspaces {
                        unlinked |= ws.unlink_vault(&removed);
                    }
                    if unlinked {
                        self.persist_state();
                    }
                    self.settings_vault_error = None;
                    self.persist_config();
                    self.notes.rescan(&self.config.vaults);
                    self.notes.selected_vault = match self.notes.selected_vault {
                        Some(i) if i == idx => None,
                        Some(i) if i > idx => Some(i - 1),
                        other => other,
                    };
                }
            }
            Message::SettingsSetPrimaryVault(idx) => {
                if idx > 0 && idx < self.config.vaults.len() {
                    let vault = self.config.vaults.remove(idx);
                    self.config.vaults.insert(0, vault);
                    self.persist_config();
                    self.notes.rescan(&self.config.vaults);
                    self.notes.selected_vault = match self.notes.selected_vault {
                        Some(i) if i == idx => Some(0),
                        Some(i) if i < idx => Some(i + 1),
                        other => other,
                    };
                }
            }
            Message::NotesSearchChanged(query) => {
                self.notes.search_query = query;
            }
            Message::NotesToggleTag(tag) => {
                self.notes.toggle_tag_filter(&tag);
            }
            Message::NotesToggleFolder(path) => {
                self.notes.toggle_folder(path);
            }
            Message::NotesSelectVault(vault) => {
                self.notes.select_vault(vault);
            }
            Message::NotesToggleLinkVault(idx) => {
                self.toggle_link_vault(idx);
            }
            Message::NotesClearTagFilter => {
                self.notes.selected_tag = None;
            }
            Message::NotesBeginTagRename => {
                return self.begin_tag_rename();
            }
            Message::NotesTagRenameFromChanged(value) => {
                if let Some(form) = self.notes.tag_rename.as_mut() {
                    form.from = value;
                }
            }
            Message::NotesTagRenameToChanged(value) => {
                if let Some(form) = self.notes.tag_rename.as_mut() {
                    form.to = value;
                }
            }
            Message::NotesConfirmTagRename => {
                match self.notes.confirm_tag_rename(&self.config.vaults) {
                    Ok(notice) => {
                        self.notes.notice = Some(notice);
                        self.notes.error = None;
                    }
                    Err(err) => self.notes.error = Some(err),
                }
            }
            Message::NotesCancelTagRename => {
                self.notes.cancel_tag_rename();
            }
            Message::NotesSelectNote(path) => {
                if let Err(err) = self.notes.open_note(path, None) {
                    self.notes.error = Some(err);
                }
                self.open_tool_tab(ToolTabKind::Notes);
                self.sync_terminal_focus();
            }
            Message::NotesCloseActiveNote => {
                self.notes.clear_active_note();
                self.sync_terminal_focus();
            }
            Message::NotesToggleEdit(editing) => {
                self.notes.set_editing(editing);
                self.sync_terminal_focus();
            }
            Message::NotesEditorAction(action) => {
                self.notes.apply_editor_action(action);
            }
            Message::NotesPaste => return iced::clipboard::read().map(Message::NotesPasteText),
            Message::NotesPasteText(Some(text)) => self.notes.paste_text(&text),
            Message::NotesPasteText(None) => {}
            Message::NotesUndoLinkPaste => {
                self.notes.undo_link_paste();
            }
            Message::EditorPaste(file_id) => {
                return iced::clipboard::read()
                    .map(move |text| Message::EditorPasteText(file_id, text));
            }
            Message::EditorPasteText(file_id, Some(text)) => {
                if let Some(doc) = self.editors.get_mut(&file_id) {
                    doc.paste_text(&text);
                }
            }
            Message::EditorPasteText(_, None) => {}
            Message::NotesSaveActive => {
                if let Err(err) = self.notes.save_active_note(&self.config.vaults) {
                    self.notes.error = Some(err);
                }
            }
            Message::NotesRunCommand(code, run) => {
                let name = self
                    .notes
                    .active_note_meta()
                    .map(|meta| meta.title.clone())
                    .unwrap_or_else(|| tr("Nota").to_string());
                let outcome = self.snippet_runner.start(orbit_core::snippets::Snippet {
                    name,
                    command: code,
                    description: String::new(),
                });
                // Sem variáveis o runner já devolve "rodar"; o botão Inserir vira inserir.
                let outcome = match outcome {
                    snippet_runner::Outcome::Run { name, command } if !run => {
                        snippet_runner::Outcome::Insert { name, command }
                    }
                    other => other,
                };
                return self.apply_snippet_outcome(outcome);
            }
            Message::NotesOpenInEditorTab(path) => {
                return self.open_file_in_active_workspace(path, None, None);
            }
            Message::NotesOpenInObsidian => {
                if let Some(url) = self.notes.active_note_meta().and_then(|m| m.obsidian_url()) {
                    if let Err(err) = crate::links::open_url_after_confirmation(&url) {
                        self.notes.error = Some(err);
                    }
                }
            }
            Message::NotesMarkdownLinkClicked(url) => {
                if url.scheme() == ORBIT_NOTE_SCHEME {
                    if let Some((target, heading)) = decode_orbit_note_url(url.as_str()) {
                        let raw = match heading {
                            Some(ref h) if !h.is_empty() => format!("{target}#{h}"),
                            _ => target,
                        };
                        let target = self.notes_target_vault();
                        let template = self.note_template_text();
                        if let Err(err) = self.notes.open_or_create_wikilink(
                            &raw,
                            &self.config.vaults,
                            target.as_deref(),
                            template.as_deref(),
                        ) {
                            self.notes.error = Some(err);
                        }
                    }
                } else {
                    let external = self.modifiers.shift();
                    self.open_web_url(url.as_str(), external);
                }
            }
            Message::NotesOpenProjectNote => {
                self.open_project_note_in_panel();
            }
            Message::NotesOpenDailyNote => {
                self.open_daily_note_in_panel();
            }
            Message::NotesBeginCreate => {
                self.notes.set_open(true);
                self.notes.begin_create_note();
                self.sync_terminal_focus();
                return text_input::focus(text_input::Id::new("orbit-notes-new-input"));
            }
            Message::NotesNewInputChanged(val) => {
                self.notes.new_note_input = val;
                self.notes.error = None;
            }
            Message::NotesSubmitCreate => {
                let target = self.notes_target_vault();
                let template = self.note_template_text();
                if let Err(err) = self.notes.submit_create_note(
                    &self.config.vaults,
                    target.as_deref(),
                    template.as_deref(),
                ) {
                    self.notes.error = Some(err);
                }
                self.sync_terminal_focus();
            }
            Message::NotesCancelCreate => {
                self.notes.cancel_create_note();
                self.sync_terminal_focus();
            }
            Message::NotesRescan => {
                self.notes.rescan(&self.config.vaults);
                self.notes.notice = Some(trf(
                    "{count} nota(s) indexada(s)",
                    &[("count", &self.notes.index().notes().len())],
                ));
            }
            Message::BrowserAddressChanged(val) => {
                self.browser.address_input = val;
                self.browser.error = None;
            }
            Message::BrowserNavigateSubmit => {
                let raw = self.browser.address_input.clone();
                let external = self.modifiers.shift();
                self.open_web_url(&raw, external);
            }
            Message::BrowserNavigateUrl(url) => {
                let external = self.modifiers.shift();
                self.open_web_url(&url, external);
            }
            Message::BrowserBack => {
                if let Some(url) = self.browser.go_back() {
                    self.dispatch_browser_url(&url);
                }
            }
            Message::BrowserForward => {
                if let Some(url) = self.browser.go_forward() {
                    self.dispatch_browser_url(&url);
                }
            }
            Message::BrowserReload => {
                if let Some(url) = self.browser.current_url().map(str::to_string) {
                    if self.native_browser.integrated_enabled() {
                        if let Err(err) = self.native_browser.reload() {
                            // If the native window hasn't been created yet, open it on current URL.
                            if let Err(open_err) = self.native_browser.open_or_navigate(&url) {
                                self.browser.error = Some(format!("{err}; {open_err}"));
                            } else {
                                self.browser.set_native_window_visible(true);
                                self.browser.error = None;
                            }
                        } else {
                            self.browser.notice = Some(tr("Página recarregada").to_string());
                        }
                    } else {
                        self.open_web_url(&url, true);
                    }
                }
            }
            Message::BrowserShowNativeWindow => {
                if let Some(url) = self.browser.current_url().map(str::to_string) {
                    if self.native_browser.is_running() {
                        if let Err(err) = self.native_browser.show() {
                            self.browser.error = Some(err);
                        } else {
                            self.browser.set_native_window_visible(true);
                        }
                    } else {
                        self.dispatch_browser_url(&url);
                    }
                } else {
                    self.browser.error =
                        Some(tr("Digite uma URL para abrir o navegador").to_string());
                }
            }
            Message::BrowserHideNativeWindow => {
                self.native_browser.hide();
                self.browser.set_native_window_visible(false);
            }
            Message::BrowserOpenExternalCurrent => {
                if let Some(url) = self.browser.current_url().map(str::to_string) {
                    self.open_web_url(&url, true);
                } else if !self.browser.address_input.trim().is_empty() {
                    let raw = self.browser.address_input.clone();
                    self.open_web_url(&raw, true);
                }
            }
            Message::BrowserSelectHistory(index) => {
                let external = self.modifiers.shift();
                if let Some(url) = self.browser.jump_to_history(index) {
                    if external {
                        self.open_web_url(&url, true);
                    } else {
                        self.dispatch_browser_url(&url);
                    }
                }
            }
            Message::BrowserEventsTick => {
                for ev in self.native_browser.drain_events() {
                    self.browser.apply_event(ev);
                }
            }
            Message::BrowserParentWindow(hwnd) => self.native_browser.set_parent_window(hwnd),
            Message::BrowserViewport(viewport) => self.native_browser.set_viewport(viewport),
            Message::BrowserFocusOrbit => self.native_browser.focus_orbit(),
            Message::ActivitySelect(item) => {
                return self.handle_activity_select(item);
            }
            Message::Terminal(session_id, term_event) => {
                return self.handle_terminal_event(session_id, term_event);
            }
            Message::ClipboardPaste(session_id, Some(text)) => {
                if !text.is_empty() && self.terminals.contains_key(&session_id) {
                    // Sem bracketed paste cada quebra de linha executa um comando:
                    // pergunta antes (Configurações > Terminal decide quando).
                    let bracketed = self.broadcast_targets_for(session_id).iter().all(|t| {
                        self.terminals.get(t).is_some_and(|term| {
                            term.emulator()
                                .mode()
                                .contains(orbit_term::TermMode::BRACKETED_PASTE)
                        })
                    });
                    if paste_guard::needs_confirmation(self.config.paste_confirm, &text, bracketed)
                    {
                        self.pending_paste = Some(PendingPaste { session_id, text });
                        self.sync_terminal_focus();
                        return Task::none();
                    }
                    self.paste_into_terminal(session_id, &text);
                }
            }
            Message::PasteGuard(choice) => {
                if let Some(pending) = self.pending_paste.take() {
                    let text = match choice {
                        PasteChoice::Paste => Some(pending.text),
                        PasteChoice::OneLine => Some(paste_guard::join_lines(&pending.text)),
                        PasteChoice::Cancel => None,
                    };
                    if let Some(text) = text.filter(|t| !t.is_empty()) {
                        if self.terminals.contains_key(&pending.session_id) {
                            self.paste_into_terminal(pending.session_id, &text);
                        }
                    }
                }
                self.sync_terminal_focus();
            }
            Message::ClipboardPaste(_, None) => {}
            Message::Peek(msg) => match self.peek.update(msg) {
                link_peek::Outcome::None => {}
                link_peek::Outcome::Closed => self.sync_terminal_focus(),
                link_peek::Outcome::Open { url, external } => {
                    self.sync_terminal_focus();
                    self.open_web_url(&url, external);
                }
                link_peek::Outcome::Copy(url) => {
                    self.block_notice = Some(tr("Link copiado").to_string());
                    return iced::clipboard::write(url);
                }
            },
            Message::Global(msg) => {
                let (outcome, task) = self.global.update(msg);
                let task = task.map(Message::Global);
                match outcome {
                    global_search::Outcome::None => return task,
                    global_search::Outcome::Closed => self.sync_terminal_focus(),
                    global_search::Outcome::OpenFile(path, line) => {
                        self.sync_terminal_focus();
                        return self.update(Message::OpenFilePath {
                            path,
                            line,
                            col: None,
                        });
                    }
                    global_search::Outcome::OpenNote(path) => {
                        return self.update(Message::NotesSelectNote(path));
                    }
                    global_search::Outcome::ShowBlock(session, block) => {
                        self.focus_session_anywhere(session);
                        if let Some(term) = self.terminals.get_mut(&session) {
                            term.select_block_by_id(block);
                        }
                        self.persist_state();
                    }
                }
            }
            Message::History(msg) => match self.history.update(msg) {
                history_search::Outcome::Insert(session, command) => {
                    if let Some(term) = self.terminals.get_mut(&session) {
                        let payload = encode_paste(&command, term.emulator().mode());
                        term.scroll_to_bottom();
                        term.clear_selection();
                        self.write_to_pty(session, &payload);
                    }
                    self.sync_terminal_focus();
                }
                history_search::Outcome::Closed => self.sync_terminal_focus(),
                history_search::Outcome::None => {}
            },
            Message::BlockFilter(msg) => match self.block_filter.update(msg) {
                block_filter::Outcome::Copy(text) => {
                    self.block_notice = Some(tr("Linhas filtradas copiadas").to_string());
                    self.sync_terminal_focus();
                    return iced::clipboard::write(text);
                }
                block_filter::Outcome::OpenInEditor(title, text) => {
                    let task = self.open_virtual_buffer(title, &text);
                    self.sync_terminal_focus();
                    return task;
                }
                block_filter::Outcome::Closed => self.sync_terminal_focus(),
                block_filter::Outcome::None => {}
            },
            Message::AgentOptions(msg) => match self.agent_options.update(msg) {
                agent_options::Outcome::Apply(session, options) => {
                    self.apply_agent_options(session, options);
                }
                agent_options::Outcome::Closed => self.sync_terminal_focus(),
                agent_options::Outcome::None => {}
            },
            Message::OpenAgentOptions(session) => return self.open_agent_options(Some(session)),
            Message::ComposerAction(action) => {
                self.composer.perform(action);
            }
            Message::ComposerVim(command) => {
                self.composer.vim.apply(command);
                if command == composer_vim::VimCommand::Paste {
                    return self.update(Message::ComposerPaste);
                }
            }
            Message::ComposerPaste => {
                return Task::perform(async { composer::clipboard_image_to_temp() }, |p| {
                    Message::ComposerPasteImage(p)
                });
            }
            Message::ComposerPasteImage(Some(path)) => {
                self.composer.insert_image_path(&path);
            }
            Message::ComposerPasteImage(None) => {
                return iced::clipboard::read().map(Message::ComposerPasteText);
            }
            Message::ComposerPasteText(Some(text)) => self.composer.insert_text(&text),
            Message::ComposerPasteText(None) => {}
            Message::BlockAi(msg) => {
                let (outcome, task) = self.block_ai.update(msg);
                let task = task.map(Message::BlockAi);
                match outcome {
                    block_ai::Outcome::None => return task,
                    block_ai::Outcome::Closed => self.sync_terminal_focus(),
                    block_ai::Outcome::Copy(text) => {
                        self.block_notice = Some(tr("Copiado").to_string());
                        return iced::clipboard::write(text);
                    }
                    block_ai::Outcome::Insert(session, command) => {
                        // Entra no prompt como colagem: o usuário confere e aperta Enter.
                        if let Some(term) = self.terminals.get_mut(&session) {
                            let payload = encode_paste(&command, term.emulator().mode());
                            term.scroll_to_bottom();
                            term.clear_selection();
                            self.write_to_pty(session, &payload);
                        }
                        self.focus_session_anywhere(session);
                    }
                    block_ai::Outcome::FixWithAgent(session, block) => {
                        self.sync_terminal_focus();
                        self.fix_block_with_agent(session, block);
                    }
                }
                return Task::none();
            }
            Message::GitView(git_view::Msg::OpenTerminal(path)) => {
                self.open_new_tab_in_dir(SessionKind::Shell, path);
                return Task::none();
            }
            Message::GitView(git_view::Msg::Tick) if self.git_view.needs_repo() => {
                return self.sync_git_view();
            }
            Message::GitView(msg) => {
                return self.git_view.update(msg).map(Message::GitView);
            }
            Message::Git(git_panel::Msg::OpenTerminal(path)) => {
                self.git.close();
                self.open_new_tab_in_dir(SessionKind::Shell, path);
                return Task::none();
            }
            Message::Pdf(file_id, msg) => {
                if let Some(viewer) = self.pdf_viewers.get_mut(&file_id) {
                    return viewer
                        .update(msg)
                        .map(move |msg| Message::Pdf(file_id, msg));
                }
            }
            Message::Azure(msg) => {
                let (outcome, task) = self.azure.update(msg);
                match outcome {
                    crate::azure_panel::Outcome::None => {}
                    crate::azure_panel::Outcome::Closed => self.sync_terminal_focus(),
                    crate::azure_panel::Outcome::OpenUrl(url) => {
                        self.open_web_url(&url, self.modifiers.shift());
                    }
                    crate::azure_panel::Outcome::OpenProjectLinks => {
                        self.open_project_links_modal();
                    }
                }
                return task.map(Message::Azure);
            }
            Message::Git(msg) => {
                if matches!(msg, git_panel::Msg::ToggleCollapseGenerated) {
                    self.config.git_collapse_generated = !self.config.git_collapse_generated;
                    self.persist_config();
                }
                let task = self.git.update(msg).map(Message::Git);
                if !self.git.is_open() {
                    self.sync_terminal_focus();
                }
                return task;
            }
            Message::Docker(docker_panel::Msg::OpenShell(id)) => {
                self.open_docker_shell(&id);
                return Task::none();
            }
            Message::Docker(msg) => {
                let task = self.docker.update(msg).map(Message::Docker);
                if !self.docker.is_open() {
                    self.sync_terminal_focus();
                }
                return task;
            }
            Message::VoicePress => return self.voice_press(),
            Message::VoiceRelease => self.voice_release(),
            Message::AgentRunOpen => return self.open_agent_run(),
            Message::AgentRunClose => {
                self.agent_run = None;
                self.sync_terminal_focus();
            }
            Message::AgentRunNoop => {}
            Message::AgentRunTick => return self.poll_agent_run(),
            Message::AgentFlowToggle => return self.toggle_agent_flow(),
            Message::AgentFlowTick => return self.poll_agent_flow(),
            Message::AgentFlowLoaded(sid, reader, found) => {
                if let Some(panel) = self.agent_flow.as_mut().filter(|p| p.sid == sid) {
                    panel.loaded(*reader, found);
                }
            }
            Message::AgentFlowSelect(id) => {
                if let Some(panel) = self.agent_flow.as_mut() {
                    panel.selected = (panel.selected.as_deref() != Some(&id)).then_some(id);
                }
            }
            Message::AgentFlowToggleGroup(id) => {
                if let Some(panel) = self.agent_flow.as_mut() {
                    toggle_group(&mut panel.expanded, id);
                }
            }
            Message::AgentRunLoaded(sid, reader, found) => {
                if let Some(panel) = self.agent_run.as_mut().filter(|p| p.sid == sid) {
                    panel.loaded(*reader, found);
                }
            }
            Message::AgentRunSelect(id) => {
                if let Some(panel) = self.agent_run.as_mut() {
                    panel.selected = (panel.selected.as_deref() != Some(&id)).then_some(id);
                }
            }
            Message::AgentRunTurn(index) => {
                if let Some(panel) = self.agent_run.as_mut() {
                    let last = panel.turns.len().saturating_sub(1);
                    // O último pedido segue o que chega; um anterior fica parado nele.
                    panel.turn = (index < last).then_some(index);
                    panel.selected = None;
                }
            }
            Message::AgentRunFilter(filter) => {
                if let Some(panel) = self.agent_run.as_mut() {
                    panel.filter = filter;
                }
            }
            Message::AgentRunMode(mode) => {
                if let Some(panel) = self.agent_run.as_mut() {
                    panel.mode = mode;
                }
            }
            Message::AgentRunToggleGroup(id) => {
                if let Some(panel) = self.agent_run.as_mut() {
                    toggle_group(&mut panel.expanded, id);
                }
            }
            Message::ProcessesClose => {
                self.processes.close();
                self.sync_terminal_focus();
            }
            Message::ProcessesNoop => {}
            Message::ProcessesTick => {
                if self.processes.is_open() {
                    let roots = self.process_roots();
                    self.processes.set_roots(roots);
                    self.processes.poll();
                }
            }
            Message::ProcessesQuery(query) => self.processes.query = query,
            Message::ProcessesSort(sort) => self.processes.sort = sort,
            Message::ProcessesEnd(session_id, pid) => {
                let now = std::time::Instant::now();
                let (stage, action) =
                    process_panel::end_click(self.processes.stages.get(&pid).copied(), now);
                match stage {
                    Some(stage) => {
                        self.processes.stages.insert(pid, stage);
                    }
                    None => {
                        self.processes.stages.remove(&pid);
                    }
                }
                match action {
                    EndAction::SendInterrupt => {
                        if let Some(pty) = self.ptys.get(&session_id) {
                            let _ = pty.send_interrupt();
                        }
                    }
                    EndAction::AskConfirm => {}
                    EndAction::Kill => {
                        return Task::perform(
                            async move { process_panel::kill_pid(pid) },
                            move |ok| Message::ProcessesKilled(pid, ok),
                        );
                    }
                }
            }
            Message::ProcessesKilled(pid, ok) => {
                if !ok {
                    self.block_notice = Some(trf(
                        "Não foi possível encerrar o processo {pid}",
                        &[("pid", &pid)],
                    ));
                }
            }
            Message::ComposerSuggestionNext => self.composer.suggestion_next(),
            Message::ComposerSuggestionPrev => self.composer.suggestion_prev(),
            Message::ComposerSuggestionAccept => self.composer.accept_suggestion(),
            Message::ComposerSuggestionDismiss => self.composer.dismiss_suggestions(),
            Message::ComposerSuggestionPick(index) => {
                while self.composer.active_suggestion() != index {
                    let before = self.composer.active_suggestion();
                    self.composer.suggestion_next();
                    if self.composer.active_suggestion() == before {
                        break;
                    }
                }
                self.composer.accept_suggestion();
                return focus_code_editor();
            }
            Message::ComposerClose => {
                self.composer.close();
                self.sync_terminal_focus();
            }
            Message::ComposerSend => {
                let mode = self
                    .composer
                    .open_session()
                    .and_then(|id| self.terminals.get(&id))
                    .map(|t| t.emulator().mode())
                    .unwrap_or_default();
                // Numa sessao de agente, `!cmd` roda localmente e nao vai ao modelo.
                let agent = self
                    .composer
                    .open_session()
                    .is_some_and(|id| self.is_agent_session(id));
                let submission = if agent {
                    match self.composer.take_agent_submission(mode) {
                        Some(crate::composer::AgentSubmission::Local(session_id, id, command)) => {
                            // O compositor segue aberto e com foco para a proxima mensagem.
                            return Task::batch([
                                self.run_composer_local(session_id, id, command),
                                focus_code_editor(),
                            ]);
                        }
                        Some(crate::composer::AgentSubmission::Pty(session_id, payload)) => {
                            Some((session_id, payload))
                        }
                        None => None,
                    }
                } else {
                    self.composer.take_submission(mode)
                };
                if let Some((session_id, payload)) = submission {
                    if let Some(term) = self.terminals.get_mut(&session_id) {
                        term.scroll_to_bottom();
                        term.clear_selection();
                        term.acknowledge_credential_prompt();
                    }
                    if let Some(tracker) = self.agent_trackers.get_mut(&session_id) {
                        tracker.on_user_input();
                    }
                    self.write_to_pty(session_id, &payload);
                    self.sync_terminal_focus();
                }
            }
            Message::ComposerLocalFinished(session_id, id, result) => {
                let result = result.unwrap_or_else(|| crate::bang_command::LocalOutput {
                    output: tr("O comando foi interrompido").to_string(),
                    exit_code: None,
                    timed_out: false,
                });
                self.composer.finish_local(session_id, id, result);
            }
            Message::ComposerLocalRemove(session_id, id) => {
                self.composer.remove_local(session_id, id);
            }
            Message::ComposerLocalCopy(session_id, id) => {
                if let Some(run) = self
                    .composer
                    .local_runs(session_id)
                    .iter()
                    .find(|r| r.id == id)
                {
                    self.block_notice = Some(tr("Saída copiada").to_string());
                    return iced::clipboard::write(run.output.clone());
                }
            }
            Message::SendInterrupt => {
                self.send_interrupt_to_active();
            }
            Message::ClearTerminal => {
                self.clear_active_terminal();
            }
            Message::PtyWakeupReady(tx) => {
                if let Ok(mut slot) = self.pty_wakeup_tx.lock() {
                    *slot = Some(tx);
                }
                return self.drain_all_ptys();
            }
            Message::PollPty => {
                return self.drain_all_ptys();
            }
        }

        Task::none()
    }

    fn handle_activity_select(&mut self, item: ActivityItem) -> Task<Message> {
        let same = self.active_activity == item;
        self.active_activity = item;

        match item {
            ActivityItem::Browser => {
                let tab_id = self.open_tool_tab(ToolTabKind::Browser);
                if let Some(tabs) = self.active_tabs_mut() {
                    tabs.select_tab(tab_id);
                }
                self.sync_terminal_focus();
                return text_input::focus(text_input::Id::new("orbit-browser-address-input"));
            }
            ActivityItem::Notes => {
                let tab_id = self.open_tool_tab(ToolTabKind::Notes);
                if let Some(tabs) = self.active_tabs_mut() {
                    tabs.select_tab(tab_id);
                }
                self.notes.set_open(true);
                self.notes.rescan(&self.config.vaults);
            }
            ActivityItem::Orchestrator => {
                let tab_id = self.open_tool_tab(ToolTabKind::Orchestrator);
                if let Some(tabs) = self.active_tabs_mut() {
                    tabs.select_tab(tab_id);
                }
            }
            ActivityItem::Git => {
                // A pasta vem do terminal ou arquivo ativo antes de a aba do Git assumir.
                let cwd = self
                    .active_live_cwd()
                    .or_else(|| self.active_workspace_root());
                let tab_id = self.open_tool_tab(ToolTabKind::Git);
                if let Some(tabs) = self.active_tabs_mut() {
                    tabs.select_tab(tab_id);
                }
                let task = self
                    .git_view
                    .open(cwd.or_else(|| self.git_view.root().map(Path::to_path_buf)))
                    .map(Message::GitView);
                if same {
                    self.sidebar_visible = !self.sidebar_visible;
                } else {
                    self.sidebar_visible = true;
                }
                self.sync_terminal_focus();
                return task;
            }
            ActivityItem::Sessions | ActivityItem::Files => {}
        }

        if same {
            self.sidebar_visible = !self.sidebar_visible;
        } else if item != ActivityItem::Browser {
            self.sidebar_visible = true;
        }

        if item == ActivityItem::Files {
            if !self.explorer.is_open() {
                self.explorer.toggle();
            }
            self.persist_state();
        } else if item == ActivityItem::Notes {
            self.persist_state();
        }

        if item == ActivityItem::Browser {
            self.persist_state();
        }

        self.sync_terminal_focus();
        Task::none()
    }

    fn sync_active_tool_tab(&mut self) {
        match self.active_tab().and_then(TerminalTab::tool_kind) {
            Some(ToolTabKind::Notes) => {
                self.notes.set_open(true);
                if self.notes.index().notes().is_empty() {
                    self.notes.rescan(&self.config.vaults);
                }
            }
            Some(ToolTabKind::Browser) => {}
            Some(ToolTabKind::Orchestrator) | Some(ToolTabKind::Git) | None => {}
        }
    }

    fn open_tool_tab(&mut self, kind: ToolTabKind) -> TabId {
        self.active_tabs_mut()
            .expect("active workspace has a tab manager")
            .open_tool_tab(kind)
    }

    fn view_activity_sidebar(&self) -> Element<'_, Message> {
        match self.active_activity {
            ActivityItem::Sessions => self.view_sidebar(),
            ActivityItem::Files => self.view_explorer_panel(),
            ActivityItem::Git => {
                git_view::sidebar(&self.git_view, self.active_tokens, self.git_mono_font())
                    .map(Message::GitView)
            }
            ActivityItem::Notes if !self.config.panels.notes => self.view_sidebar(),
            ActivityItem::Notes => container(self.view_notes_sidebar())
                .width(Length::Fixed(248.0))
                .height(Length::Fill)
                .style(theme::sidebar_container)
                .into(),
            ActivityItem::Orchestrator => self.view_orchestrator_sidebar(),
            ActivityItem::Browser => self.view_sidebar(),
        }
    }

    fn view_orchestrator_sidebar(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let orch = &self.orchestrator;
        if !orch.history.is_empty() || orch.is_active() {
            return self.view_orchestrator_runs();
        }
        let content = column![
            row![
                icons::icon(Icon::GitFork, 14.0, tokens.accent),
                text(tr("Execuções"))
                    .size(12)
                    .font(tokens.font_medium())
                    .color(tokens.text_secondary),
            ]
            .spacing(7)
            .align_y(Alignment::Center),
            vertical_space(),
            container(
                column![
                    icons::icon(Icon::GitFork, 22.0, tokens.text_muted),
                    text(tr("Nenhuma execução"))
                        .size(13)
                        .font(tokens.font_medium())
                        .color(tokens.text_secondary),
                    ui_text(
                        tr("Inicie uma tarefa para escolher e acompanhar agentes."),
                        tokens
                    )
                    .size(11)
                    .color(tokens.text_muted),
                    button(ui_text(tr("Nova tarefa"), tokens).size(11))
                        .padding([6, 12])
                        .style(theme::primary_button)
                        .on_press_maybe(
                            self.detected_agents
                                .iter()
                                .any(|a| a.is_available())
                                .then_some(Message::OpenAgentPicker)
                        ),
                ]
                .spacing(9)
                .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .center_x(Length::Fill)
            .padding(12)
            .style(theme::sidebar_empty_card),
            vertical_space(),
        ]
        .spacing(10)
        .padding(12)
        .width(Length::Fill)
        .height(Length::Fill);

        container(content)
            .width(Length::Fixed(248.0))
            .height(Length::Fill)
            .style(theme::sidebar_container)
            .into()
    }

    /// Sidebar list of runs: live run on top, then persisted history.
    fn view_orchestrator_runs(&self) -> Element<'_, Message> {
        use orbit_core::orchestrator_history::{relative_time, RunOutcome};
        let tokens = self.active_tokens;
        let orch = &self.orchestrator;
        let now = chrono::Local::now().fixed_offset();
        let current = orch.current_run_id();

        let item = |dot: Color,
                    title: String,
                    meta: String,
                    active: bool,
                    msg: Option<Message>|
         -> Element<'_, Message> {
            button(
                row![
                    container(Space::new(6, 6)).style(theme::status_dot(dot, 6.0)),
                    column![
                        text(crate::orchestrator_ui::truncate_chars(&title, 24))
                            .size(13)
                            .font(tokens.font_medium())
                            .color(tokens.text_primary)
                            .wrapping(Wrapping::None),
                        ui_text(meta, tokens).size(11).color(tokens.text_muted),
                    ]
                    .spacing(3),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([9, 10])
            .style(theme::explorer_row_button(active))
            .on_press_maybe(msg)
            .into()
        };

        let mut list = column![].spacing(0);
        if orch.is_active() {
            let (done, total) = orch.progress();
            let meta = if total == 0 {
                tr("planejando").to_string()
            } else if orch.phase == Phase::Review {
                tr("aguardando execução").to_string()
            } else {
                trf(
                    "em andamento · {done} de {total} etapas",
                    &[("done", &done), ("total", &total)],
                )
            };
            list = list.push(item(tokens.accent, orch.task.clone(), meta, true, None));
            list = list.push(horizontal_rule(1).style(theme::hairline_rule));
        }
        for rec in &orch.history {
            if orch.is_live_record(&rec.id) {
                // A rerun step: the run is already listed on top as live.
                continue;
            }
            let (done, total) = rec.progress();
            let dot = match rec.outcome() {
                RunOutcome::Ok => tokens.success,
                RunOutcome::Failed => tokens.danger,
                RunOutcome::Stopped => tokens.warning,
            };
            let meta = format!(
                "{} · {}",
                relative_time(&rec.started_at, now),
                trf(
                    "{done} de {total} etapas",
                    &[("done", &done), ("total", &total)]
                )
            );
            list = list.push(item(
                dot,
                rec.task.clone(),
                meta,
                current == Some(rec.id.as_str()),
                (!orch.is_active()).then(|| Message::OrchestratorOpenRun(rec.id.clone())),
            ));
            list = list.push(horizontal_rule(1).style(theme::hairline_rule));
        }

        let new_button = button(
            row![
                icons::icon(Icon::Plus, 12.0, tokens.text_secondary),
                ui_text(tr("Nova"), tokens)
                    .size(12)
                    .color(tokens.text_secondary),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        )
        .padding([4, 8])
        .style(theme::chrome_ghost_button)
        .on_press_maybe((!orch.is_active()).then_some(Message::OrchestratorNew));

        let content = column![
            row![
                ui_text(tr("Execuções"), tokens)
                    .size(12)
                    .font(tokens.font_semibold())
                    .color(tokens.text_muted)
                    .width(Length::Fill),
                new_button,
            ]
            .align_y(Alignment::Center)
            .padding([0, 4]),
            scrollable(list).height(Length::Fill),
        ]
        .spacing(8)
        .padding(12)
        .width(Length::Fill)
        .height(Length::Fill);

        container(content)
            .width(Length::Fixed(248.0))
            .height(Length::Fill)
            .style(theme::sidebar_container)
            .into()
    }

    fn view_inspector(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let title = self
            .active_tab()
            .map(|tab| self.tab_display_title(tab))
            .unwrap_or_else(|| "Workspace".to_string());
        let path = self
            .active_file_id()
            .and_then(|id| self.editors.get(&id))
            .map(|doc| {
                if doc.is_virtual() {
                    doc.file_name()
                } else {
                    doc.path.display().to_string()
                }
            })
            .or_else(|| {
                self.active_workspace()
                    .map(|workspace| workspace.cwd.display().to_string())
            })
            .unwrap_or_else(|| ".".to_string());
        let project_links = self
            .active_workspace()
            .map(|workspace| workspace.project_links.as_slice())
            .unwrap_or_default();
        let mut link_rows = column![].spacing(4);
        if project_links.is_empty() {
            link_rows = link_rows.push(
                ui_text(tr("Nenhum link configurado para este projeto."), tokens)
                    .size(11)
                    .color(tokens.text_muted),
            );
        } else {
            for link in project_links {
                link_rows = link_rows.push(
                    button(
                        row![
                            icons::icon(Icon::Link, 12.0, tokens.accent),
                            column![
                                text(link.name.clone())
                                    .size(11)
                                    .font(tokens.font_medium())
                                    .color(tokens.text_primary),
                                ui_text(link.url.clone(), tokens)
                                    .size(10)
                                    .color(tokens.text_muted),
                            ]
                            .spacing(2),
                        ]
                        .spacing(7)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([6, 8])
                    .style(theme::nav_item_button(false))
                    .on_press(Message::OpenProjectLinkUrl(link.url.clone())),
                );
            }
        }

        let header = row![
            icons::icon(Icon::Sidebar, 14.0, tokens.accent),
            text(tr("Contexto"))
                .size(12)
                .font(tokens.font_medium())
                .color(tokens.text_secondary),
            horizontal_space(),
            button(icons::icon(Icon::Close, 12.0, tokens.text_muted))
                .padding([4, 5])
                .style(theme::icon_ghost_button)
                .on_press(Message::Shortcut(AppShortcut::ToggleInspector)),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        let content = column![
            header,
            horizontal_rule(1).style(theme::subtle_rule),
            text(title)
                .size(13)
                .font(tokens.font_medium())
                .color(tokens.text_primary),
            ui_text(path, tokens).size(11).color(tokens.text_muted),
            vertical_space(),
            text(tr("Links do projeto"))
                .size(11)
                .font(tokens.font_semibold())
                .color(tokens.text_secondary),
            scrollable(link_rows)
                .height(Length::Fill)
                .style(theme::subtle_scrollbar),
            button(ui_text(tr("Gerenciar links"), tokens).size(11))
                .padding([6, 9])
                .style(theme::secondary_button)
                .on_press(Message::OpenProjectLinksModal),
        ]
        .spacing(8)
        .padding(12)
        .width(Length::Fill)
        .height(Length::Fill);

        container(content)
            .width(Length::Fixed(320.0))
            .height(Length::Fill)
            .style(theme::sidebar_container)
            .into()
    }

    fn panel_widths(&self) -> PanelWidths {
        let focus = self.focus_mode.is_on();
        let inspector_width = if self.inspector_visible && !focus {
            321.0
        } else {
            0.0
        };
        let flow_width = if self.agent_flow_shown() {
            AGENT_FLOW_WIDTH + 1.0
        } else {
            0.0
        };
        let rail_width = if focus { 0.0 } else { ACTIVITY_BAR_WIDTH };
        let content_width = (self.window_size.width
            - rail_width
            - theme::dim::PANEL_MARGIN_RIGHT
            - inspector_width
            - flow_width)
            .max(0.0);
        compute_panel_widths_with_sidebar(
            content_width,
            self.sidebar_visible && !focus,
            false,
            false,
            false,
        )
    }

    pub fn view(&self, window: window::Id) -> Element<'_, Message> {
        if let Some(detached) = self.view_detached_window(window) {
            return detached;
        }
        let tokens = self.active_tokens;
        let focus = self.focus_mode.is_on();
        let main_pane = self.view_main_pane();

        // Inside the single content panel: hairlines only between columns.
        // No modo foco, sidebar e inspetor somem mesmo se algo os religar por
        // atalho enquanto ele esta ligado; sair restaura o estado guardado.
        let mut panel_row = row![].height(Length::Fill).width(Length::Fill);
        if self.sidebar_visible && !focus {
            panel_row = panel_row
                .push(self.view_activity_sidebar())
                .push(vertical_rule(1).style(theme::hairline_rule));
        }
        if self.config.vertical_tabs && !focus {
            panel_row = panel_row
                .push(self.view_vertical_tabs())
                .push(vertical_rule(1).style(theme::hairline_rule));
        }
        panel_row = panel_row.push(main_pane);
        if self.agent_flow_shown() {
            panel_row = panel_row
                .push(vertical_rule(1).style(theme::hairline_rule))
                .push(self.view_agent_flow());
        }
        if self.inspector_visible && !focus {
            panel_row = panel_row
                .push(vertical_rule(1).style(theme::hairline_rule))
                .push(self.view_inspector());
        }

        let chrome_fill = Color {
            a: tokens.bg_chrome.a * tokens.panel_surface_alpha,
            ..tokens.bg_chrome
        };
        let panel_frame = PanelFrame {
            chrome: chrome_fill,
            ring: tokens
                .is_light
                .then(|| Color::from_rgba(0.0, 0.0, 0.0, 0.05)),
            radius: theme::radius::PANEL,
        };
        let panel = stack![
            container(panel_row)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(theme::content_panel),
            panel_frame.view(),
        ]
        .width(Length::Fill)
        .height(Length::Fill);

        let mut body_row = row![].height(Length::Fill).width(Length::Fill);
        if !focus {
            body_row = body_row.push(self.view_activity_bar());
        }
        let body_row = body_row.push(panel).push(Space::new(
            Length::Fixed(theme::dim::PANEL_MARGIN_RIGHT),
            Length::Shrink,
        ));

        let shell_col = column![self.view_topbar(), body_row, self.view_status_bar()]
            .width(Length::Fill)
            .height(Length::Fill);

        let mut base: Element<'_, Message> = container(shell_col)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::chrome_container)
            .into();
        if self.config.background.scope == BackgroundScope::Window {
            let term_bg = self.active_tokens.terminal_palette.default_bg;
            let base_color = Color::from_rgb8(term_bg.r, term_bg.g, term_bg.b);
            if let Some(bg_widget) = self
                .background_image
                .view_background(&self.config.background, base_color)
            {
                base = stack![bg_widget, base]
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .into();
            }
        }
        if let Some(floating) = self.view_floating_panel() {
            base = stack![base, floating]
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
        }
        if !self.window_maximized {
            base = stack![
                base,
                window_chrome::resize_overlay(Message::WindowResizeStart)
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
        }

        if let Some(list) = self.view_tab_switcher() {
            // Sobreposicao central sem escurecer o fundo nem mexer no layout.
            let overlay = container(list)
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill);
            return stack![base, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
        }

        if let Some(ref pending) = self.pending_close {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::CloseGuard(CloseChoice::Cancel));
            let modal = close_guard::view(pending, self.active_tokens).map(Message::CloseGuard);
            let overlay = container(mouse_area(modal).on_press(Message::Noop))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .padding(Padding {
                    top: 110.0,
                    right: 24.0,
                    bottom: 24.0,
                    left: 24.0,
                });
            return stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
        }

        if self.first_run_open {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::FirstRunClose);
            let overlay = container(mouse_area(self.view_first_run()).on_press(Message::Noop))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .padding(Padding {
                    top: 90.0,
                    right: 24.0,
                    bottom: 24.0,
                    left: 24.0,
                });
            return stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
        }

        if let Some(ref dirty_action) = self.pending_dirty_close {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::DirtyCloseCancel);

            let overlay = container(self.view_dirty_close_modal(dirty_action))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .padding(Padding {
                    top: 110.0,
                    right: 24.0,
                    bottom: 24.0,
                    left: 24.0,
                });

            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if let Some(ref pending) = self.pending_paste {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::PasteGuard(PasteChoice::Cancel));

            let modal = paste_guard::view(
                pending,
                self.active_tokens,
                self.appearance.font_for_style(false, false),
            )
            .map(Message::PasteGuard);
            let overlay = container(mouse_area(modal).on_press(Message::Noop))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .padding(Padding {
                    top: 110.0,
                    right: 24.0,
                    bottom: 24.0,
                    left: 24.0,
                });

            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if let Some(ref pending) = self.pending_link_open {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::LinkOpenCancel);

            let overlay = container(self.view_link_confirm_modal(pending))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .padding(Padding {
                    top: 110.0,
                    right: 24.0,
                    bottom: 24.0,
                    left: 24.0,
                });

            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.peek.is_open() {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::Peek(link_peek::Msg::Close));
            let card = self
                .peek
                .view(
                    self.active_tokens,
                    self.appearance.font_for_style(false, false),
                    BrowserState::has_native_backend(),
                )
                .map(Message::Peek);
            let overlay = container(mouse_area(card).on_press(Message::Peek(link_peek::Msg::Noop)))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .padding(Padding {
                    top: 72.0,
                    right: 24.0,
                    bottom: 48.0,
                    left: 24.0,
                });
            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.settings_open {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::CloseSettings);

            let overlay = container(self.view_settings_modal())
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .padding(Padding {
                    top: 44.0,
                    right: 24.0,
                    bottom: 24.0,
                    left: 24.0,
                });

            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.agent_run.is_some() {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::AgentRunClose);
            let overlay =
                container(mouse_area(self.view_agent_run()).on_press(Message::AgentRunNoop))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::Center)
                    .padding(Padding {
                        top: 56.0,
                        right: 24.0,
                        bottom: 40.0,
                        left: 24.0,
                    });
            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.processes.is_open() {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::ProcessesClose);

            let overlay =
                container(mouse_area(self.view_processes()).on_press(Message::ProcessesNoop))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::Center)
                    .padding(Padding {
                        top: 56.0,
                        right: 24.0,
                        bottom: 40.0,
                        left: 24.0,
                    });

            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.block_ai.is_open() {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::BlockAi(block_ai::Msg::Close));
            let panel = self
                .block_ai
                .view(
                    self.active_tokens,
                    self.appearance.font_for_style(false, false),
                )
                .map(Message::BlockAi);
            let overlay =
                container(mouse_area(panel).on_press(Message::BlockAi(block_ai::Msg::Noop)))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::Center)
                    .padding(Padding {
                        top: 96.0,
                        right: 24.0,
                        bottom: 40.0,
                        left: 24.0,
                    });
            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.snippet_runner.is_open() {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::SnippetRunner(snippet_runner::Msg::Close));
            let panel = self
                .snippet_runner
                .view(
                    self.active_tokens,
                    self.appearance.font_for_style(false, false),
                )
                .map(Message::SnippetRunner);
            let overlay = container(
                mouse_area(panel).on_press(Message::SnippetRunner(snippet_runner::Msg::Noop)),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .padding(Padding {
                top: 56.0,
                right: 24.0,
                bottom: 40.0,
                left: 24.0,
            });
            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.git.is_open() {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::Git(git_panel::Msg::Close));

            let panel = self
                .git
                .view(
                    self.active_tokens,
                    self.appearance.font_for_style(false, false),
                )
                .map(Message::Git);
            let overlay = container(mouse_area(panel).on_press(Message::Git(git_panel::Msg::Noop)))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .padding(Padding {
                    top: 56.0,
                    right: 24.0,
                    bottom: 40.0,
                    left: 24.0,
                });

            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.docker.is_open() {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::Docker(docker_panel::Msg::Close));
            let panel = self
                .docker
                .view(
                    self.active_tokens,
                    self.appearance.font_for_style(false, false),
                )
                .map(Message::Docker);
            let overlay =
                container(mouse_area(panel).on_press(Message::Docker(docker_panel::Msg::Noop)))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::Center)
                    .padding(Padding {
                        top: 56.0,
                        right: 24.0,
                        bottom: 40.0,
                        left: 24.0,
                    });
            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.agent_options.is_open() {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::AgentOptions(agent_options::Msg::Close));
            let card = self
                .agent_options
                .view(self.active_tokens)
                .map(Message::AgentOptions);
            let overlay = container(
                mouse_area(card).on_press(Message::AgentOptions(agent_options::Msg::Noop)),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .padding(Padding {
                top: 68.0,
                right: 24.0,
                bottom: 24.0,
                left: 24.0,
            });
            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.history.is_open() {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::History(history_search::Msg::Close));
            let card = self
                .history
                .view(
                    self.active_tokens,
                    self.appearance.font_for_style(false, false),
                )
                .map(Message::History);
            let overlay =
                container(mouse_area(card).on_press(Message::History(history_search::Msg::Noop)))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::Center)
                    .padding(Padding {
                        top: 68.0,
                        right: 24.0,
                        bottom: 24.0,
                        left: 24.0,
                    });
            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.block_filter.is_open() {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::BlockFilter(block_filter::Msg::Close));
            let card = self
                .block_filter
                .view(
                    self.active_tokens,
                    self.appearance.font_for_style(false, false),
                )
                .map(Message::BlockFilter);
            let overlay =
                container(mouse_area(card).on_press(Message::BlockFilter(block_filter::Msg::Noop)))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::Center)
                    .padding(Padding {
                        top: 68.0,
                        right: 24.0,
                        bottom: 24.0,
                        left: 24.0,
                    });
            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.global.is_open() {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::Global(global_search::Msg::Close));
            let card = self
                .global
                .view(
                    self.active_tokens,
                    self.appearance.font_for_style(false, false),
                )
                .map(Message::Global);
            let overlay =
                container(mouse_area(card).on_press(Message::Global(global_search::Msg::Noop)))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::Center)
                    .padding(Padding {
                        top: 56.0,
                        right: 24.0,
                        bottom: 24.0,
                        left: 24.0,
                    });
            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.azure.is_open() {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::Azure(crate::azure_panel::Msg::Close));
            let card = self
                .azure
                .view(
                    self.active_tokens,
                    self.appearance.font_for_style(false, false),
                )
                .map(Message::Azure);
            let overlay =
                container(mouse_area(card).on_press(Message::Azure(crate::azure_panel::Msg::Noop)))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::Center)
                    .padding(Padding {
                        top: 56.0,
                        right: 24.0,
                        bottom: 24.0,
                        left: 24.0,
                    });
            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.project_links_open {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::CloseProjectLinksModal);

            let overlay = container(self.view_project_links_modal())
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .padding(Padding {
                    top: 48.0,
                    right: 24.0,
                    bottom: 24.0,
                    left: 24.0,
                });

            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.agent_inbox_open {
            // Sem escurecer o fundo: a lista e um menu leve preso a barra de status.
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill),
            )
            .on_press(Message::AgentInbox(agent_inbox::Msg::Close));
            let entries = self.agent_inbox_entries();
            let panel = agent_inbox::view(
                entries,
                self.active_session_id(),
                chrono::Utc::now(),
                self.active_tokens,
            )
            .map(Message::AgentInbox);
            let overlay =
                container(mouse_area(panel).on_press(Message::AgentInbox(agent_inbox::Msg::Noop)))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::End)
                    .align_y(Alignment::End)
                    .padding(Padding {
                        top: 56.0,
                        right: 12.0,
                        bottom: STATUS_BAR_HEIGHT + 6.0,
                        left: 12.0,
                    });
            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.agent_picker_open {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::CloseAgentPicker);

            let overlay = container(self.view_agent_picker())
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .padding(Padding {
                    top: 72.0,
                    right: 24.0,
                    bottom: 24.0,
                    left: 24.0,
                });

            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.file_finder.is_open() {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::QuickOpenClose);

            let overlay = container(self.view_file_finder())
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .padding(Padding {
                    top: 68.0,
                    right: 24.0,
                    bottom: 24.0,
                    left: 24.0,
                });

            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.palette.is_open() {
            let backdrop = mouse_area(
                container(horizontal_space())
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::palette_backdrop),
            )
            .on_press(Message::PaletteClose);

            let overlay = container(self.view_command_palette())
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .padding(Padding {
                    top: 68.0,
                    right: 24.0,
                    bottom: 24.0,
                    left: 24.0,
                });

            stack![base, backdrop, overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else {
            base
        }
    }

    /// Com a area de Git na tela, aponta para o repositorio do workspace ativo quando ela
    /// ainda nao tem um ou mostra o de outro workspace.
    fn sync_git_view(&mut self) -> Task<Message> {
        if !self.git_tab_active() {
            return Task::none();
        }
        let Some(ws_root) = self.active_workspace_root() else {
            return Task::none();
        };
        let same_place = self
            .git_view
            .cwd()
            .is_some_and(|cwd| cwd.starts_with(&ws_root) || ws_root.starts_with(cwd))
            || self
                .git_view
                .root()
                .is_some_and(|root| ws_root.starts_with(root));
        if same_place {
            return Task::none();
        }
        self.git_view.open(Some(ws_root)).map(Message::GitView)
    }

    /// A aba ativa e a area de Git.
    fn git_tab_active(&self) -> bool {
        self.active_tab()
            .and_then(TerminalTab::tool_kind)
            .is_some_and(|kind| kind == ToolTabKind::Git)
    }

    /// Fonte mono do terminal, usada em hashes e diffs da area de Git.
    fn git_mono_font(&self) -> iced::Font {
        self.appearance.font_for_style(false, false)
    }

    fn view_activity_bar(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;

        let activity_slot =
            |icon_kind: Icon, label: &'static str, active: bool, msg: Message, connected: bool| {
                let icon_color = if active {
                    tokens.text_primary
                } else {
                    tokens.text_muted
                };

                let btn = button(
                    container(icons::icon(icon_kind, 18.0, icon_color))
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .center_x(Length::Fill)
                        .center_y(Length::Fill),
                )
                .width(Length::Fixed(36.0))
                .height(Length::Fixed(36.0))
                .padding(0)
                .style(theme::activity_bar_button(active))
                .on_press(msg);

                let btn_el: Element<'_, Message> = if connected {
                    let ring = container(Space::new(Length::Fixed(6.0), Length::Fixed(6.0)))
                        .style(theme::status_dot(tokens.success, 6.0))
                        .padding(0);
                    let ring = container(ring)
                        .padding(2)
                        .style(theme::status_dot(tokens.bg_chrome, 10.0));
                    stack![
                        btn,
                        container(ring)
                            .width(Length::Fixed(36.0))
                            .height(Length::Fixed(36.0))
                            .align_x(alignment::Horizontal::Right)
                            .align_y(alignment::Vertical::Bottom)
                            .padding([2, 2]),
                    ]
                    .into()
                } else {
                    btn.into()
                };

                // Barra de acento na borda esquerda marca a secao aberta, alem do fundo.
                let marker = container(Space::new(Length::Fixed(3.0), Length::Fixed(18.0)))
                    .style(theme::rail_marker(active));
                let slot_row = stack![
                    container(btn_el)
                        .width(Length::Fixed(ACTIVITY_BAR_WIDTH))
                        .center_x(Length::Fixed(ACTIVITY_BAR_WIDTH)),
                    container(marker)
                        .height(Length::Fixed(36.0))
                        .center_y(Length::Fixed(36.0)),
                ];

                tooltip(
                    slot_row,
                    container(
                        text(label)
                            .size(11)
                            .font(tokens.font_medium())
                            .color(tokens.text_primary),
                    )
                    .padding([4, 8])
                    .style(theme::tooltip_box),
                    tooltip::Position::Right,
                )
                .gap(6)
            };

        let settings_active = self.settings_open;
        let is_active = |item: ActivityItem| !settings_active && self.active_activity == item;

        let mut top_group = Column::new()
            .push(activity_slot(
                Icon::Terminal,
                tr("Sessões e Workspaces"),
                is_active(ActivityItem::Sessions),
                Message::ActivitySelect(ActivityItem::Sessions),
                false,
            ))
            .push(activity_slot(
                Icon::FolderTree,
                tr("Arquivos do projeto"),
                is_active(ActivityItem::Files),
                Message::ActivitySelect(ActivityItem::Files),
                false,
            ))
            .push(activity_slot(
                Icon::GitBranch,
                "Git",
                is_active(ActivityItem::Git),
                Message::ActivitySelect(ActivityItem::Git),
                false,
            ));
        if self.config.panels.notes {
            top_group = top_group.push(activity_slot(
                Icon::FileText,
                tr("Notas (Vault)"),
                is_active(ActivityItem::Notes),
                Message::ActivitySelect(ActivityItem::Notes),
                false,
            ));
        }
        let top_group = top_group
            .push(activity_slot(
                Icon::GitFork,
                tr("Orquestrador e Agentes"),
                is_active(ActivityItem::Orchestrator),
                Message::ActivitySelect(ActivityItem::Orchestrator),
                false,
            ))
            .push(activity_slot(
                Icon::Globe,
                tr("Navegador integrado"),
                is_active(ActivityItem::Browser),
                Message::ActivitySelect(ActivityItem::Browser),
                false,
            ))
            .spacing(6)
            .align_x(Alignment::Center);

        let settings_msg = if self.settings_open {
            Message::CloseSettings
        } else {
            Message::OpenSettings
        };
        let remote_connected = self.remote.status == crate::remote::ConnectionStatus::Connected;
        let remote_active = settings_active && self.settings_section == SettingsSection::Remote;
        let bottom_group = column![
            activity_slot(
                Icon::Smartphone,
                tr("Acesso remoto"),
                remote_active,
                Message::Remote(RemoteMsg::OpenSettings),
                remote_connected,
            ),
            activity_slot(
                Icon::Settings,
                tr("Configurações e Temas"),
                settings_active && !remote_active,
                settings_msg,
                false,
            ),
        ]
        .spacing(6)
        .align_x(Alignment::Center);

        let bar = column![top_group, vertical_space(), bottom_group]
            .width(Length::Fixed(ACTIVITY_BAR_WIDTH))
            .height(Length::Fill)
            .padding([4, 0])
            .align_x(Alignment::Center);

        container(bar)
            .width(Length::Fixed(ACTIVITY_BAR_WIDTH))
            .height(Length::Fill)
            .style(theme::activity_bar_container)
            .into()
    }

    /// Canto direito de uma sessão na barra lateral: o botão de fechar sob o mouse,
    /// senão `idle` (o ponto de estado do agente, ou nada).
    fn sidebar_session_trailing<'a>(
        &self,
        session_id: SessionId,
        idle: Element<'a, Message>,
    ) -> Element<'a, Message> {
        let tokens = self.active_tokens;
        let content: Element<'a, Message> = if self.hovered_sidebar_session == Some(session_id) {
            button(
                container(icons::icon(Icon::Close, 10.0, tokens.text_muted))
                    .center_x(Length::Fixed(16.0))
                    .center_y(Length::Fixed(16.0)),
            )
            .width(Length::Fixed(16.0))
            .height(Length::Fixed(16.0))
            .padding(0)
            .style(theme::tab_close_button)
            .on_press(Message::CloseSession(session_id))
            .into()
        } else {
            idle
        };
        container(content)
            .center_x(Length::Fixed(16.0))
            .center_y(Length::Fixed(16.0))
            .into()
    }

    /// Item da lista de sessões: botão do meio fecha, botão direito abre o menu.
    fn sidebar_session_item<'a>(
        &self,
        session_id: SessionId,
        item: impl Into<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        let tokens = self.active_tokens;
        let mut body = column![item.into()].spacing(2);
        if self.sidebar_menu_session == Some(session_id) {
            let close = button(
                row![
                    icons::icon(Icon::Close, 11.0, tokens.text_secondary),
                    ui_text(tr("Fechar"), tokens).size(12),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([5, 10])
            .style(theme::nav_item_button(false))
            .on_press(Message::CloseSession(session_id));
            body = body.push(
                container(close)
                    .padding(3)
                    .width(Length::Fill)
                    .style(theme::palette_card),
            );
        }
        mouse_area(body)
            .on_middle_press(Message::CloseSession(session_id))
            .on_right_press(Message::SidebarSessionMenu(session_id))
            .on_enter(Message::SidebarSessionHover(Some(session_id)))
            .on_exit(Message::SidebarSessionHover(None))
            .into()
    }

    fn view_sidebar(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let active_session = self.active_session_id();
        let can_remove_ws = self.workspaces.len() > 1;
        let header = row![
            text("WORKSPACES")
                .size(10)
                .font(tokens.font_semibold())
                .color(tokens.text_muted),
            horizontal_space(),
            button(icons::icon(Icon::Sidebar, 14.0, tokens.text_muted))
                .padding([4, 6])
                .style(theme::icon_ghost_button)
                .on_press(Message::Shortcut(AppShortcut::ToggleSidebar)),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let mut ws_list = column![].spacing(4);
        for ws in &self.workspaces {
            let active = ws.id == self.active_workspace;
            let tab_count = self
                .workspace_tabs
                .get(&ws.id)
                .map(TabManager::len)
                .unwrap_or(0);

            let ws_row = row![
                icons::icon(
                    Icon::Folder,
                    14.0,
                    if active {
                        tokens.accent
                    } else {
                        tokens.text_muted
                    },
                ),
                text(&ws.name)
                    .size(13)
                    .font(if active {
                        tokens.font_medium()
                    } else {
                        tokens.font_regular()
                    })
                    .color(if active {
                        tokens.text_primary
                    } else {
                        tokens.text_secondary
                    }),
                horizontal_space(),
                container(ui_text(format!("{tab_count}"), tokens).size(10))
                    .padding([1, 6])
                    .style(theme::count_pill(active)),
            ]
            .spacing(8)
            .align_y(Alignment::Center);

            let select_btn = button(ws_row)
                .width(Length::Fill)
                .padding([7, 10])
                .style(theme::nav_item_button(active))
                .on_press(Message::SelectWorkspace(ws.id));

            if can_remove_ws {
                let remove_btn = button(icons::icon(Icon::Close, 12.0, tokens.text_muted))
                    .padding([6, 6])
                    .style(theme::danger_ghost_button)
                    .on_press(Message::RemoveWorkspace(ws.id));
                ws_list = ws_list.push(
                    row![select_btn, remove_btn]
                        .spacing(4)
                        .align_y(Alignment::Center),
                );
            } else {
                ws_list = ws_list.push(select_btn);
            }
        }

        let ws_header = row![
            text("WORKSPACES")
                .size(10)
                .font(tokens.font_semibold())
                .color(tokens.text_muted),
            horizontal_space(),
            button(icons::icon(
                if self.new_workspace_form_open {
                    Icon::Close
                } else {
                    Icon::Plus
                },
                13.0,
                tokens.text_muted,
            ))
            .padding([3, 4])
            .style(theme::icon_ghost_button)
            .on_press(Message::ToggleNewWorkspaceForm),
        ]
        .align_y(Alignment::Center);

        let mut workspace_section = column![ws_header, ws_list].spacing(8);

        if self.new_workspace_form_open {
            let name_input = text_input(tr("Nome (opcional)"), &self.new_workspace_name_input)
                .id(self.new_workspace_name_input_id.clone())
                .on_input(Message::NewWorkspaceNameChanged)
                .on_submit(Message::ConfirmNewWorkspace)
                .font(tokens.font_regular())
                .padding([6, 8])
                .size(12)
                .style(theme::command_input_style);

            let path_input = text_input(tr("Pasta do workspace"), &self.new_workspace_path_input)
                .id(text_input::Id::new("orbit-new-workspace-path"))
                .on_input(Message::NewWorkspacePathChanged)
                .on_submit(Message::ConfirmNewWorkspace)
                .font(tokens.font_regular())
                .padding([6, 8])
                .size(12)
                .style(theme::command_input_style);
            let browse_button = tooltip(
                button(icons::icon(Icon::FolderOpen, 14.0, tokens.text_secondary))
                    .padding([6, 7])
                    .style(theme::secondary_button)
                    .on_press(Message::BrowseNewWorkspaceFolder(false)),
                container(
                    text(tr("Procurar pasta"))
                        .size(11)
                        .font(tokens.font_medium())
                        .color(tokens.text_primary),
                )
                .padding([4, 8])
                .style(theme::tooltip_box),
                tooltip::Position::Bottom,
            )
            .gap(6);
            let path_input = row![path_input, browse_button]
                .spacing(6)
                .align_y(Alignment::Center);

            let mut form_col = column![
                text(tr("Novo workspace"))
                    .size(11)
                    .font(tokens.font_medium())
                    .color(tokens.text_primary),
                name_input,
                path_input,
            ]
            .spacing(6);

            if let Some(ref err) = self.new_workspace_error {
                form_col =
                    form_col.push(ui_text(err.as_str(), tokens).size(11).color(tokens.danger));
            }

            form_col = form_col.push(
                row![
                    button(text(tr("Criar")).size(11).font(tokens.font_medium()))
                        .width(Length::Fill)
                        .padding([6, 8])
                        .style(theme::primary_button)
                        .on_press(Message::ConfirmNewWorkspace),
                    button(ui_text(tr("Cancelar"), tokens).size(11))
                        .padding([6, 8])
                        .style(theme::secondary_button)
                        .on_press(Message::CancelNewWorkspaceForm),
                ]
                .spacing(6),
            );

            workspace_section = workspace_section.push(
                container(form_col)
                    .padding(10)
                    .width(Length::Fill)
                    .style(theme::settings_section_card),
            );
        }

        let mut session_list = column![].spacing(4);
        let session_count = self
            .active_workspace()
            .map(|w| w.sessions.len())
            .unwrap_or(0);
        if let Some(ws) = self.active_workspace() {
            if ws.sessions.is_empty() {
                session_list = session_list.push(
                    container(
                        column![
                            text(tr("Nenhuma sessão aberta"))
                                .size(12)
                                .font(tokens.font_medium())
                                .color(tokens.text_secondary),
                            ui_text(tr("Use Ctrl+T ou os botões abaixo para começar."), tokens)
                                .size(11)
                                .color(tokens.text_muted),
                        ]
                        .spacing(3),
                    )
                    .padding([10, 10])
                    .width(Length::Fill)
                    .style(theme::sidebar_empty_card),
                );
            } else {
                for session in &ws.sessions {
                    let active = Some(session.id) == active_session;
                    let title = self.session_display_title(session.id, &session.title);

                    if session.kind == SessionKind::Agent {
                        let status = self.agent_status(session.id);
                        let status_color = agent_status_color(status, &tokens);
                        let is_waiting = status.is_waiting_input();
                        let dot_color = if is_waiting && !self.pulse_phase {
                            Color::from_rgba(status_color.r, status_color.g, status_color.b, 0.40)
                        } else {
                            status_color
                        };

                        let top_row = row![
                            icons::icon(
                                self.session_active_agent(session.id)
                                    .map_or(Icon::Agent, icons::agent_icon),
                                14.0,
                                status_color
                            ),
                            text(title)
                                .size(13)
                                .font(if active || is_waiting {
                                    tokens.font_medium()
                                } else {
                                    tokens.font_regular()
                                })
                                .color(if active || is_waiting {
                                    tokens.text_primary
                                } else {
                                    tokens.text_secondary
                                }),
                            horizontal_space(),
                            self.sidebar_session_trailing(session.id, status_dot(dot_color, 7.0)),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center);

                        let status_row = row![
                            Space::new(Length::Fixed(22.0), Length::Fixed(1.0)),
                            status_dot(status_color, 5.0),
                            ui_text(tr(status.label()), tokens)
                                .size(11)
                                .color(status_color),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center);

                        let btn = button(column![top_row, status_row].spacing(3))
                            .width(Length::Fill)
                            .padding([7, 10])
                            .style(theme::nav_item_button_with_alert(
                                active,
                                is_waiting,
                                self.pulse_phase,
                            ))
                            .on_press(Message::SelectSession(session.id));
                        session_list =
                            session_list.push(self.sidebar_session_item(session.id, btn));
                    } else {
                        let shell_row = row![
                            icons::icon(
                                Icon::Terminal,
                                14.0,
                                if active {
                                    tokens.accent
                                } else {
                                    tokens.text_muted
                                },
                            ),
                            text(title)
                                .size(13)
                                .font(if active {
                                    tokens.font_medium()
                                } else {
                                    tokens.font_regular()
                                })
                                .color(if active {
                                    tokens.text_primary
                                } else {
                                    tokens.text_secondary
                                }),
                            horizontal_space(),
                            self.sidebar_session_trailing(session.id, Space::new(0, 0).into()),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center);

                        let btn = button(shell_row)
                            .width(Length::Fill)
                            .padding([7, 10])
                            .style(theme::nav_item_button(active))
                            .on_press(Message::SelectSession(session.id));
                        session_list =
                            session_list.push(self.sidebar_session_item(session.id, btn));
                    }
                }
            }
        }

        let active_file_id = self.active_file_id();
        let open_file_ids: Vec<FileId> = self
            .active_tabs()
            .map(TabManager::file_ids)
            .unwrap_or_default();

        if !open_file_ids.is_empty() {
            let mut files_col = column![].spacing(4);
            for file_id in &open_file_ids {
                if let Some(doc) = self.editors.get(file_id) {
                    let is_active = active_file_id == Some(*file_id);
                    let mut file_row = row![
                        icons::icon(
                            Icon::File,
                            13.0,
                            if is_active {
                                tokens.accent
                            } else {
                                tokens.text_muted
                            },
                        ),
                        text(doc.file_name())
                            .size(12)
                            .font(if is_active {
                                tokens.font_medium()
                            } else {
                                tokens.font_regular()
                            })
                            .color(if is_active {
                                tokens.text_primary
                            } else {
                                tokens.text_secondary
                            }),
                        horizontal_space(),
                    ]
                    .spacing(7)
                    .align_y(Alignment::Center);

                    if doc.is_dirty() {
                        file_row = file_row.push(status_dot(tokens.accent, 6.0));
                    }

                    files_col = files_col.push(
                        button(file_row)
                            .width(Length::Fill)
                            .padding([6, 10])
                            .style(theme::nav_item_button(is_active))
                            .on_press(Message::SelectFile(*file_id)),
                    );
                }
            }

            session_list = session_list
                .push(Space::new(Length::Fixed(1.0), Length::Fixed(8.0)))
                .push(
                    row![
                        text(tr("Arquivos"))
                            .size(12)
                            .font(tokens.font_medium())
                            .color(tokens.text_muted),
                        horizontal_space(),
                        ui_text(format!("{}", open_file_ids.len()), tokens)
                            .size(10)
                            .color(tokens.text_muted),
                    ]
                    .align_y(Alignment::Center),
                )
                .push(files_col);
        }

        // Project links section for the active workspace
        let ws_project_links: Vec<ProjectLink> = self
            .active_workspace()
            .map(|w| w.project_links.clone())
            .unwrap_or_default();
        let active_remote = self
            .workspace_remotes
            .get(&self.active_workspace)
            .and_then(|r| r.as_ref());

        let mut links_col = column![].spacing(4);
        if ws_project_links.is_empty() {
            if let Some(remote) = active_remote {
                let label = if remote.is_github() {
                    trf(
                        "Sugerir links ({owner}/{repo})",
                        &[("owner", &remote.owner), ("repo", &remote.repo)],
                    )
                } else {
                    trf("Adicionar repo ({repo})", &[("repo", &remote.repo)])
                };
                links_col = links_col.push(
                    button(
                        row![
                            icons::icon(Icon::Plus, 12.0, tokens.accent),
                            ui_text(label, tokens).size(11).color(tokens.text_secondary),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([6, 8])
                    .style(theme::secondary_button)
                    .on_press(Message::ProjectLinkApplyGitHubSuggestions),
                );
            } else {
                links_col = links_col.push(
                    button(
                        row![
                            icons::icon(Icon::Plus, 12.0, tokens.text_muted),
                            ui_text(tr("Adicionar link do projeto"), tokens)
                                .size(11)
                                .color(tokens.text_muted),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([6, 8])
                    .style(theme::nav_item_button(false))
                    .on_press(Message::OpenProjectLinksModal),
                );
            }
        } else {
            for link in &ws_project_links {
                let link_row = row![
                    icons::icon(Icon::Link, 12.0, tokens.accent),
                    text(link.name.clone())
                        .size(12)
                        .font(tokens.font_regular())
                        .color(tokens.text_secondary),
                    horizontal_space(),
                    icons::icon(Icon::ExternalLink, 11.0, tokens.text_muted),
                ]
                .spacing(7)
                .align_y(Alignment::Center);

                links_col = links_col.push(
                    button(link_row)
                        .width(Length::Fill)
                        .padding([5, 10])
                        .style(theme::nav_item_button(false))
                        .on_press(Message::OpenProjectLinkUrl(link.url.clone())),
                );
            }
        }

        session_list = session_list
            .push(Space::new(Length::Fixed(1.0), Length::Fixed(10.0)))
            .push(
                row![
                    text(tr("Links do projeto"))
                        .size(12)
                        .font(tokens.font_medium())
                        .color(tokens.text_muted),
                    horizontal_space(),
                    button(icons::icon(Icon::Edit, 12.0, tokens.text_muted))
                        .padding([2, 4])
                        .style(theme::icon_ghost_button)
                        .on_press(Message::OpenProjectLinksModal),
                ]
                .align_y(Alignment::Center),
            )
            .push(links_col);

        let sessions_header = row![
            text(tr("Sessões"))
                .size(12)
                .font(tokens.font_medium())
                .color(tokens.text_muted),
            horizontal_space(),
            ui_text(format!("{session_count}"), tokens)
                .size(10)
                .color(tokens.text_muted),
        ]
        .align_y(Alignment::Center);

        let new_session_row = row![
            button(
                row![
                    icons::icon(Icon::Terminal, 13.0, tokens.text_secondary),
                    text("Shell").size(12).font(tokens.font_medium()),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([7, 10])
            .style(theme::secondary_button)
            .on_press(Message::NewSession(SessionKind::Shell)),
            button(
                row![
                    icons::icon(Icon::Agent, 13.0, tokens.accent_soft),
                    text(tr("Agente")).size(12).font(tokens.font_medium()),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([7, 10])
            .style(theme::secondary_button)
            .on_press(Message::OpenAgentPicker),
        ]
        .spacing(6);

        let content = column![
            header,
            horizontal_rule(1).style(theme::subtle_rule),
            workspace_section,
            horizontal_rule(1).style(theme::subtle_rule),
            sessions_header,
            scrollable(session_list)
                .height(Length::Fill)
                .style(theme::subtle_scrollbar),
            new_session_row,
        ]
        .spacing(10)
        .padding(14)
        .height(Length::Fill);

        container(content)
            .width(Length::Fixed(248.0))
            .height(Length::Fill)
            .style(theme::sidebar_container)
            .into()
    }

    /// A shell code block of a note, with buttons to run it or type it at the prompt.
    fn view_note_command_cell<'a>(&self, lang: &'a str, code: &'a str) -> Element<'a, Message> {
        let tokens = self.active_tokens;
        let run = button(
            row![
                icons::icon(Icon::Zap, 11.0, tokens.on_accent),
                ui_text(tr("Rodar"), tokens).size(11),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        )
        .padding([3, 8])
        .style(theme::primary_button)
        .on_press(Message::NotesRunCommand(code.to_string(), true));
        let insert = button(ui_text(tr("Inserir no prompt"), tokens).size(11))
            .padding([3, 8])
            .style(theme::secondary_button)
            .on_press(Message::NotesRunCommand(code.to_string(), false));
        let header = row![
            text(lang).size(10).color(tokens.text_muted),
            horizontal_space(),
            insert,
            run,
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        container(
            column![
                header,
                text(code)
                    .font(self.appearance.font_for_style(false, false))
                    .size(12)
                    .color(tokens.text_primary),
            ]
            .spacing(6),
        )
        .padding([8, 10])
        .width(Length::Fill)
        .style(theme::settings_section_card)
        .into()
    }

    fn view_explorer_panel(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let target_dir = self.explorer.target_dir();
        let selected_path = self.explorer.selected().map(std::path::Path::to_path_buf);
        let hovered = self.explorer_hovered;

        // Header: workspace name; icon actions (24x24) only while the panel is hovered.
        let action = |icon: Icon, msg: Message| -> Element<'_, Message> {
            button(
                container(icons::icon(icon, 13.0, tokens.fg4))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill),
            )
            .width(Length::Fixed(24.0))
            .height(Length::Fixed(24.0))
            .padding(0)
            .style(theme::icon_ghost_button)
            .on_press(msg)
            .into()
        };
        let mut header = row![
            text(self.explorer.root_display_name())
                .size(12)
                .font(tokens.font_medium())
                .color(tokens.text_muted)
                .wrapping(Wrapping::None),
            horizontal_space(),
        ]
        .spacing(2)
        .height(Length::Fixed(24.0))
        .align_y(Alignment::Center);
        if hovered {
            header = header
                .push(action(Icon::FilePlus, Message::ExplorerStartNewFile(None)))
                .push(action(
                    Icon::FolderPlus,
                    Message::ExplorerStartNewFolder(None),
                ))
                .push(action(
                    Icon::Terminal,
                    Message::ExplorerOpenTerminalAt(target_dir.clone()),
                ))
                .push(action(Icon::Refresh, Message::ExplorerRefresh))
                .push(action(
                    Icon::Close,
                    Message::Shortcut(AppShortcut::ToggleSidebar),
                ));
        }

        let mut panel_col = column![header].spacing(8).height(Length::Fill);

        if let Some(action) = self.explorer.inline_action() {
            let input = text_input(action.placeholder(), self.explorer.inline_input())
                .id(self.explorer.inline_input_id())
                .on_input(Message::ExplorerInlineInputChanged)
                .on_submit(Message::ExplorerInlineSubmit)
                .font(tokens.font_regular())
                .padding([5, 8])
                .size(12)
                .style(theme::command_input_style);

            // Inline row: no card, just the input and two text buttons.
            let inline_row = row![
                input,
                button(text("OK").size(12).font(tokens.font_medium()))
                    .padding([4, 6])
                    .style(theme::icon_ghost_button)
                    .on_press(Message::ExplorerInlineSubmit),
                button(ui_text(tr("Cancelar"), tokens).size(12))
                    .padding([4, 6])
                    .style(theme::icon_ghost_button)
                    .on_press(Message::ExplorerInlineCancel),
            ]
            .spacing(2)
            .align_y(Alignment::Center);

            panel_col = panel_col.push(inline_row);
        }

        if let Some(err) = self.explorer.error() {
            panel_col = panel_col.push(
                container(ui_text(err, tokens).size(12).color(tokens.danger))
                    .padding([4, 6])
                    .width(Length::Fill),
            );
        }

        let rows = self.explorer.visible_rows();
        let mut tree_col = column![].spacing(0).width(Length::Fill);

        if rows.is_empty() {
            tree_col = tree_col.push(
                container(
                    ui_text(tr("Pasta vazia ou todos os itens ignorados."), tokens)
                        .size(12)
                        .color(tokens.text_muted),
                )
                .padding([8, 6])
                .width(Length::Fill),
            );
        } else {
            for item in rows {
                let is_selected = selected_path.as_deref() == Some(item.entry.path.as_path());
                let indent = (item.depth as f32) * 16.0;

                let chevron: Element<'_, Message> = if item.entry.is_dir {
                    icons::icon(
                        if item.is_expanded {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        },
                        12.0,
                        tokens.text_muted,
                    )
                } else {
                    Space::with_width(Length::Fixed(12.0)).into()
                };

                let icon_color = if is_selected {
                    tokens.text_primary
                } else {
                    tokens.text_muted
                };

                let entry_icon = icons::icon(
                    item.entry.icon_kind.to_icon(item.is_expanded),
                    14.0,
                    icon_color,
                );

                let name_color = if is_selected {
                    tokens.text_primary
                } else {
                    tokens.text_secondary
                };

                let mut row_content = row![
                    Space::with_width(Length::Fixed(indent)),
                    chevron,
                    entry_icon,
                    text(item.entry.name)
                        .size(12)
                        .font(if is_selected {
                            tokens.font_medium()
                        } else {
                            tokens.font_regular()
                        })
                        .color(name_color)
                        .wrapping(Wrapping::None),
                    horizontal_space(),
                ]
                .spacing(6)
                .height(Length::Fill)
                .align_y(Alignment::Center);

                if let Some(git_status) = item.git_status {
                    let dot_color = match git_status {
                        GitFileStatus::Modified => tokens.warning,
                        GitFileStatus::Untracked => tokens.success,
                    };
                    row_content = row_content.push(
                        container(Space::new(Length::Fixed(5.0), Length::Fixed(5.0))).style(
                            move |_: &Theme| container::Style {
                                background: Some(iced::Background::Color(dot_color)),
                                border: iced::Border {
                                    radius: 2.5.into(),
                                    ..iced::Border::default()
                                },
                                ..Default::default()
                            },
                        ),
                    );
                    row_content = row_content.push(Space::with_width(Length::Fixed(2.0)));
                }

                let row_path = item.entry.path.clone();
                let on_click = if item.entry.is_dir {
                    Message::ExplorerToggleDir(item.entry.path)
                } else {
                    Message::ExplorerOpenFile(item.entry.path)
                };

                let row_btn = button(row_content)
                    .width(Length::Fill)
                    .height(Length::Fixed(
                        DensityMetrics::for_density(self.config.block_density).tree_row_height,
                    ))
                    .padding([0, 6])
                    .style(theme::explorer_row_button(is_selected))
                    .on_press(on_click);
                // Entrada/saída da linha: permite arrastar o arquivo até um terminal.
                let row_btn = mouse_area(row_btn)
                    .on_enter(Message::ExplorerRowHover(row_path.clone(), true))
                    .on_exit(Message::ExplorerRowHover(row_path, false));

                tree_col = tree_col.push(row_btn);
            }
        }

        panel_col = panel_col.push(
            scrollable(container(tree_col).padding(Padding {
                right: 10.0,
                ..Padding::ZERO
            }))
            .height(Length::Fill)
            .style(theme::subtle_scrollbar),
        );

        // No context-menu infrastructure exists, so the selected-item actions stay in a
        // discreet footer, only visible while the panel is hovered.
        if let (true, Some(sel)) = (hovered, selected_path) {
            let terminal_target = if self.explorer.selected_is_dir() {
                sel.clone()
            } else {
                target_dir
            };
            let action_bar = row![
                action(
                    Icon::Terminal,
                    Message::ExplorerOpenTerminalAt(terminal_target)
                ),
                action(
                    Icon::ExternalLink,
                    Message::ExplorerOpenInExternalEditor(sel.clone())
                ),
                horizontal_space(),
                action(Icon::Edit, Message::ExplorerStartRename(sel.clone())),
                action(Icon::Trash, Message::ExplorerDelete(sel)),
            ]
            .spacing(2)
            .align_y(Alignment::Center);

            panel_col = panel_col.push(action_bar);
        }

        mouse_area(
            container(panel_col.padding([12, 8]))
                .width(Length::Fixed(244.0))
                .height(Length::Fill)
                .style(theme::sidebar_container),
        )
        .on_enter(Message::ExplorerHover(true))
        .on_exit(Message::ExplorerHover(false))
        .into()
    }

    fn view_status_bar(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let ws = self.active_workspace();
        let ws_name = ws.map(|w| w.name.as_str()).unwrap_or("Local");
        let git_branch = ws
            .and_then(|w| self.workspace_git_branches.get(&w.id))
            .and_then(|b| b.as_deref());

        const STATUS_TEXT: f32 = theme::type_scale::META;
        let status_text = |label: String| {
            text(label)
                .size(STATUS_TEXT)
                .font(tokens.font_regular())
                .color(tokens.text_muted)
                .wrapping(Wrapping::None)
        };

        // Left: workspace, git branch (the changed-files count is not tracked, so it is omitted).
        let mut left_group = row![row![
            icons::icon(Icon::Folder, 13.0, tokens.text_muted),
            status_text(truncate_single_line(ws_name, 28)),
        ]
        .spacing(5)
        .align_y(Alignment::Center)]
        .spacing(14)
        .align_y(Alignment::Center);

        if let Some(branch) = git_branch {
            left_group = left_group.push(
                row![
                    icons::icon(Icon::GitBranch, 13.0, tokens.text_muted),
                    status_text(truncate_single_line(branch, 28)),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            );
        }

        // Right: running agents, remote, model/mode, palette hint. No fills or pills.
        let ai_label = self.status_bar_ai_label();
        let (running_agents, waiting_agents) = self.status_bar_agent_counts();

        let mut right_group = row![].spacing(14).align_y(Alignment::Center);
        if let Some(notice) = self.update_notice.as_deref() {
            right_group = right_group.push(status_text(notice.to_string()));
        }
        if let Some((version, _)) = self.update_available.as_ref() {
            let label = match &self.update_phase {
                UpdatePhase::Idle => {
                    trf("Atualização v{version} disponível", &[("version", version)])
                }
                UpdatePhase::Downloading(pct) => {
                    trf("Baixando atualização {pct}%", &[("pct", pct)])
                }
                UpdatePhase::Ready(_) => tr("Reiniciar para atualizar").to_string(),
            };
            let on_press = if matches!(self.update_phase, UpdatePhase::Downloading(_)) {
                None
            } else {
                Some(Message::UpdateAction)
            };
            right_group = right_group.push(
                button(
                    text(label)
                        .size(STATUS_TEXT)
                        .font(tokens.font_regular())
                        .color(tokens.accent)
                        .wrapping(Wrapping::None),
                )
                .padding([2, 4])
                .style(theme::status_bar_button)
                .on_press_maybe(on_press),
            );
        }
        // Agentes rodando, por extenso: um numero solto ao lado de um ponto nao dizia o que
        // contava. Os que aguardam entrada vem no item seguinte.
        if running_agents > 0 {
            let label = if running_agents == 1 {
                tr("1 rodando").to_string()
            } else {
                trf("{count} rodando", &[("count", &running_agents)])
            };
            right_group = right_group.push(
                button(
                    row![status_dot(tokens.accent, 6.0), status_text(label),]
                        .spacing(6)
                        .align_y(Alignment::Center),
                )
                .padding([2, 4])
                .style(theme::status_bar_button)
                .on_press(Message::OpenAgentPicker),
            );
        }
        // Inbox de atencao: so aparece com agente aguardando entrada.
        if waiting_agents > 0 {
            let label = if waiting_agents == 1 {
                tr("1 aguardando").to_string()
            } else {
                trf("{count} aguardando", &[("count", &waiting_agents)])
            };
            right_group = right_group.push(
                button(
                    row![status_dot(tokens.warning, 6.0), status_text(label)]
                        .spacing(6)
                        .align_y(Alignment::Center),
                )
                .padding([2, 4])
                .style(theme::status_bar_button)
                .on_press(Message::ToggleAgentInbox),
            );
        }
        // Modo foco ligado: ponto de acento + rotulo discreto, para lembrar
        // por que sidebar e abas sumiram (sai pelo mesmo comando da paleta).
        if self.focus_mode.is_on() {
            right_group = right_group.push(
                row![
                    status_dot(tokens.accent, 6.0),
                    status_text(tr("Foco").to_string())
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        if self.keep_awake.is_active() {
            right_group = right_group.push(
                row![
                    icons::icon(Icon::Zap, 12.0, tokens.text_muted),
                    status_text(tr("Mantendo ativo").to_string()),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            );
        }
        // Transmissao de entrada ativa na aba atual: ponto de acento + rotulo,
        // para nunca digitar em varios paineis sem perceber.
        if let Some(tab) = self.active_tab() {
            if self.broadcast_tab == Some(tab.id) && tab.is_terminal() {
                // So paineis elegiveis: PTY vivo e nao-agente (ver
                // broadcast_targets), para a contagem nao prometer alvos
                // que a transmissao nao alcanca.
                let panes = tab
                    .session_ids()
                    .iter()
                    .filter(|sid| self.ptys.contains_key(sid) && !self.is_agent_session(**sid))
                    .count();
                let label = if panes > 1 {
                    trf("Transmitindo · {panes} painéis", &[("panes", &panes)])
                } else {
                    tr("Transmitindo").to_string()
                };
                right_group = right_group.push(
                    row![status_dot(tokens.accent, 6.0), status_text(label)]
                        .spacing(6)
                        .align_y(Alignment::Center),
                );
            }
        }
        if let Some(item) = self.view_voice_item(STATUS_TEXT) {
            right_group = right_group.push(item);
        }
        if let Some(item) = self.view_agent_usage_item(STATUS_TEXT) {
            right_group = right_group.push(item);
        }
        if self.active_claude_sid().is_some() {
            let on = self.config.agent_flow_panel;
            let color = if on {
                tokens.text_primary
            } else {
                tokens.text_muted
            };
            right_group = right_group.push(
                button(
                    row![
                        icons::icon(Icon::GitFork, 12.0, color),
                        text(tr("Fluxo"))
                            .size(STATUS_TEXT)
                            .font(tokens.font_regular())
                            .color(color)
                            .wrapping(Wrapping::None),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([2, 4])
                .style(theme::status_bar_button)
                .on_press(Message::AgentFlowToggle),
            );
        }
        if let Some(remote_item) = crate::remote_settings::status_indicator(&self.remote, tokens) {
            right_group = right_group.push(remote_item.map(Message::Remote));
        }
        let ai_icon = self
            .active_tab()
            .and_then(|tab| self.tab_active_agent(tab))
            .map_or(Icon::Agent, icons::agent_icon);
        right_group = right_group.push(
            button(
                row![
                    icons::icon(ai_icon, 12.0, tokens.text_muted),
                    status_text(ai_label)
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([2, 4])
            .style(theme::status_bar_button)
            .on_press(Message::OpenAgentPicker),
        );
        // The top bar already shows "Buscar ou executar  Ctrl K"; the status bar
        // only repeats the hint in focus mode, where that search pill is hidden.
        if self.focus_mode.is_on() {
            right_group = right_group.push(
                button(status_text("Ctrl K".to_string()))
                    .padding([2, 4])
                    .style(theme::status_bar_button)
                    .on_press(Message::PaletteOpen),
            );
        }

        let content = row![left_group, horizontal_space(), right_group]
            .width(Length::Fill)
            .height(Length::Fixed(STATUS_BAR_HEIGHT))
            .padding([0, 12])
            .align_y(Alignment::Center);

        container(content)
            .width(Length::Fill)
            .height(Length::Fixed(STATUS_BAR_HEIGHT))
            .style(theme::status_bar_container)
            .into()
    }

    fn flash_update_notice(&mut self, msg: &str) -> Task<Message> {
        self.update_notice = Some(msg.to_string());
        self.update_notice_gen += 1;
        let generation = self.update_notice_gen;
        Task::perform(
            async {
                tokio::time::sleep(std::time::Duration::from_secs(4)).await;
            },
            move |()| Message::UpdateNoticeClear(generation),
        )
    }

    /// Tokens da sessao de agente ativa, com o detalhe numa dica ao passar o mouse.
    fn view_agent_usage_item(&self, size: f32) -> Option<Element<'_, Message>> {
        let tokens = self.active_tokens;
        let usage = self.agent_usage.get(&self.active_session_id()?)?;
        if usage.totals.total() == 0 {
            return None;
        }
        let context = usage.context();
        let mut label = row![text(format!(
            "{} tokens",
            agent_usage::compact_count(usage.totals.total())
        ))
        .size(size)
        .font(tokens.font_regular())
        .color(tokens.text_muted)
        .wrapping(Wrapping::None)]
        .spacing(6)
        .align_y(Alignment::Center);
        if let Some(context) = context {
            let near = context.level() == agent_usage::ContextLevel::Near;
            label = label.push(
                text(trf(
                    "contexto {percent}%",
                    &[("percent", &context.percent())],
                ))
                .size(size)
                .font(tokens.font_regular())
                .color(if near {
                    tokens.warning
                } else {
                    tokens.text_muted
                })
                .wrapping(Wrapping::None),
            );
        }
        let line = |name: &str, value: u64| {
            row![
                text(name.to_string())
                    .size(11)
                    .font(tokens.font_regular())
                    .color(tokens.text_secondary)
                    .width(Length::Fixed(92.0)),
                text(agent_usage::grouped_count(value))
                    .size(11)
                    .font(self.appearance.font_for_style(false, false))
                    .color(tokens.text_primary),
            ]
            .spacing(8)
        };
        let mut detail = column![
            line(tr("Entrada"), usage.totals.input),
            line(tr("Saída"), usage.totals.output),
            line(tr("Cache lido"), usage.totals.cache_read),
        ]
        .spacing(3);
        // O Codex não informa cache gravado; a linha só aparece quando há valor.
        if usage.totals.cache_creation > 0 {
            detail = detail.push(line(tr("Cache gravado"), usage.totals.cache_creation));
        }
        if let Some(context) = context {
            detail = detail.push(
                text(trf(
                    "Contexto: {used} de {window} (estimado)",
                    &[
                        ("used", &agent_usage::compact_count(context.used)),
                        ("window", &agent_usage::compact_count(context.window)),
                    ],
                ))
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_secondary),
            );
        }
        let mut footer = format!(
            "{} {}",
            usage.responses,
            if usage.responses == 1 {
                tr("resposta")
            } else {
                tr("respostas")
            }
        );
        if let Some(model) = &usage.model {
            footer.push_str(" · ");
            footer.push_str(model);
        }
        detail = detail.push(
            text(footer)
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
        );
        // Nas abas do Claude, o clique abre o grafo da execucao.
        let claude = self
            .active_session_id()
            .and_then(|sid| self.session_ref(sid))
            .and_then(|s| s.agent_kind)
            == Some(AgentKind::Claude);
        let item: Element<'_, Message> = if claude {
            mouse_area(container(label).padding([2, 4]))
                .on_press(Message::AgentRunOpen)
                .interaction(iced::mouse::Interaction::Pointer)
                .into()
        } else {
            container(label).padding([2, 4]).into()
        };
        Some(
            tooltip(
                item,
                container(detail).padding([6, 10]).style(theme::tooltip_box),
                tooltip::Position::Top,
            )
            .gap(6)
            .into(),
        )
    }

    /// Avisa uma vez quando o contexto da sessao passa do limite de aviso.
    fn warn_agent_context(&mut self, sid: SessionId, usage: &SessionUsage) {
        let Some(context) = usage.context() else {
            return;
        };
        if context.level() == agent_usage::ContextLevel::Ok {
            self.context_warned.remove(&sid);
            return;
        }
        if self.context_warned.insert(sid) {
            let name = self
                .session_ref(sid)
                .and_then(|s| s.agent_kind)
                .map_or(tr("agente"), |k| k.binary());
            self.block_notice = Some(trf(
                "O contexto do {name} está em {percent}%. Use \"Compactar contexto do agente\" na paleta para resumir a conversa.",
                &[("name", &name), ("percent", &context.percent())],
            ));
        }
    }

    /// Manda ao agente ativo o comando de compactar a conversa da propria CLI.
    fn compact_agent_context(&mut self) {
        let Some(sid) = self.active_session_id() else {
            return;
        };
        let command = match self.session_ref(sid).and_then(|s| s.agent_kind) {
            Some(AgentKind::Claude | AgentKind::Codex) => "/compact",
            Some(AgentKind::Gemini) => "/compress",
            Some(AgentKind::Agy) => {
                self.block_notice = Some(
                    tr("O Antigravity não tem um comando para compactar a conversa").to_string(),
                );
                return;
            }
            None => {
                self.block_notice =
                    Some(tr("Abra uma aba de agente para compactar o contexto").to_string());
                return;
            }
        };
        if !self.ptys.contains_key(&sid) {
            self.block_notice = Some(tr("O agente desta aba não está rodando").to_string());
            return;
        }
        if let Some(tracker) = self.agent_trackers.get_mut(&sid) {
            tracker.on_user_input();
        }
        self.write_to_pty(sid, format!("{command}\r").as_bytes());
        self.block_notice = Some(trf(
            "Compactando a conversa ({command})",
            &[("command", &command)],
        ));
    }

    fn has_usage_tracked_session(&self) -> bool {
        self.workspaces
            .iter()
            .flat_map(|w| w.sessions.iter())
            .any(|s| matches!(s.agent_kind, Some(AgentKind::Claude | AgentKind::Codex)))
    }

    /// Le, numa thread, as linhas novas dos logs locais do Claude Code e do Codex das abas
    /// abertas.
    fn poll_agent_usage(&mut self) -> Task<Message> {
        if self.usage_polling {
            return Task::none();
        }
        let claude_dir = agent_resume::claude_config_dir();
        let codex_home = codex_usage::codex_home();
        let mut sessions: Vec<(SessionId, AgentKind, PathBuf, DateTime<Utc>)> = self
            .workspaces
            .iter()
            .flat_map(|w| w.sessions.iter())
            .filter_map(|s| {
                let kind = s.agent_kind?;
                let ready = match kind {
                    AgentKind::Claude => claude_dir.is_some(),
                    AgentKind::Codex => codex_home.is_some(),
                    _ => false,
                };
                let launched = self
                    .agent_launched_at
                    .get(&s.id)
                    .copied()
                    .unwrap_or(s.created_at);
                ready.then(|| (s.id, kind, s.cwd.clone(), launched))
            })
            .collect();
        let alive: HashSet<SessionId> = sessions.iter().map(|(sid, ..)| *sid).collect();
        self.usage_readers.retain(|sid, _| alive.contains(sid));
        self.agent_usage.retain(|sid, _| alive.contains(sid));
        self.agent_launched_at.retain(|sid, _| alive.contains(sid));
        if sessions.is_empty() {
            return Task::none();
        }
        // Abas mais antigas escolhem o rollout primeiro.
        sessions.sort_by_key(|(_, _, _, launched)| *launched);
        let mut claimed: HashSet<PathBuf> = HashSet::new();
        let jobs: Vec<UsageJob> = sessions
            .into_iter()
            .map(|(sid, kind, cwd, launched_at)| {
                let reader = match self.usage_readers.remove(&sid) {
                    Some(reader) => reader,
                    None if kind == AgentKind::Codex => {
                        UsageReader::Codex(CodexUsageReader::default())
                    }
                    None => UsageReader::Claude(ClaudeUsageReader::default()),
                };
                if let UsageReader::Codex(codex) = &reader {
                    if let Some(path) = codex.path() {
                        claimed.insert(path.to_path_buf());
                    }
                }
                UsageJob {
                    sid,
                    reader,
                    cwd,
                    launched_at,
                }
            })
            .collect();
        self.usage_polling = true;
        Task::perform(
            async move {
                let (tx, rx) = iced::futures::channel::oneshot::channel();
                std::thread::spawn(move || {
                    let results: Vec<_> = jobs
                        .into_iter()
                        .map(|mut job| {
                            let usage = match &mut job.reader {
                                UsageReader::Claude(reader) => claude_dir
                                    .as_deref()
                                    .and_then(|dir| reader.poll(dir, job.sid)),
                                UsageReader::Codex(reader) => {
                                    codex_home.as_deref().and_then(|home| {
                                        reader.poll(home, &job.cwd, job.launched_at, &mut claimed)
                                    })
                                }
                            };
                            (job.sid, job.reader, usage)
                        })
                        .collect();
                    let _ = tx.send(results);
                });
                rx.await.unwrap_or_default()
            },
            Message::AgentUsageLoaded,
        )
    }

    /// Aba do Claude em foco, se houver.
    fn active_claude_sid(&self) -> Option<SessionId> {
        self.active_session_id().filter(|sid| {
            self.session_ref(*sid).and_then(|s| s.agent_kind) == Some(AgentKind::Claude)
        })
    }

    /// O painel do fluxo aparece quando está ligado, fora do modo foco e numa aba do Claude.
    fn agent_flow_shown(&self) -> bool {
        self.config.agent_flow_panel
            && !self.focus_mode.is_on()
            && self.active_claude_sid().is_some()
    }

    fn toggle_agent_flow(&mut self) -> Task<Message> {
        if !self.config.agent_flow_panel && self.active_claude_sid().is_none() {
            self.block_notice =
                Some(tr("Abra uma aba do Claude para ver o fluxo ao vivo").to_string());
            return Task::none();
        }
        self.config.agent_flow_panel = !self.config.agent_flow_panel;
        self.persist_config();
        if self.config.agent_flow_panel {
            self.poll_agent_flow()
        } else {
            Task::none()
        }
    }

    /// Lê as linhas novas do transcript da aba do Claude ativa numa thread.
    fn poll_agent_flow(&mut self) -> Task<Message> {
        let Some(sid) = self.active_claude_sid() else {
            return Task::none();
        };
        if self.agent_flow.as_ref().map(|p| p.sid) != Some(sid) {
            self.agent_flow = Some(AgentFlowPanel::new(sid));
        }
        let Some(dir) = agent_resume::claude_config_dir() else {
            return Task::none();
        };
        let Some(mut reader) = self.agent_flow.as_mut().and_then(|p| p.reader.take()) else {
            return Task::none();
        };
        Task::perform(
            async move {
                let (tx, rx) = iced::futures::channel::oneshot::channel();
                std::thread::spawn(move || {
                    let found = reader.poll(&dir, sid).is_some();
                    let _ = tx.send((reader, found));
                });
                rx.await.unwrap_or_default()
            },
            move |(reader, found)| Message::AgentFlowLoaded(sid, Box::new(reader), found),
        )
    }

    /// Painel do fluxo ao vivo: o pedido mais recente em grafo, no modelo do Agent Control.
    /// Um clique num cartão abre a entrada e o resultado embaixo; num grupo, abre o grupo.
    fn view_agent_flow(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let panel = self
            .agent_flow
            .as_ref()
            .filter(|p| Some(p.sid) == self.active_claude_sid());
        let turn: &[TraceStep] = panel.map_or(&[], |p| p.turn.as_slice());
        let expanded: &[String] = panel.map_or(&[], |p| p.expanded.as_slice());
        let now = Utc::now();
        let comma = decimal_comma();
        let tree = trace_flow::FlowTree::build(turn, expanded, true, true, now);

        let mut header = row![
            icons::icon(Icon::GitFork, 14.0, tokens.text_muted),
            ui_text(tr("Fluxo"), tokens)
                .size(type_scale::BODY)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if !turn.is_empty() {
            header = header.push(run_badge(trace_flow::run_state(turn, true), tokens));
        }
        header = header
            .push(horizontal_space())
            .push(flow_icon_button(
                Icon::WindowMaximize,
                tr("Abrir em tela cheia"),
                Message::AgentRunOpen,
                tokens,
            ))
            .push(flow_icon_button(
                Icon::Close,
                tr("Fechar"),
                Message::AgentFlowToggle,
                tokens,
            ));
        let mut top = column![header].spacing(6);
        if !turn.is_empty() {
            let root = &tree.nodes[0];
            if !root.title.is_empty() {
                top = top.push(
                    ui_text(truncate_single_line(&root.title, 120), tokens)
                        .size(type_scale::META)
                        .color(tokens.text_secondary),
                );
            }
            top = top.push(
                ui_text(run_meta(&tree, now, comma), tokens)
                    .size(type_scale::LABEL)
                    .color(tokens.text_muted),
            );
        }

        let body: Element<'_, Message> = if turn.is_empty() {
            let hint = if panel.is_some_and(|p| p.found) {
                tr("Nenhum passo ainda. Mande um pedido ao Claude e cada ferramenta aparece aqui enquanto roda.")
            } else {
                tr("Esperando a conversa do Claude começar. Os passos aparecem aqui enquanto ele trabalha.")
            };
            container(
                ui_text(hint, tokens)
                    .size(type_scale::META)
                    .color(tokens.text_muted),
            )
            .padding([12, 12])
            .width(Length::Fill)
            .into()
        } else {
            let selected = panel.and_then(|p| p.selected.clone());
            iced::widget::Canvas::new(trace_flow::GraphCanvas {
                tree: tree.clone(),
                selected,
                tokens,
                ui_font: tokens.font_regular(),
                strong_font: tokens.font_semibold(),
                mono_font: crate::terminal::FONT_REGULAR,
                now,
                decimal_comma: comma,
                compact: true,
                fit_width: true,
                on_select: Message::AgentFlowSelect,
                on_toggle_group: Message::AgentFlowToggleGroup,
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
        };

        let mut col = column![
            container(top).padding(Padding {
                top: 12.0,
                right: 10.0,
                bottom: 10.0,
                left: 12.0,
            }),
            horizontal_rule(1).style(theme::hairline_rule),
            container(body).height(Length::Fill),
        ]
        .height(Length::Fill);
        let detail = panel
            .and_then(|p| p.selected.as_deref())
            .and_then(|id| trace_flow::find_step(turn, id).map(|s| (id, s)));
        if let Some((id, step)) = detail {
            col = col
                .push(horizontal_rule(1).style(theme::hairline_rule))
                .push(
                    container(view_flow_details(
                        step,
                        &tree,
                        id,
                        tokens,
                        now,
                        Message::AgentFlowSelect,
                        Message::AgentFlowToggleGroup,
                    ))
                    .height(Length::Fixed(240.0)),
                );
        }
        container(col)
            .width(Length::Fixed(AGENT_FLOW_WIDTH))
            .height(Length::Fill)
            .style(theme::sidebar_container)
            .into()
    }

    /// Aba de agente ativa com voz, viva.
    fn active_agent_voice(&self) -> Option<(SessionId, AgentKind)> {
        let sid = self.active_session_id()?;
        let kind = self.session_ref(sid)?.agent_kind?;
        agent_voice::voice_kind(kind)?;
        self.ptys.contains_key(&sid).then_some((sid, kind))
    }

    fn claude_voice_mode(kind: AgentKind) -> agent_voice::ClaudeVoiceMode {
        if kind != AgentKind::Claude {
            return agent_voice::ClaudeVoiceMode::Off;
        }
        agent_resume::claude_config_dir()
            .map(|dir| agent_voice::claude_mode(&dir))
            .unwrap_or(agent_voice::ClaudeVoiceMode::Off)
    }

    fn voice_unavailable_notice(&mut self) {
        self.block_notice = Some(
            tr("Voz funciona em abas do Claude Code, do Codex e do Antigravity. O Gemini CLI não tem voz.")
                .to_string(),
        );
    }

    /// Liga o ditado do Claude digitando `/voice hold`, no máximo uma vez a cada 3 s.
    fn enable_claude_voice(&mut self, sid: SessionId) {
        if self
            .voice_enable_sent
            .is_some_and(|at| at.elapsed() < StdDuration::from_secs(3))
        {
            return;
        }
        self.voice_enable_sent = Some(Instant::now());
        self.write_to_pty(sid, agent_voice::CLAUDE_ENABLE);
        self.block_notice = Some(
            tr("Ditado ligado no Claude. Segure o microfone, Ctrl+Shift+M ou Espaço enquanto fala.")
                .to_string(),
        );
    }

    /// Botão do microfone: no Claude (modo segurar) grava enquanto estiver pressionado; no
    /// Codex e no Antigravity liga ou desliga a conversa de voz.
    /// Solta o microfone: para a thread que repete o Espaço.
    fn voice_release(&mut self) {
        if let Some((_, stop)) = self.voice_hold.take() {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn voice_press(&mut self) -> Task<Message> {
        let Some((sid, kind)) = self.active_agent_voice() else {
            self.voice_unavailable_notice();
            return Task::none();
        };
        let mode = Self::claude_voice_mode(kind);
        match agent_voice::action(kind, mode) {
            Some(agent_voice::VoiceAction::HoldSpace) => {
                self.voice_release();
                self.write_to_pty(sid, b" ");
                if let Some(pty) = self.ptys.get(&sid) {
                    let stop = Arc::new(AtomicBool::new(false));
                    agent_voice::spawn_hold_repeat(pty.writer(), Arc::clone(&stop));
                    self.voice_hold = Some((sid, stop));
                }
            }
            Some(agent_voice::VoiceAction::Send(bytes)) => {
                if kind == AgentKind::Claude && mode == agent_voice::ClaudeVoiceMode::Off {
                    self.enable_claude_voice(sid);
                } else {
                    self.write_to_pty(sid, &bytes);
                }
            }
            None => {}
        }
        self.sync_terminal_focus();
        Task::none()
    }

    /// Ctrl+Shift+M: cada repetição da tecla vira um Espaço no modo segurar do Claude.
    fn voice_shortcut(&mut self) {
        let Some((sid, kind)) = self.active_agent_voice() else {
            self.voice_unavailable_notice();
            return;
        };
        let mode = Self::claude_voice_mode(kind);
        if kind == AgentKind::Claude && mode == agent_voice::ClaudeVoiceMode::Off {
            self.enable_claude_voice(sid);
        } else if let Some(bytes) = agent_voice::shortcut_action(kind, mode) {
            self.write_to_pty(sid, &bytes);
        }
    }

    /// Pela paleta não dá para segurar: no modo segurar do Claude, só explica como falar.
    fn voice_from_palette(&mut self) {
        let Some((sid, kind)) = self.active_agent_voice() else {
            self.voice_unavailable_notice();
            return;
        };
        let mode = Self::claude_voice_mode(kind);
        match agent_voice::action(kind, mode) {
            Some(agent_voice::VoiceAction::HoldSpace) => {
                self.block_notice = Some(
                    tr("Segure o microfone na barra de status, Ctrl+Shift+M ou Espaço enquanto fala.")
                        .to_string(),
                );
            }
            Some(agent_voice::VoiceAction::Send(bytes)) => {
                if kind == AgentKind::Claude && mode == agent_voice::ClaudeVoiceMode::Off {
                    self.enable_claude_voice(sid);
                } else {
                    self.write_to_pty(sid, &bytes);
                }
            }
            None => {}
        }
    }

    /// F5 no Antigravity: ditado (a fala vira texto no prompt, sem enviar).
    fn agy_dictate(&mut self) {
        match self.active_agent_voice() {
            Some((sid, AgentKind::Agy)) => self.write_to_pty(sid, agent_voice::AGY_DICTATE_KEY),
            _ => {
                self.block_notice =
                    Some(tr("Abra uma aba do Antigravity para usar o ditado.").to_string())
            }
        }
    }

    /// Windows: abre Privacidade > Microfone. Nos outros sistemas, explica onde fica.
    fn open_microphone_settings(&mut self) {
        if cfg!(windows) {
            if open::that_detached("ms-settings:privacy-microphone").is_err() {
                self.block_notice = Some(
                    tr("Abra Configurações do Windows > Privacidade e segurança > Microfone e ligue o acesso para aplicativos da área de trabalho.")
                        .to_string(),
                );
            }
        } else {
            self.block_notice = Some(
                tr("O agente usa o microfone padrão do sistema. Se ele não gravar, confira a entrada de áudio nas configurações de som.")
                    .to_string(),
            );
        }
    }

    /// Últimas linhas visíveis da aba, para ver se o ditado do Claude está gravando.
    fn claude_dictation_recording(&self, sid: SessionId) -> bool {
        let Some(term) = self.terminals.get(&sid) else {
            return false;
        };
        let emulator = term.emulator();
        let rows = emulator.size().rows as usize;
        let lines: Vec<String> = (rows.saturating_sub(6)..rows)
            .map(|row| emulator.visible_line_text(row))
            .collect();
        agent_voice::claude_is_recording(&lines)
    }

    /// Microfone da barra de status, só em abas de agente com voz.
    fn view_voice_item(&self, status_size: f32) -> Option<Element<'_, Message>> {
        let tokens = self.active_tokens;
        let (sid, kind) = self.active_agent_voice()?;
        let recording = (kind == AgentKind::Claude && self.claude_dictation_recording(sid))
            || self
                .voice_hold
                .as_ref()
                .is_some_and(|(held, _)| *held == sid);
        let (label, help) = match agent_voice::voice_kind(kind)? {
            agent_voice::VoiceKind::Dictation => (
                if recording { tr("Ouvindo") } else { tr("Ditar") },
                tr("Ditado do Claude Code: segure para falar e solte para terminar. A fala vira texto no prompt e o Claude responde em texto. Precisa de login no claude.ai. Ctrl+Shift+M"),
            ),
            agent_voice::VoiceKind::Conversation => (
                tr("Chamada de voz"),
                if kind == AgentKind::Codex {
                    tr("Conversa de voz do Codex (/voice): ele responde falando. Clique de novo para encerrar. Ctrl+Shift+M")
                } else {
                    tr("Modo de voz do Antigravity (F6): ele responde falando. Clique de novo para encerrar. Ditado: F5. Ctrl+Shift+M")
                },
            ),
        };
        let reserve = if kind == AgentKind::Claude {
            [tr("Ditar"), tr("Ouvindo")]
                .into_iter()
                .max_by_key(|l| l.chars().count())
                .unwrap_or(label)
        } else {
            label
        };
        let color = if recording {
            tokens.danger
        } else {
            tokens.text_muted
        };
        let content = container(
            row![
                // O ícone mantém a cor; só o texto muda, para não redesenhar o canvas a cada
                // quadro enquanto grava.
                icons::icon(Icon::Mic, 13.0, tokens.text_muted),
                // Reserva a largura do rótulo mais longo para o item não andar ao gravar (o
                // cursor sairia do botão e soltaria a gravação).
                stack![
                    text(reserve.to_string())
                        .size(status_size)
                        .font(tokens.font_regular())
                        .color(Color::TRANSPARENT)
                        .wrapping(Wrapping::None),
                    text(label.to_string())
                        .size(status_size)
                        .font(tokens.font_regular())
                        .color(color)
                        .wrapping(Wrapping::None),
                ],
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        )
        .padding([2, 4]);
        let area = mouse_area(content)
            .on_press(Message::VoicePress)
            .on_release(Message::VoiceRelease)
            .on_exit(Message::VoiceRelease)
            .interaction(iced::mouse::Interaction::Pointer);
        Some(
            tooltip(
                area,
                container(
                    text(help.to_string())
                        .size(11)
                        .font(tokens.font_regular())
                        .color(tokens.text_secondary),
                )
                .max_width(320.0)
                .padding([6, 10])
                .style(theme::tooltip_box),
                tooltip::Position::Top,
            )
            .gap(6)
            .into(),
        )
    }

    /// Abre o grafo da execucao da aba ativa (so abas do Claude).
    fn open_agent_run(&mut self) -> Task<Message> {
        let sid = self.active_session_id().filter(|sid| {
            self.session_ref(*sid).and_then(|s| s.agent_kind) == Some(AgentKind::Claude)
        });
        let Some(sid) = sid else {
            self.block_notice =
                Some(tr("Abra uma aba do Claude para ver a execução em grafo").to_string());
            return Task::none();
        };
        self.agent_run = Some(AgentRunPanel::new(sid));
        self.sync_terminal_focus();
        self.poll_agent_run()
    }

    /// Le, numa thread, as linhas novas do transcript da aba do grafo aberto.
    fn poll_agent_run(&mut self) -> Task<Message> {
        let Some(panel) = self.agent_run.as_mut() else {
            return Task::none();
        };
        let Some(dir) = agent_resume::claude_config_dir() else {
            return Task::none();
        };
        let Some(mut reader) = panel.reader.take() else {
            return Task::none();
        };
        let sid = panel.sid;
        Task::perform(
            async move {
                let (tx, rx) = iced::futures::channel::oneshot::channel();
                std::thread::spawn(move || {
                    let found = reader.poll(&dir, sid).is_some();
                    let _ = tx.send((reader, found));
                });
                rx.await.unwrap_or_default()
            },
            move |(reader, found)| Message::AgentRunLoaded(sid, Box::new(reader), found),
        )
    }

    /// Tela do fluxo, no modelo do Agent Control: a lista de pedidos à esquerda, o grafo ou
    /// a linha do tempo do pedido no centro e o detalhe do passo escolhido à direita.
    fn view_agent_run(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let Some(panel) = &self.agent_run else {
            return Space::new(Length::Shrink, Length::Shrink).into();
        };
        let now = Utc::now();
        let comma = decimal_comma();
        let session = self
            .session_ref(panel.sid)
            .map(|s| s.title.clone())
            .unwrap_or_default();
        let header = row![
            icons::icon(Icon::GitFork, 15.0, tokens.text_muted),
            text(tr("Fluxo da execução"))
                .size(type_scale::FIELD)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
            ui_text(truncate_single_line(&session, 60), tokens)
                .size(type_scale::META)
                .color(tokens.text_muted),
            horizontal_space(),
            flow_icon_button(Icon::Close, tr("Fechar"), Message::AgentRunClose, tokens),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let empty = if !panel.found {
            Some(tr("A conversa desta aba ainda não tem registro. Ele aparece depois da primeira mensagem ao Claude."))
        } else if panel.turns.is_empty() {
            Some(tr("Nenhum passo ainda. Mande uma mensagem ao Claude."))
        } else {
            None
        };
        let body: Element<'_, Message> = if let Some(msg) = empty {
            container(
                ui_text(msg, tokens)
                    .size(type_scale::BODY)
                    .color(tokens.text_muted),
            )
            .padding(24)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
        } else {
            let current = panel.current().unwrap_or(0);
            let last = panel.turns.len() - 1;
            let steps = panel.turns[current].steps.as_slice();
            let tree = trace_flow::FlowTree::build(
                steps,
                &panel.expanded,
                panel.mode == trace_flow::FlowMode::Graph,
                current == last,
                now,
            );
            let mut columns = row![
                self.view_flow_runs(panel, current, now),
                vertical_rule(1).style(theme::hairline_rule),
                self.view_flow_center(panel, steps, &tree, current == last, now, comma),
            ]
            .height(Length::Fill);
            let detail = panel
                .selected
                .as_deref()
                .and_then(|id| trace_flow::find_step(steps, id).map(|s| (id, s)));
            if let Some((id, step)) = detail {
                columns = columns
                    .push(vertical_rule(1).style(theme::hairline_rule))
                    .push(
                        container(view_flow_details(
                            step,
                            &tree,
                            id,
                            tokens,
                            now,
                            Message::AgentRunSelect,
                            Message::AgentRunToggleGroup,
                        ))
                        .width(Length::Fixed(320.0))
                        .height(Length::Fill),
                    );
            }
            columns.into()
        };
        container(
            column![
                container(header).padding([12, 16]),
                horizontal_rule(1).style(theme::hairline_rule),
                body,
            ]
            .height(Length::Fill),
        )
        .width(Length::Fill)
        .max_width(1480)
        .height(Length::Fill)
        .style(theme::palette_card)
        .into()
    }

    /// Lista de pedidos da tela do fluxo, do mais novo ao mais antigo, com o filtro em cima.
    fn view_flow_runs(
        &self,
        panel: &AgentRunPanel,
        current: usize,
        now: DateTime<Utc>,
    ) -> Element<'_, Message> {
        use trace_flow::{RunFilter, RunState, RunSummary};
        let tokens = self.active_tokens;
        let comma = decimal_comma();
        let last = panel.turns.len().saturating_sub(1);
        let runs: Vec<RunSummary> = panel
            .turns
            .iter()
            .enumerate()
            .map(|(i, t)| RunSummary::of(&t.steps, i == last, now))
            .collect();
        let live = runs.iter().filter(|r| r.state == RunState::Running).count();
        let errors = runs.iter().filter(|r| r.state == RunState::Error).count();
        let chip = |label: String, filter: RunFilter| {
            button(
                ui_text(label, tokens)
                    .size(type_scale::LABEL)
                    .font(tokens.font_medium()),
            )
            .padding([3, 8])
            .style(theme::settings_segment_button(panel.filter == filter))
            .on_press(Message::AgentRunFilter(filter))
        };
        let filters = container(
            row![
                chip(tr("Todos").to_string(), RunFilter::All),
                chip(
                    trf("Ao vivo ({count})", &[("count", &live)]),
                    RunFilter::Live
                ),
                chip(
                    trf("Erros ({count})", &[("count", &errors)]),
                    RunFilter::Errors
                ),
            ]
            .spacing(2),
        )
        .padding(2)
        .style(theme::settings_segment_track);

        let mut list = column![].spacing(2);
        let mut shown = 0;
        for (i, run) in runs.iter().enumerate().rev() {
            if !panel.filter.keeps(run.state) {
                continue;
            }
            shown += 1;
            let mut meta = Vec::new();
            if let Some(at) = run.started {
                meta.push(trace_flow::relative_time(at, now));
            }
            meta.push(match run.tools {
                1 => tr("1 ferramenta").to_string(),
                n => trf("{count} ferramentas", &[("count", &n)]),
            });
            if let Some(ms) = run.duration_ms {
                meta.push(agent_flow::duration_label(ms, comma));
            }
            let item = row![
                container(status_dot(run.state.color(&tokens), 7.0)).padding(Padding {
                    top: 5.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 0.0,
                }),
                column![
                    ui_text(truncate_single_line(&run.title, 70), tokens)
                        .size(type_scale::META)
                        .font(if i == current {
                            tokens.font_medium()
                        } else {
                            tokens.font_regular()
                        })
                        .color(tokens.text_primary),
                    ui_text(meta.join(" · "), tokens)
                        .size(type_scale::LABEL)
                        .color(tokens.text_muted),
                ]
                .spacing(3)
                .width(Length::Fill),
            ]
            .spacing(9);
            list = list.push(
                button(item)
                    .width(Length::Fill)
                    .padding([8, 10])
                    .style(theme::explorer_row_button(i == current))
                    .on_press(Message::AgentRunTurn(i)),
            );
        }
        if shown == 0 {
            list = list.push(
                container(
                    ui_text(tr("Nenhum pedido com este filtro."), tokens)
                        .size(type_scale::META)
                        .color(tokens.text_muted),
                )
                .padding([8, 10]),
            );
        }
        let mut col = column![
            ui_text(tr("Pedidos"), tokens)
                .size(type_scale::LABEL)
                .font(tokens.font_semibold())
                .color(tokens.text_muted),
            filters,
            scrollable(list)
                .height(Length::Fill)
                .style(theme::subtle_scrollbar),
        ]
        .spacing(10)
        .height(Length::Fill);
        if panel.hidden_turns > 0 {
            col = col.push(
                ui_text(
                    trf(
                        "{count} pedidos anteriores ficaram de fora.",
                        &[("count", &panel.hidden_turns)],
                    ),
                    tokens,
                )
                .size(type_scale::LABEL)
                .color(tokens.text_muted),
            );
        }
        container(col)
            .padding(12)
            .width(Length::Fixed(260.0))
            .height(Length::Fill)
            .into()
    }

    /// Centro da tela do fluxo: título, estado e números do pedido, a escolha entre grafo e
    /// linha do tempo, e a vista escolhida.
    fn view_flow_center(
        &self,
        panel: &AgentRunPanel,
        steps: &[TraceStep],
        tree: &trace_flow::FlowTree,
        live: bool,
        now: DateTime<Utc>,
        comma: bool,
    ) -> Element<'_, Message> {
        use trace_flow::FlowMode;
        let tokens = self.active_tokens;
        let root = &tree.nodes[0];
        let title = if root.title.is_empty() {
            tr("Pedido sem texto").to_string()
        } else {
            truncate_single_line(&root.title, 140)
        };
        let mode_button = |label: &'static str, mode: FlowMode| {
            button(
                ui_text(label, tokens)
                    .size(type_scale::META)
                    .font(tokens.font_medium()),
            )
            .padding([4, 12])
            .style(theme::settings_segment_button(panel.mode == mode))
            .on_press(Message::AgentRunMode(mode))
        };
        let head = row![
            column![
                ui_text(title, tokens)
                    .size(type_scale::INPUT)
                    .font(tokens.font_semibold())
                    .color(tokens.text_primary)
                    .wrapping(Wrapping::None),
                row![
                    run_badge(trace_flow::run_state(steps, live), tokens),
                    ui_text(run_meta(tree, now, comma), tokens)
                        .size(type_scale::META)
                        .color(tokens.text_muted),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            ]
            .spacing(6)
            .width(Length::Fill)
            .clip(true),
            container(
                row![
                    mode_button(tr("Grafo"), FlowMode::Graph),
                    mode_button(tr("Linha do tempo"), FlowMode::Timeline),
                ]
                .spacing(2),
            )
            .padding(2)
            .style(theme::settings_segment_track),
        ]
        .spacing(16)
        .align_y(Alignment::Center);

        let view: Element<'_, Message> = match panel.mode {
            FlowMode::Graph => iced::widget::Canvas::new(trace_flow::GraphCanvas {
                tree: tree.clone(),
                selected: panel.selected.clone(),
                tokens,
                ui_font: tokens.font_regular(),
                strong_font: tokens.font_semibold(),
                mono_font: crate::terminal::FONT_REGULAR,
                now,
                decimal_comma: comma,
                compact: false,
                fit_width: false,
                on_select: Message::AgentRunSelect,
                on_toggle_group: Message::AgentRunToggleGroup,
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
            FlowMode::Timeline => scrollable(
                iced::widget::Canvas::new(trace_flow::TimelineCanvas {
                    tree: tree.clone(),
                    selected: panel.selected.clone(),
                    tokens,
                    ui_font: tokens.font_regular(),
                    mono_font: crate::terminal::FONT_REGULAR,
                    now,
                    decimal_comma: comma,
                    on_select: Message::AgentRunSelect,
                })
                .width(Length::Fill)
                .height(Length::Fixed(trace_flow::timeline_height(tree))),
            )
            .height(Length::Fill)
            .style(theme::subtle_scrollbar)
            .into(),
        };
        column![
            container(head).padding([14, 18]),
            horizontal_rule(1).style(theme::hairline_rule),
            container(view).height(Length::Fill),
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    fn toggle_agent_inbox(&mut self) {
        self.agent_inbox_open = !self.agent_inbox_open;
        if self.agent_inbox_open {
            self.palette.close();
            self.agent_picker_open = false;
        }
        self.sync_terminal_focus();
    }

    /// Sessoes de agente de todos os workspaces, na ordem do inbox.
    fn agent_inbox_entries(&self) -> Vec<agent_inbox::InboxEntry> {
        let mut entries = Vec::new();
        for ws in &self.workspaces {
            for session in &ws.sessions {
                let prompt = self.session_credential_prompt(session.id);
                let tracker = self.agent_trackers.get(&session.id);
                let (status, waiting_since) = match (prompt, tracker) {
                    // Pedido de senha/confirmacao: aguarda voce, mesmo num terminal comum.
                    (Some(p), _) => (AgentStatus::WaitingInput, Some(p.since)),
                    (None, Some(t)) => (t.status(), t.waiting_since()),
                    (None, None) => continue,
                };
                entries.push(agent_inbox::InboxEntry {
                    session_id: session.id,
                    title: self.session_display_title(session.id, &session.title),
                    workspace: (ws.id != self.active_workspace).then(|| ws.name.clone()),
                    status,
                    waiting_since,
                    prompt: prompt.map(|p| p.kind),
                });
            }
        }
        agent_inbox::sort_entries(&mut entries);
        entries
    }

    fn status_bar_ai_label(&self) -> String {
        if let Some(sid) = self.active_session_id() {
            if let Some(session) = self.session_ref(sid) {
                if let Some(kind) = session.agent_kind {
                    return trf("IA · {name}", &[("name", &kind.display_name())]);
                }
            }
        }
        if let Some(first) = self.detected_agents.iter().find(|a| a.is_available()) {
            return trf("IA · {name}", &[("name", &first.name)]);
        }
        tr("IA · Local").to_string()
    }

    /// Re-evaluates the sleep inhibitor from agent activity and long-running commands.
    /// Atalho global: esconde a janela em foco ou traz a janela para frente.
    fn handle_global_hotkey(&mut self, event: crate::global_hotkey::Event) -> Task<Message> {
        use crate::global_hotkey::{toggle_action, Action, Event as HotkeyEvent, LABEL};
        let Some(id) = self.main_window_id else {
            return Task::none();
        };
        match event {
            HotkeyEvent::Unavailable => {
                self.block_notice = Some(trf(
                    "O atalho global {label} já está em uso por outro programa",
                    &[("label", &LABEL)],
                ));
                Task::none()
            }
            HotkeyEvent::Pressed => match toggle_action(self.window_hidden, self.window_focused) {
                Action::Hide => {
                    self.window_hidden = true;
                    window::change_mode(id, window::Mode::Hidden)
                }
                Action::Show => {
                    self.window_hidden = false;
                    Task::batch([
                        window::change_mode(id, window::Mode::Windowed),
                        window::minimize(id, false),
                        window::gain_focus(id),
                    ])
                }
            },
        }
    }

    /// Trata um endereco `orbit://` (ou uma pasta solta): traz a janela para frente e faz
    /// o pedido. Nada roda sozinho: um comando so fica digitado no prompt.
    fn handle_deep_link(&mut self, raw: &str) -> Task<Message> {
        use crate::deep_link::DeepLink;
        let link = match crate::deep_link::parse(raw) {
            Ok(link) => link,
            Err(err) => {
                self.block_notice =
                    Some(trf("Endereço orbit:// inválido: {err}", &[("err", &err)]));
                return self.bring_main_window_to_front();
            }
        };
        let front = self.bring_main_window_to_front();
        let action = match link {
            DeepLink::Open { path } => {
                if !path.is_dir() {
                    self.block_notice = Some(trf(
                        "Pasta não encontrada: {path}",
                        &[("path", &path.display().to_string())],
                    ));
                    return front;
                }
                let path = dunce::canonicalize(&path).unwrap_or(path);
                if let Some(id) = self.workspaces.iter().find(|w| w.cwd == path).map(|w| w.id) {
                    self.update(Message::SelectWorkspace(id))
                } else {
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(ToOwned::to_owned)
                        .unwrap_or_else(|| path.display().to_string());
                    self.add_workspace_with(name, path);
                    Task::none()
                }
            }
            DeepLink::NewTab { cwd, text } => {
                let cwd = cwd.filter(|c| c.is_dir());
                if let Some((session_id, title)) =
                    self.create_session_in_active_workspace_with_cwd(SessionKind::Shell, cwd)
                {
                    let ws_id = self.active_workspace;
                    self.workspace_tabs
                        .entry(ws_id)
                        .or_default()
                        .open_tab(session_id, title);
                    self.sync_terminal_focus();
                    self.persist_state();
                    if let Some(text) = text {
                        // Digita quando o shell mostra o prompt (OSC 133 B); sem integracao,
                        // digita depois de 3 s.
                        self.deep_link_typed.insert(session_id, text);
                        return Task::batch([
                            front,
                            Task::perform(
                                async { std::thread::sleep(StdDuration::from_secs(3)) },
                                move |()| Message::DeepLinkType(session_id),
                            ),
                        ]);
                    }
                }
                Task::none()
            }
            DeepLink::Palette => {
                if self.palette.is_open() {
                    Task::none()
                } else {
                    self.handle_shortcut(AppShortcut::ToggleCommandPalette)
                }
            }
        };
        Task::batch([front, action])
    }

    fn type_deep_link_text(&mut self, session_id: SessionId) {
        if let Some(text) = self.deep_link_typed.remove(&session_id) {
            if let Some(pty) = self.ptys.get(&session_id) {
                let _ = pty.write_bytes(text.as_bytes());
            }
        }
    }

    fn bring_main_window_to_front(&mut self) -> Task<Message> {
        let Some(id) = self.main_window_id else {
            return Task::none();
        };
        self.window_hidden = false;
        Task::batch([
            window::change_mode(id, window::Mode::Windowed),
            window::minimize(id, false),
            window::gain_focus(id),
        ])
    }

    fn refresh_keep_awake(&mut self) {
        let (running_agents, _) = self.status_bar_agent_counts();
        let running: std::collections::HashSet<SessionId> = self
            .terminals
            .iter()
            .filter(|(_, term)| term.has_running_block())
            .map(|(sid, _)| *sid)
            .collect();
        self.keep_awake.update(
            self.config.keep_awake,
            running_agents > 0,
            &running,
            Instant::now(),
        );
    }

    fn status_bar_agent_counts(&self) -> (usize, usize) {
        let mut running = 0usize;
        let mut waiting = 0usize;
        for (&sid, machine) in &self.agent_trackers {
            if self.session_credential_prompt(sid).is_some() {
                waiting += 1;
                continue;
            }
            match machine.status() {
                AgentStatus::Running => running += 1,
                AgentStatus::WaitingInput => waiting += 1,
                AgentStatus::Idle | AgentStatus::Exited => {}
            }
        }
        // Terminais comuns parados num pedido de senha tambem aguardam voce.
        waiting += self
            .terminals
            .iter()
            .filter(|(sid, term)| {
                !self.agent_trackers.contains_key(sid) && term.credential_prompt().is_some()
            })
            .count();
        (running, waiting)
    }

    /// True when the welcome (empty) screen is what the main pane renders.
    fn welcome_visible(&self) -> bool {
        self.active_tab().is_none()
    }

    fn view_main_pane(&self) -> Element<'_, Message> {
        let body: Element<'_, Message> = if let Some(tab) = self.active_tab() {
            if let Some(kind) = tab.tool_kind() {
                match kind {
                    ToolTabKind::Notes => self.view_notes_stage(),
                    ToolTabKind::Browser => self.view_browser_panel(),
                    ToolTabKind::Orchestrator => self.view_orchestrator_tab(),
                    ToolTabKind::Git => self
                        .git_view
                        .view(self.active_tokens, self.git_mono_font())
                        .map(Message::GitView),
                }
            } else if let Some(file_id) = tab.file_id() {
                self.view_file_editor(file_id)
            } else if self.detached.window_for_tab(tab.id).is_some() {
                self.view_detached_placeholder(tab)
            } else if self.floating.is_floating(tab.id) {
                self.view_floating_placeholder()
            } else {
                self.view_tab_panes(tab)
            }
        } else {
            self.view_empty_state()
        };

        let mut pane_col = column![].height(Length::Fill).width(Length::Fill);

        if self.active_file_id().is_some_and(|id| {
            !self.image_viewers.contains_key(&id) && !self.pdf_viewers.contains_key(&id)
        }) {
            pane_col = pane_col
                .push(self.view_pane_header())
                .push(horizontal_rule(1).style(theme::subtle_rule));
        }

        // Avisos de agente e de bloco flutuam sobre o painel em vez de entrar no fluxo da
        // coluna: assim aparecer ou sumir um aviso (o que acontece ao digitar) nao muda a
        // altura do terminal, nao redimensiona o PTY e nao faz o shell ou o agente redesenhar
        // a tela inteira. A arvore de widgets fica estavel (sempre `stack`), entao o estado do
        // terminal tambem nao e recriado quando um aviso surge.
        let mut overlay = column![].width(Length::Fill).height(Length::Fill);
        if let Some(notifications) = self.view_agent_notifications() {
            overlay =
                overlay.push(mouse_area(notifications).interaction(iced::mouse::Interaction::Idle));
        }
        overlay = overlay.push(vertical_space());
        if self.active_file_id().is_none() {
            if let Some(notice) = self.block_notice.as_deref() {
                let tokens = self.active_tokens;
                overlay = overlay.push(
                    row![
                        horizontal_space(),
                        mouse_area(
                            container(
                                ui_text(notice, tokens)
                                    .size(12)
                                    .color(tokens.text_muted)
                                    .wrapping(Wrapping::None),
                            )
                            .padding([6, 14])
                            .style(theme::editor_find_bar),
                        )
                        .interaction(iced::mouse::Interaction::Pointer)
                        .on_press(Message::NoticeDismiss),
                    ]
                    .width(Length::Fill),
                );
            }
        }

        pane_col = pane_col.push(
            stack![
                container(body).height(Length::Fill).width(Length::Fill),
                overlay
            ]
            .width(Length::Fill)
            .height(Length::Fill),
        );

        pane_col.into()
    }

    /// Unified 40px title bar (section 4.1): logo, workspace switcher, text-only tabs, `+`,
    /// search pill and own window controls. Empty space drags the window; a double click
    /// toggles maximize.
    fn view_topbar(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let bar_h = Length::Fixed(theme::dim::TOPBAR_HEIGHT);

        let logo = container(icons::orbit_logo(18.0, tokens.text_primary))
            .width(Length::Fixed(theme::dim::RAIL_WIDTH))
            .height(bar_h)
            .center_x(Length::Fixed(theme::dim::RAIL_WIDTH))
            .center_y(bar_h);

        let ws_name = self
            .active_workspace()
            .map(|w| w.name.as_str())
            .unwrap_or("orbit");
        let workspace_switcher = button(
            row![
                text(truncate_single_line(ws_name, 24))
                    .size(theme::type_scale::BODY)
                    .font(tokens.font_medium())
                    .color(tokens.text_secondary)
                    .wrapping(Wrapping::None),
                icons::icon(Icon::ChevronDown, 14.0, tokens.text_muted),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([5, 8])
        .style(theme::chrome_ghost_button)
        .on_press(Message::ActivitySelect(ActivityItem::Sessions));

        let separator = container(Space::new(Length::Fixed(1.0), Length::Fixed(14.0)))
            .style(theme::vertical_separator);

        let mut tabs_row = row![].spacing(2).align_y(Alignment::Center);
        if let Some(manager) = self.active_tabs() {
            let active_idx = manager.active_index();
            for (idx, tab) in manager.tabs().iter().enumerate() {
                tabs_row = tabs_row.push(self.view_topbar_tab(tab, active_idx == Some(idx)));
            }
        }
        tabs_row = tabs_row.push(
            button(
                container(icons::icon(Icon::Plus, 14.0, tokens.text_muted))
                    .center_x(Length::Fixed(28.0))
                    .center_y(Length::Fixed(28.0)),
            )
            .width(Length::Fixed(28.0))
            .height(Length::Fixed(28.0))
            .padding(0)
            .style(theme::chrome_ghost_button)
            .on_press(Message::NewTab),
        );

        let tabs_scroll = scrollable(tabs_row)
            .direction(scrollable::Direction::Horizontal(
                scrollable::Scrollbar::new().width(0).scroller_width(0),
            ))
            .width(Length::Shrink);

        let search_pill = button(
            container(
                row![
                    icons::icon(Icon::Search, 14.0, tokens.text_muted),
                    text(tr("Buscar ou executar"))
                        .size(theme::type_scale::BODY)
                        .font(tokens.font_regular())
                        .color(tokens.text_muted)
                        .wrapping(Wrapping::None),
                    horizontal_space(),
                    text("Ctrl K")
                        .size(11)
                        .font(tokens.font_regular())
                        .color(tokens.text_muted)
                        .wrapping(Wrapping::None),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .height(Length::Fill)
            .center_y(Length::Fill),
        )
        .width(Length::Fixed(theme::dim::SEARCH_PILL_WIDTH))
        .height(Length::Fixed(theme::dim::TAB_HEIGHT))
        .padding([0, 10])
        .style(theme::chrome_ghost_button)
        .on_press(Message::PaletteOpen);

        // No modo foco as abas (e o seletor de workspace e a busca) somem;
        // ficam o logo, a area de arrastar da barra e os controles da janela.
        let focus = self.focus_mode.is_on();
        let mut left = row![logo].align_y(Alignment::Center).height(bar_h);
        if !focus {
            left = left.push(workspace_switcher);
            // Com a barra vertical as abas ficam na coluna a esquerda.
            if !self.config.vertical_tabs {
                left = left
                    .push(Space::new(Length::Fixed(6.0), Length::Shrink))
                    .push(separator)
                    .push(Space::new(Length::Fixed(6.0), Length::Shrink))
                    .push(tabs_scroll);
            }
        }

        let mut bar = row![left, horizontal_space()]
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .height(bar_h);
        if !focus {
            bar = bar
                .push(search_pill)
                .push(Space::new(Length::Fixed(8.0), Length::Shrink));
        }
        let bar = bar.push(self.view_window_controls());

        mouse_area(
            container(bar)
                .width(Length::Fill)
                .height(bar_h)
                .style(theme::chrome_container),
        )
        .on_press(Message::TitleBarPressed)
        .into()
    }

    /// Ponto de estado, titulo, numero de paineis e fechar (no hover ou na aba ativa):
    /// o mesmo rotulo na barra superior e na barra vertical.
    fn tab_label<'a>(
        &'a self,
        tab: &'a TerminalTab,
        is_active: bool,
        hovered: bool,
        max_chars: usize,
        fill_title: bool,
    ) -> iced::widget::Row<'a, Message> {
        let tokens = self.active_tokens;
        let (title, shell) = self.tab_display_parts(tab);
        let agent_status = self.tab_agent_status(tab);
        let is_dirty = tab
            .file_id()
            .and_then(|id| self.editors.get(&id))
            .is_some_and(EditorDocument::is_dirty);

        let mut label = row![].spacing(8).align_y(Alignment::Center);
        if let Some(dot) = tab_state_dot(is_dirty, agent_status) {
            let color = match dot {
                TabDot::Running => tokens.accent,
                TabDot::Attention => {
                    if agent_status.is_some_and(AgentStatus::is_waiting_input) && !self.pulse_phase
                    {
                        Color {
                            a: 0.35,
                            ..tokens.warning
                        }
                    } else {
                        tokens.warning
                    }
                }
            };
            label = label.push(status_dot(color, 5.0));
        }
        // Todo tipo de aba tem seu ícone, para a fileira ler como abas e não como texto solto.
        let kind_icon = if let Some(agent) = self.tab_active_agent(tab) {
            Some(icons::agent_icon(agent))
        } else if tab.file_id().is_some() {
            Some(Icon::FileCode)
        } else if tab.is_terminal() {
            Some(Icon::Terminal)
        } else {
            None
        };
        if let Some(kind_icon) = kind_icon {
            label = label.push(icons::icon(
                kind_icon,
                13.0,
                if is_active {
                    tokens.accent
                } else {
                    tokens.text_muted
                },
            ));
        }
        if self.tab_rang_bell(tab) {
            label = label.push(icons::icon(Icon::Bell, 11.0, tokens.warning));
        }
        if let Some((_, draft)) = self.tab_rename.as_ref().filter(|(id, _)| *id == tab.id) {
            label = label.push(
                text_input(tr("Título automático"), draft)
                    .id(text_input::Id::new(TAB_RENAME_INPUT_ID))
                    .on_input(Message::TabRenameChanged)
                    .on_submit(Message::TabRenameConfirm)
                    .font(tokens.font_regular())
                    .size(theme::type_scale::BODY)
                    .padding([2, 6])
                    .width(Length::Fixed(180.0))
                    .style(theme::command_input_style),
            );
        } else {
            let title_text = text(truncate_single_line(&title, max_chars))
                .size(theme::type_scale::BODY)
                .font(if is_active {
                    tokens.font_medium()
                } else {
                    tokens.font_regular()
                })
                .color(if is_active {
                    tokens.text_primary
                } else if hovered {
                    tokens.text_secondary
                } else {
                    tokens.text_muted
                })
                .wrapping(Wrapping::None);
            match shell {
                // O shell fica ao lado, apagado: a pasta é o que distingue as abas.
                Some(shell) => {
                    label = label.push(
                        row![
                            title_text,
                            text(shell)
                                .size(theme::type_scale::META)
                                .font(tokens.font_regular())
                                .color(tokens.text_muted)
                                .wrapping(Wrapping::None),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center)
                        .width(if fill_title {
                            Length::Fill
                        } else {
                            Length::Shrink
                        }),
                    );
                }
                None => {
                    label = label.push(title_text.width(if fill_title {
                        Length::Fill
                    } else {
                        Length::Shrink
                    }));
                }
            }
        }
        if let Some(chip) = self.view_agent_options_chip(tab, is_active || hovered) {
            label = label.push(chip);
        }
        let pane_count = tab.pane_count();
        if pane_count > 1 {
            label = label.push(
                text(format!("{pane_count}"))
                    .size(11)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
            );
        }
        if self.detached.window_for_tab(tab.id).is_some() {
            label = label.push(icons::icon(Icon::ExternalLink, 11.0, tokens.text_muted));
        }
        if self.floating.is_floating(tab.id) {
            label = label.push(icons::icon(Icon::WindowRestore, 11.0, tokens.text_muted));
        }

        let close: Element<'a, Message> = if tab_close_visible(is_active, hovered) {
            button(
                container(icons::icon(Icon::Close, 10.0, tokens.text_muted))
                    .center_x(Length::Fixed(16.0))
                    .center_y(Length::Fixed(16.0)),
            )
            .width(Length::Fixed(16.0))
            .height(Length::Fixed(16.0))
            .padding(0)
            .style(theme::tab_close_button)
            .on_press(Message::CloseTab(tab.id))
            .into()
        } else {
            Space::new(Length::Fixed(16.0), Length::Fixed(16.0)).into()
        };
        label = label.push(close);
        label
    }

    /// Text-only tab: inactive transparent `fg-3`, active `sel`/`fg`, optional 5px state dot,
    /// close button only on hover or when active.
    fn view_topbar_tab<'a>(
        &'a self,
        tab: &'a TerminalTab,
        is_active: bool,
    ) -> Element<'a, Message> {
        let tokens = self.active_tokens;
        let hovered = self.hovered_tab == Some(tab.id);
        let label = self.tab_label(tab, is_active, hovered, 28, false);

        let tab_body = container(label)
            .height(Length::Fixed(theme::dim::TAB_HEIGHT))
            .padding(Padding {
                top: 0.0,
                right: 6.0,
                bottom: 0.0,
                left: 12.0,
            })
            .center_y(Length::Fixed(theme::dim::TAB_HEIGHT))
            .style(theme::topbar_tab(is_active, hovered));
        let tab_body: Element<'a, Message> = match self.tab_progress(tab) {
            Some(progress) => {
                // 2px line along the bottom edge, stacked over the tab: no layout change.
                let (fraction, color) = crate::terminal::progress_visual(&tokens, progress);
                let filled = (fraction * 1000.0).round().clamp(0.0, 1000.0) as u16;
                let line = row![
                    container(Space::new(Length::Fill, Length::Fixed(2.0)))
                        .width(Length::FillPortion(filled.max(1)))
                        .style(move |_: &Theme| container::Style {
                            background: Some(color.into()),
                            ..container::Style::default()
                        }),
                    Space::new(
                        Length::FillPortion(1000 - filled.min(999)),
                        Length::Fixed(2.0)
                    ),
                ];
                stack![
                    tab_body,
                    column![Space::new(Length::Fill, Length::Fill), line]
                        .height(Length::Fixed(theme::dim::TAB_HEIGHT)),
                ]
                .into()
            }
            None if is_active => stack![
                tab_body,
                column![
                    Space::new(Length::Fill, Length::Fill),
                    row![
                        Space::new(Length::Fixed(10.0), Length::Fixed(2.0)),
                        container(Space::new(Length::Fill, Length::Fixed(2.0)))
                            .width(Length::Fill)
                            .style(theme::topbar_tab_marker),
                        Space::new(Length::Fixed(10.0), Length::Fixed(2.0)),
                    ],
                ]
                .height(Length::Fixed(theme::dim::TAB_HEIGHT)),
            ]
            .into(),
            None => tab_body.into(),
        };
        mouse_area(tab_body)
            .on_press(Message::SelectTab(tab.id))
            .on_middle_press(Message::CloseTab(tab.id))
            .on_enter(Message::TabHover(Some(tab.id)))
            .on_exit(Message::TabHover(None))
            .interaction(iced::mouse::Interaction::Pointer)
            .into()
    }

    /// Minimize, maximize/restore and close (46x40 each, icon 14).
    fn view_window_controls(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let control = |kind: WindowControl, icon: Icon, msg: Message| -> Element<'_, Message> {
            let hovered = self.hovered_window_control == Some(kind);
            let is_close = kind == WindowControl::Close;
            mouse_area(
                button(
                    container(icons::icon(
                        icon,
                        theme::dim::WINDOW_ICON,
                        theme::window_control_icon_color(&tokens, hovered, is_close),
                    ))
                    .center_x(Length::Fixed(theme::dim::WINDOW_BUTTON_WIDTH))
                    .center_y(Length::Fixed(theme::dim::TOPBAR_HEIGHT)),
                )
                .width(Length::Fixed(theme::dim::WINDOW_BUTTON_WIDTH))
                .height(Length::Fixed(theme::dim::TOPBAR_HEIGHT))
                .padding(0)
                .style(theme::window_control_button(is_close))
                .on_press(msg),
            )
            .on_enter(Message::WindowControlHover(Some(kind)))
            .on_exit(Message::WindowControlHover(None))
            .into()
        };
        let maximize_icon = if self.window_maximized {
            Icon::WindowRestore
        } else {
            Icon::WindowMaximize
        };
        row![
            control(
                WindowControl::Minimize,
                Icon::WindowMinimize,
                Message::WindowMinimize
            ),
            control(
                WindowControl::Maximize,
                maximize_icon,
                Message::WindowToggleMaximize
            ),
            control(
                WindowControl::Close,
                Icon::Close,
                Message::WindowCloseButton
            ),
        ]
        .align_y(Alignment::Center)
        .into()
    }

    fn view_orchestrator_tab(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let orch = &self.orchestrator;
        let now = Instant::now();
        let providers = orchestrator_providers(&self.detected_agents);
        let active =
            resolve_active_provider(&providers, self.config.orchestrator_provider.as_deref())
                .cloned();
        let available: Vec<_> = providers.iter().filter(|p| p.available).collect();
        let can_run = RunnerConfig::resolve(active.as_ref(), PathBuf::from(".")).is_some();

        // Header: title + status line (dot + phase · progress · time).
        let (dot_color, status_line) = match &orch.phase {
            Phase::Idle => match &active {
                Some(p) if self.config.orchestrator_mode == OrchestratorMode::Manual => (
                    tokens.fg4,
                    trf("Modo manual · planeja com {name}", &[("name", &p.name)]),
                ),
                Some(_) if self.config.orchestrator_mode == OrchestratorMode::Advisor => {
                    let s = self.advisor_settings();
                    (
                        tokens.fg4,
                        trf(
                            "Modo Advisor · executor {executor} · conselheiro {advisor} · até {limit} chamadas",
                            &[
                                ("executor", &crate::advisor_settings::entry_label(&s.executor)),
                                ("advisor", &crate::advisor_settings::entry_label(&s.advisor)),
                                ("limit", &s.call_limit()),
                            ],
                        ),
                    )
                }
                Some(p) => (
                    tokens.fg4,
                    trf("Pronto para executar com {name}", &[("name", &p.name)]),
                ),
                None if can_run => (tokens.fg4, tr("Modo de simulacao (plano fixo)").to_string()),
                None => (
                    tokens.fg4,
                    tr("Instale um agente CLI para iniciar tarefas").to_string(),
                ),
            },
            Phase::Planning if orch.advisor_reviewing_plan() => (
                tokens.accent,
                tr("Conselheiro revisando o plano").to_string(),
            ),
            Phase::Planning => (
                tokens.accent,
                trf(
                    "Planejando com {name}",
                    &[(
                        "name",
                        &orch
                            .cfg
                            .as_ref()
                            .map_or(tr("o agente"), |c| c.provider_name.as_str()),
                    )],
                ),
            ),
            Phase::Review => (
                tokens.accent,
                trf(
                    "Revise o plano · {count} etapas · escolha o modelo de cada uma",
                    &[("count", &orch.runs.len())],
                ),
            ),
            Phase::Error(_) => (tokens.danger, tr("Falha no planejamento").to_string()),
            phase => {
                let (done, total) = orch.progress();
                let label = match phase {
                    Phase::Running => tr("Em andamento").to_string(),
                    Phase::Stopped => tr("Interrompido").to_string(),
                    _ => tr(orbit_core::overall_status(&orch.runs).display_name()).to_string(),
                };
                let color = match phase {
                    Phase::Running => tokens.accent,
                    Phase::Stopped => tokens.warning,
                    _ if orch
                        .runs
                        .iter()
                        .all(|r| r.state == orbit_core::SubtaskState::Done) =>
                    {
                        tokens.success
                    }
                    _ => tokens.danger,
                };
                let mut line = trf(
                    "{label} · {done} de {total} etapas concluídas",
                    &[("label", &label), ("done", &done), ("total", &total)],
                );
                if orch.is_advisor() {
                    let (used, limit) = orch.advisor_budget();
                    line.push_str(&trf(
                        " · conselheiro {used} de {limit}",
                        &[("used", &used), ("limit", &limit)],
                    ));
                }
                if let Some(d) = orch.elapsed(now) {
                    line.push_str(&format!(" · {}", orbit_core::format_duration(d)));
                }
                (color, line)
            }
        };
        let title = if orch.task.is_empty() {
            tr("Orquestrador").to_string()
        } else {
            orch.task.clone()
        };
        let title_col = column![
            text(title)
                .size(18)
                .font(tokens.font_semibold())
                .color(tokens.text_primary)
                .wrapping(Wrapping::None),
            row![
                container(Space::new(6, 6)).style(theme::status_dot(dot_color, 6.0)),
                ui_text(status_line, tokens)
                    .size(12)
                    .color(tokens.text_muted),
            ]
            .spacing(7)
            .align_y(Alignment::Center),
        ]
        .spacing(6)
        .width(Length::Fill);

        let selector: Element<'_, Message> = match &active {
            Some(p) => button(
                row![
                    ui_text(p.name.clone(), tokens)
                        .size(12)
                        .color(tokens.text_secondary),
                    icons::icon(Icon::ChevronDown, 12.0, tokens.text_muted),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([4, 6])
            .style(theme::chrome_ghost_button)
            .on_press(Message::ToggleOrchestratorMenu)
            .into(),
            None => ui_text(tr("Nenhum agente encontrado no PATH"), tokens)
                .size(12)
                .color(tokens.text_muted)
                .into(),
        };
        let mode = self.config.orchestrator_mode;
        let busy_now = orch.is_active();
        let seg = |m: OrchestratorMode| -> Element<'_, Message> {
            let on = mode == m;
            button(ui_text(m.display_name(), tokens).size(12).color(if on {
                tokens.text_primary
            } else {
                tokens.text_muted
            }))
            .padding([4, 10])
            .style(theme::explorer_row_button(on))
            .on_press_maybe((!busy_now).then_some(Message::OrchestratorSetMode(m)))
            .into()
        };
        let segmented = row![
            seg(OrchestratorMode::Auto),
            seg(OrchestratorMode::Manual),
            seg(OrchestratorMode::Advisor)
        ]
        .spacing(2)
        .align_y(Alignment::Center);
        // ADVISOR: models live in Configurações > Orquestrador.
        let advisor_link: Element<'_, Message> = if mode == OrchestratorMode::Advisor {
            button(
                row![
                    icons::icon(Icon::Settings, 12.0, tokens.text_muted),
                    ui_text(tr("Modelos do Advisor"), tokens)
                        .size(12)
                        .color(tokens.text_secondary),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([4, 6])
            .style(theme::chrome_ghost_button)
            .on_press(Message::OrchestratorOpenSettings)
            .into()
        } else {
            Space::new(0, 0).into()
        };
        let header = row![
            title_col,
            column![segmented, selector, advisor_link]
                .spacing(6)
                .align_x(Alignment::End)
        ]
        .spacing(12)
        .align_y(Alignment::Start);

        let mut body = column![header].spacing(14).width(Length::Fill);
        if self.orchestrator_menu_open && !available.is_empty() {
            let mut list = column![].spacing(2).align_x(Alignment::End);
            for p in &available {
                let is_active = active.as_ref().is_some_and(|a| a.id == p.id);
                let color = if is_active {
                    tokens.accent
                } else {
                    tokens.text_secondary
                };
                list = list.push(
                    button(ui_text(p.name.clone(), tokens).size(12).color(color))
                        .padding([5, 8])
                        .style(theme::chrome_ghost_button)
                        .on_press(Message::OrchestratorProviderSelected(p.id.clone())),
                );
            }
            body = body.push(
                container(list)
                    .width(Length::Fill)
                    .align_x(alignment::Horizontal::Right),
            );
        }

        // Task row: discreet input + primary action (or Parar while active).
        let busy = orch.is_active();
        let mut input = text_input(
            tr("Descreva a tarefa para o orquestrador"),
            &orch.task_input,
        )
        .size(13)
        .padding([8, 10])
        .font(tokens.font_regular())
        .style(theme::command_input_style);
        if !busy {
            input = input
                .on_input(Message::OrchestratorTaskInput)
                .on_submit(Message::OrchestratorStart);
        }
        let action: Element<'_, Message> = if orch.phase == Phase::Review {
            row![
                button(ui_text(tr("Descartar"), tokens).size(12))
                    .padding([8, 14])
                    .style(theme::secondary_button)
                    .on_press(Message::OrchestratorStop),
                button(ui_text(tr("Executar"), tokens).size(12))
                    .padding([8, 14])
                    .style(theme::primary_button)
                    .on_press(Message::OrchestratorConfirm),
            ]
            .spacing(8)
            .into()
        } else if busy {
            button(
                row![
                    icons::icon(Icon::Interrupt, 12.0, tokens.text_primary),
                    ui_text(tr("Parar"), tokens).size(12),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([8, 14])
            .style(theme::secondary_button)
            .on_press(Message::OrchestratorStop)
            .into()
        } else {
            let enabled = can_run && !orch.task_input.trim().is_empty();
            let btn = button(ui_text(tr("Planejar e executar"), tokens).size(12))
                .padding([8, 14])
                .style(theme::primary_button)
                .on_press_maybe(enabled.then_some(Message::OrchestratorStart));
            if can_run {
                btn.into()
            } else {
                tooltip(
                    btn,
                    container(
                        ui_text(tr("Instale claude, codex, gemini ou agy no PATH"), tokens)
                            .size(11),
                    )
                    .padding([4, 8])
                    .style(theme::tooltip_box),
                    tooltip::Position::Bottom,
                )
                .into()
            }
        };
        body = body.push(row![input, action].spacing(8).align_y(Alignment::Center));
        if let Some(ws) = self
            .active_workspace()
            .filter(|w| !w.linked_vaults.is_empty())
        {
            let names: Vec<String> = ws.linked_vaults.iter().map(|v| vault_label(v)).collect();
            body = body.push(
                row![
                    icons::icon(Icon::Link, 11.0, tokens.text_muted),
                    ui_text(
                        trf("Referência: {names}", &[("names", &names.join(", "))]),
                        tokens
                    )
                    .size(11)
                    .color(tokens.text_muted),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        if !can_run {
            body = body.push(
                ui_text(
                    tr("Nenhum provider disponivel: instale claude, codex, gemini ou agy no PATH."),
                    tokens,
                )
                .size(12)
                .color(tokens.warning),
            );
        }
        if let Phase::Error(e) = &orch.phase {
            body = body.push(
                ui_text(
                    trf("Não foi possível planejar: {err}", &[("err", e)]),
                    tokens,
                )
                .size(12)
                .color(tokens.danger),
            );
        }

        if mode == OrchestratorMode::Manual && matches!(orch.phase, Phase::Idle | Phase::Error(_)) {
            body = body.push(self.view_orchestrator_profile());
        }

        let graph = GraphCanvas::from_state(
            orch,
            tokens,
            tokens.font_medium(),
            crate::terminal::FONT_REGULAR,
            now,
            Message::OrchestratorSelect,
            Message::OrchestratorGraphView,
        );
        let center: Element<'_, Message> = match graph {
            Some(g) => {
                let waterfall = g.waterfall();
                let mut col = column![iced::widget::Canvas::new(g)
                    .width(Length::Fill)
                    .height(Length::Fill)]
                .spacing(10)
                .height(Length::Fill);
                if let Some(w) = waterfall {
                    let h = w.visible_height();
                    let ch = w.content_height();
                    col = col.push(horizontal_rule(1).style(theme::hairline_rule));
                    col = col.push(
                        scrollable(
                            iced::widget::Canvas::new(w)
                                .width(Length::Fill)
                                .height(Length::Fixed(ch)),
                        )
                        .height(Length::Fixed(h))
                        .style(theme::subtle_scrollbar),
                    );
                }
                if orch.summary.is_some() {
                    col = col.push(
                        column![
                            text(tr("Resumo"))
                                .size(12)
                                .font(tokens.font_medium())
                                .color(tokens.text_muted),
                            container(
                                text_editor(&orch.summary_content)
                                    .on_action(Message::OrchestratorSummaryAction)
                                    .font(crate::terminal::FONT_REGULAR)
                                    .size(12)
                                    .padding(10)
                                    .height(Length::Fixed(170.0)),
                            )
                            .width(Length::Fill),
                        ]
                        .spacing(6),
                    );
                }
                col.into()
            }
            None => {
                let msg = match &orch.phase {
                    Phase::Planning => tr("Dividindo a tarefa em etapas..."),
                    _ => tr("Descreva uma tarefa: o planejador divide em etapas e executa cada uma com o modelo adequado ao tier, em paralelo quando possivel."),
                };
                container(ui_text(msg, tokens).size(12).color(tokens.text_muted))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .center_x(Length::Fill)
                    .center_y(Length::Fill)
                    .into()
            }
        };
        body = body.push(center);

        let main = container(body.height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .padding([20, 24]);

        match self.view_orchestrator_inspector() {
            Some(inspector) => row![
                main,
                vertical_rule(1).style(theme::hairline_rule),
                inspector
            ]
            .height(Length::Fill)
            .into(),
            None => main.into(),
        }
    }

    /// MANUAL tier table: one line per tier with provider and model pickers.
    fn view_orchestrator_profile(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let profile = self.manual_profile();
        let picks = self.manual_provider_picks();
        let mut col = column![row![
            text(tr("Perfil manual"))
                .size(12)
                .font(tokens.font_medium())
                .color(tokens.text_muted)
                .width(Length::Fill),
            ui_text(tr("salvo automaticamente"), tokens)
                .size(11)
                .color(tokens.text_muted),
        ]
        .align_y(Alignment::Center)]
        .spacing(6);
        for &tier in TaskTier::ALL {
            let entry = profile.entry(tier);
            let resolved = entry.resolved();
            let kind = resolved.as_ref().map(|(k, _)| *k);
            let provider_pick = pick_list(
                picks.clone(),
                kind.map(|kind| ProviderPick { kind }),
                move |p| Message::OrchestratorProfileProvider(tier, p),
            )
            .text_size(12)
            .padding([5, 8])
            .width(Length::Fixed(150.0))
            .style(theme::settings_pick_list);
            let model_pick = pick_list(
                orbit_core::model_options(kind.unwrap_or(AgentKind::Claude)),
                resolved.map(|(_, m)| m),
                move |m| Message::OrchestratorProfileModel(tier, m),
            )
            .text_size(12)
            .padding([5, 8])
            .width(Length::Fixed(190.0))
            .style(theme::settings_pick_list);
            col = col.push(horizontal_rule(1).style(theme::hairline_rule));
            col = col.push(
                row![
                    ui_text(tr(tier.display_name()), tokens)
                        .size(13)
                        .color(tokens.text_secondary)
                        .width(Length::Fixed(64.0)),
                    provider_pick,
                    model_pick,
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            );
        }
        container(col).max_width(480).into()
    }

    /// Footer of the orchestrator inspector: Review actions or Parar/Reexecutar tudo.
    fn view_orchestrator_footer(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let orch = &self.orchestrator;
        let busy = orch.is_active();
        let footer = if orch.phase == Phase::Review {
            row![
                button(ui_text(tr("Descartar"), tokens).size(12))
                    .padding([7, 12])
                    .style(theme::secondary_button)
                    .on_press(Message::OrchestratorStop),
                button(ui_text(tr("Executar"), tokens).size(12))
                    .padding([7, 12])
                    .style(theme::primary_button)
                    .on_press(Message::OrchestratorConfirm),
            ]
            .spacing(8)
        } else {
            row![
                button(
                    row![
                        icons::icon(Icon::Interrupt, 12.0, tokens.text_primary),
                        ui_text(tr("Parar tudo"), tokens).size(12),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([7, 12])
                .style(theme::secondary_button)
                .on_press_maybe(busy.then_some(Message::OrchestratorStop)),
                button(
                    row![
                        icons::icon(Icon::Refresh, 12.0, tokens.text_primary),
                        ui_text(tr("Reexecutar tudo"), tokens).size(12),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([7, 12])
                .style(theme::secondary_button)
                .on_press_maybe((!busy).then_some(Message::OrchestratorRerun)),
            ]
            .spacing(8)
        };
        footer.into()
    }

    /// Label/value row of the orchestrator inspector.
    fn orchestrator_kv(&self, k: &'static str, v: String, mono: bool) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let value = text(v).size(13).color(tokens.text_primary).font(if mono {
            crate::terminal::FONT_REGULAR
        } else {
            tokens.font_regular()
        });
        row![
            ui_text(k, tokens)
                .size(12)
                .color(tokens.text_muted)
                .width(Length::Fixed(84.0)),
            value,
        ]
        .align_y(Alignment::Center)
        .into()
    }

    /// "Consumo por papel" block (ADVISOR mode).
    fn view_orchestrator_usage(&self) -> Option<Element<'_, Message>> {
        let orch = &self.orchestrator;
        if !orch.is_advisor() {
            return None;
        }
        let tokens = self.active_tokens;
        let (used, limit) = orch.advisor_budget();
        let mut col = column![ui_text(tr("Consumo por papel"), tokens)
            .size(12)
            .color(tokens.text_muted)]
        .spacing(8);
        for role in [Role::Executor, Role::Advisor] {
            col = col.push(self.orchestrator_kv(
                tr(role.display_name()),
                usage_label(orch.usage_for(role)),
                false,
            ));
        }
        col = col.push(self.orchestrator_kv(
            tr("Chamadas"),
            trf("{used} de {limit}", &[("used", &used), ("limit", &limit)]),
            false,
        ));
        Some(col.into())
    }

    /// Inspector of an advisor node.
    fn view_advisor_inspector(&self, id: &str) -> Option<Element<'_, Message>> {
        let tokens = self.active_tokens;
        let orch = &self.orchestrator;
        let call = orch.advisor_call(id)?;
        let now = Instant::now();
        let mut details = column![
            self.orchestrator_kv("Status", tr(call.state.display_name()).to_string(), false),
            self.orchestrator_kv(
                tr("Momento"),
                tr(call.point.display_name()).to_string(),
                false
            ),
        ]
        .spacing(10);
        if let Some(title) = call.subtask.as_deref().and_then(|sid| {
            orch.runs
                .iter()
                .find(|r| r.id == sid)
                .map(|r| r.title.clone())
        }) {
            details = details.push(self.orchestrator_kv(tr("Etapa"), title, false));
        }
        details = details
            .push(self.orchestrator_kv("Provider", call.kind.display_name().to_string(), false))
            .push(self.orchestrator_kv(tr("Modelo"), call.model.clone(), true))
            .push(
                self.orchestrator_kv(
                    tr("Duração"),
                    call.elapsed(now)
                        .map_or("-".to_string(), orbit_core::format_duration),
                    false,
                ),
            )
            .push(self.orchestrator_kv(tr("Consumo"), usage_label(orch.usage_of(id)), false));
        let mut col = column![
            row![
                container(Space::new(7, 7))
                    .style(theme::status_dot(state_color(call.state, &tokens), 7.0)),
                text(tr("Conselheiro"))
                    .size(15)
                    .font(tokens.font_semibold())
                    .color(tokens.text_primary),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            details,
        ]
        .spacing(18);
        if let Some(outcome) = &call.outcome {
            col = col.push(
                column![
                    ui_text(tr("Resultado"), tokens)
                        .size(12)
                        .color(tokens.text_muted),
                    ui_text(outcome.clone(), tokens)
                        .size(13)
                        .color(tokens.text_secondary),
                ]
                .spacing(6),
            );
        }
        if let Some(usage) = self.view_orchestrator_usage() {
            col = col.push(usage);
        }
        let tail = orbit_core::tail_lines(&call.output_tail, 14);
        col = col.push(
            column![
                ui_text(tr("Última saída"), tokens)
                    .size(12)
                    .color(tokens.text_muted),
                scrollable(
                    text(if tail.is_empty() {
                        tr("(sem saída ainda)").to_string()
                    } else {
                        tail
                    })
                    .size(12)
                    .font(crate::terminal::FONT_REGULAR)
                    .color(tokens.text_secondary),
                )
                .height(Length::Fill),
            ]
            .spacing(6)
            .height(Length::Fill),
        );
        col = col.push(self.view_orchestrator_footer());
        Some(
            container(col.height(Length::Fill))
                .width(Length::Fixed(300.0))
                .height(Length::Fill)
                .padding([20, 22])
                .into(),
        )
    }

    fn view_orchestrator_inspector(&self) -> Option<Element<'_, Message>> {
        let tokens = self.active_tokens;
        let orch = &self.orchestrator;
        if let Some(id) = orch
            .selected
            .as_deref()
            .filter(|id| orch.advisor_call(id).is_some())
        {
            return self.view_advisor_inspector(id);
        }
        let run = orch.selected_run()?;
        let sub = orch.selected_subtask()?;
        let now = Instant::now();
        let kv = |k: &'static str, v: String, mono: bool| -> Element<'_, Message> {
            let value = text(v).size(13).color(tokens.text_primary).font(if mono {
                crate::terminal::FONT_REGULAR
            } else {
                tokens.font_regular()
            });
            row![
                ui_text(k, tokens)
                    .size(12)
                    .color(tokens.text_muted)
                    .width(Length::Fixed(84.0)),
                value,
            ]
            .align_y(Alignment::Center)
            .into()
        };
        let mut status = tr(run.state.display_name()).to_string();
        if let Some(code) = run.exit_code {
            status.push_str(&format!(" (exit {code})"));
        }
        let duration = run
            .elapsed(now)
            .map_or("-".to_string(), orbit_core::format_duration);
        let reason = if orch.is_advisor() {
            tr("Modo Advisor: toda etapa roda no executor.").to_string()
        } else if sub.reason.trim().is_empty() {
            trf(
                "Tier {tier} definido pelo planejador.",
                &[("tier", &tr(sub.tier.display_name()))],
            )
        } else {
            sub.reason.clone()
        };
        let tail = orbit_core::tail_lines(&run.output_tail, 14);
        let editable =
            orch.phase == Phase::Review && orch.cfg.as_ref().is_some_and(|c| c.manual.is_some());
        let mut details = column![kv("Status", status, false)].spacing(10);
        if editable {
            let cfg = orch.cfg.as_ref();
            let (kind, model) = cfg.map_or(
                (
                    AgentKind::Claude,
                    orbit_core::model_for(AgentKind::Claude, sub.tier),
                ),
                |c| c.resolve_model(&sub.id, sub.tier),
            );
            let sid = sub.id.clone();
            let sid2 = sub.id.clone();
            let label = |k: &'static str| {
                ui_text(k, tokens)
                    .size(12)
                    .color(tokens.text_muted)
                    .width(Length::Fixed(84.0))
            };
            let provider_pick = pick_list(
                self.manual_provider_picks(),
                Some(ProviderPick { kind }),
                move |p| Message::OrchestratorOverrideProvider(sid.clone(), p),
            )
            .text_size(12)
            .padding([5, 8])
            .width(Length::Fill)
            .style(theme::settings_pick_list);
            let model_pick = pick_list(orbit_core::model_options(kind), Some(model), move |m| {
                Message::OrchestratorOverrideModel(sid2.clone(), m)
            })
            .text_size(12)
            .padding([5, 8])
            .width(Length::Fill)
            .style(theme::settings_pick_list);
            details = details
                .push(row![label("Provider"), provider_pick].align_y(Alignment::Center))
                .push(row![label(tr("Modelo")), model_pick].align_y(Alignment::Center));
            if orch
                .cfg
                .as_ref()
                .and_then(|c| c.override_for(&sub.id))
                .is_some()
            {
                details = details.push(
                    button(ui_text(tr("Restaurar padrão do perfil"), tokens).size(12))
                        .padding([6, 12])
                        .style(theme::sel_button)
                        .on_press(Message::OrchestratorOverrideClear(sub.id.clone())),
                );
            }
        } else {
            details = details
                .push(kv(
                    "Provider",
                    orch.subtask_provider_name(&sub.id, sub.tier),
                    false,
                ))
                .push(kv(tr("Modelo"), orch.model_label(&sub.id, sub.tier), true));
        }
        details = details
            .push(kv("Tier", tr(sub.tier.display_name()).to_string(), false))
            .push(kv(tr("Duração"), duration, false));
        if orch.is_advisor() {
            details = details.push(kv(
                tr("Consumo"),
                usage_label(orch.usage_of(&sub.id)),
                false,
            ));
        }
        let deps = orch.dependency_titles(&sub.id);
        if !deps.is_empty() {
            details = details.push(kv(tr("Depende de"), deps.join(", "), false));
        }
        let attempts = orch.attempt_count(&sub.id);
        if attempts > 1 {
            details = details.push(kv(tr("Tentativas"), attempts.to_string(), false));
        }
        let mut col = column![
            row![
                container(Space::new(7, 7))
                    .style(theme::status_dot(state_color(run.state, &tokens), 7.0)),
                text(run.title.clone())
                    .size(15)
                    .font(tokens.font_semibold())
                    .color(tokens.text_primary),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            details,
            column![
                ui_text(tr("Por que este modelo"), tokens)
                    .size(12)
                    .color(tokens.text_muted),
                ui_text(reason, tokens)
                    .size(13)
                    .color(tokens.text_secondary),
            ]
            .spacing(6),
        ]
        .spacing(18);
        if let Some(usage) = self.view_orchestrator_usage() {
            col = col.push(usage);
        }
        if sub.changes_code {
            col = col.push(
                ui_text(tr("Altera código: executa em git worktree isolado"), tokens)
                    .size(12)
                    .color(tokens.text_muted),
            );
        }
        col = col.push(
            column![
                ui_text(tr("Última saída"), tokens)
                    .size(12)
                    .color(tokens.text_muted),
                scrollable(
                    text(if tail.is_empty() {
                        tr("(sem saída ainda)").to_string()
                    } else {
                        tail
                    })
                    .size(12)
                    .font(crate::terminal::FONT_REGULAR)
                    .color(tokens.text_secondary),
                )
                .height(Length::Fill),
            ]
            .spacing(6)
            .height(Length::Fill),
        );
        let footer = self.view_orchestrator_footer();
        if let Some(hint) = orch.skipped_hint(&sub.id) {
            col = col.push(ui_text(hint, tokens).size(12).color(tokens.text_muted));
        }
        let node_action: Option<(Icon, &'static str, Message)> = if orch.can_stop_node(&sub.id) {
            Some((
                Icon::Interrupt,
                tr("Parar etapa"),
                Message::OrchestratorStopNode(sub.id.clone()),
            ))
        } else if orch.can_rerun_node(&sub.id) {
            Some((
                Icon::Refresh,
                tr("Reexecutar etapa"),
                Message::OrchestratorRerunNode(sub.id.clone()),
            ))
        } else {
            None
        };
        if let Some((icon, label, msg)) = node_action {
            col = col.push(
                button(
                    row![
                        icons::icon(icon, 12.0, tokens.text_primary),
                        ui_text(label, tokens).size(12),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([7, 12])
                .width(Length::Fill)
                .style(theme::secondary_button)
                .on_press(msg),
            );
        }
        col = col.push(footer);
        Some(
            container(col.height(Length::Fill))
                .width(Length::Fixed(300.0))
                .height(Length::Fill)
                .padding([20, 22])
                .into(),
        )
    }

    fn view_pane_header(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let ws = self.active_workspace();
        let main_pane = self.panel_widths().main_pane;
        let compact_actions = main_pane < 700.0;
        let bar_spacing = if compact_actions { 6 } else { 10 };
        let bar_padding = if compact_actions { [7, 10] } else { [7, 14] };

        if let Some(doc) = self.active_editor() {
            let ws_root = ws.map(|w| w.cwd.as_path());
            let rel_path = doc.display_path(ws_root);
            let (line0, col0) = doc.cursor_position();
            let dirty = doc.is_dirty();
            let show_line_ending = main_pane >= 720.0;
            let show_cursor_pos = main_pane >= 620.0;
            let crumbs = if doc.is_virtual() {
                vec![truncate_single_line(
                    &rel_path,
                    adaptive_cwd_chars(main_pane),
                )]
            } else {
                breadcrumb_segments(&rel_path, adaptive_cwd_chars(main_pane))
            };
            let last = crumbs.len().saturating_sub(1);
            let mut crumb_row = row![].spacing(4).align_y(Alignment::Center);
            for (i, seg) in crumbs.into_iter().enumerate() {
                if i > 0 {
                    crumb_row = crumb_row.push(icons::icon(Icon::ChevronRight, 12.0, tokens.fg4));
                }
                crumb_row = crumb_row.push(if i == last {
                    text(seg)
                        .size(13)
                        .font(tokens.font_medium())
                        .color(tokens.text_primary)
                        .wrapping(Wrapping::None)
                } else {
                    text(seg)
                        .size(13)
                        .font(tokens.font_regular())
                        .color(tokens.text_muted)
                        .wrapping(Wrapping::None)
                });
            }
            let title_col = container(crumb_row).width(Length::Fill).clip(true);

            let mut bar_row = row![title_col]
                .spacing(bar_spacing)
                .align_y(Alignment::Center);

            if let Some(ref notice) = doc.status_notice {
                bar_row = bar_row.push(
                    container(
                        text(notice.as_str())
                            .size(10)
                            .font(tokens.font_medium())
                            .wrapping(Wrapping::None),
                    )
                    .padding([3, 8])
                    .style(theme::status_badge(tokens.success)),
                );
            } else if let Some(ref notice) = self.block_notice {
                bar_row = bar_row.push(
                    container(
                        text(notice.as_str())
                            .size(10)
                            .font(tokens.font_medium())
                            .wrapping(Wrapping::None),
                    )
                    .padding([3, 8])
                    .style(theme::status_badge(tokens.warning)),
                );
            }

            let meta_text = |label: String| {
                text(label)
                    .size(12)
                    .font(FONT_REGULAR)
                    .color(tokens.text_muted)
                    .wrapping(Wrapping::None)
            };
            if main_pane >= 560.0 {
                if let Some(blame) = self.git_blame.line(&doc.path, line0) {
                    let label = truncate_single_line(
                        &git_blame::blame_label(blame, git_blame::now_unix()),
                        if main_pane >= 900.0 { 64 } else { 36 },
                    );
                    let label = meta_text(label);
                    bar_row = bar_row.push(if blame.is_uncommitted() {
                        Element::from(label)
                    } else {
                        tooltip(
                            button(label)
                                .padding([2, 6])
                                .style(theme::status_bar_button)
                                .on_press(Message::CopyBlameHash(blame.hash.clone())),
                            container(ui_text(tr("Clique para copiar o hash"), tokens).size(11))
                                .padding([4, 8])
                                .style(theme::tooltip_box),
                            tooltip::Position::Bottom,
                        )
                        .into()
                    });
                }
            }
            bar_row = bar_row.push(meta_text(doc.language_label.to_string()));

            if show_cursor_pos {
                bar_row = bar_row.push(meta_text(format!("Ln {}, Col {}", line0 + 1, col0 + 1)));
            }

            if let Some(id) = self.active_file_id() {
                let n = self
                    .lsp_diags
                    .get(&id)
                    .map(|d| crate::diagnostics::count_by_severity(d).total())
                    .unwrap_or(0);
                if n > 0 {
                    bar_row = bar_row.push(
                        button(meta_text(crate::diagnostics::problems_label(n)))
                            .padding([2, 6])
                            .style(theme::icon_ghost_button)
                            .on_press(Message::LspToggleList),
                    );
                }
            }

            if show_line_ending {
                bar_row = bar_row.push(meta_text(doc.line_ending.label().to_string()));
            }

            bar_row = bar_row.push_maybe(
                crate::remote_settings::status_indicator(&self.remote, tokens)
                    .map(|e| e.map(Message::Remote)),
            );

            if dirty {
                bar_row = bar_row.push(
                    container(
                        text(tr("• Modificado"))
                            .size(11)
                            .font(tokens.font_medium())
                            .wrapping(Wrapping::None),
                    )
                    .padding([3, 8])
                    .style(theme::status_badge(tokens.warning)),
                );
            } else {
                bar_row = bar_row.push(
                    text(if doc.is_virtual() {
                        "Virtual"
                    } else {
                        tr("Salvo")
                    })
                    .size(11)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted)
                    .wrapping(Wrapping::None),
                );
            }

            let find_pad = if compact_actions { [4, 7] } else { [4, 9] };
            let save_pad = if compact_actions { [4, 8] } else { [4, 10] };

            if crate::file_preview::PreviewKind::for_path(&doc.path).is_some() {
                let previewing = self
                    .active_file_id()
                    .is_some_and(|id| self.previews.contains_key(&id));
                let (icon, label) = if previewing {
                    (Icon::FileCode, tr("Código"))
                } else {
                    (Icon::FileText, tr("Prévia"))
                };
                bar_row = bar_row.push(
                    button(
                        row![
                            icons::icon(icon, 12.0, tokens.text_secondary),
                            ui_text(label, tokens).size(11).wrapping(Wrapping::None),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding(find_pad)
                    .style(theme::secondary_button)
                    .on_press(Message::EditorTogglePreview),
                );
            }

            bar_row = bar_row
                .push(
                    button(
                        row![
                            icons::icon(Icon::Search, 12.0, tokens.text_secondary),
                            ui_text(tr("Buscar"), tokens)
                                .size(11)
                                .wrapping(Wrapping::None),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding(find_pad)
                    .style(theme::secondary_button)
                    .on_press(Message::EditorToggleFind),
                )
                .push(
                    button(
                        row![
                            icons::icon(
                                Icon::Save,
                                12.0,
                                if dirty {
                                    tokens.on_accent
                                } else {
                                    tokens.text_secondary
                                },
                            ),
                            text(tr("Salvar"))
                                .size(11)
                                .font(tokens.font_medium())
                                .wrapping(Wrapping::None),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding(save_pad)
                    .style(if dirty {
                        theme::primary_button
                    } else {
                        theme::secondary_button
                    })
                    .on_press(Message::EditorSaveActive),
                );

            return container(bar_row)
                .padding(bar_padding)
                .width(Length::Fill)
                .style(theme::topbar_container)
                .into();
        }

        let active_session_id = self.active_session_id();
        let session = active_session_id.and_then(|id| self.session_ref(id));
        let active_term = active_session_id.and_then(|id| self.terminals.get(&id));
        let compact_status = main_pane < 780.0;
        let show_grid_size = main_pane >= 700.0;

        let ws_name = ws.map(|w| w.name.as_str()).unwrap_or("Local");
        let cwd_raw = session
            .map(|s| shorten_cwd(&s.cwd.display().to_string()))
            .or_else(|| ws.map(|w| shorten_cwd(&w.cwd.display().to_string())))
            .unwrap_or_else(|| ".".to_string());
        let cwd_text = truncate_single_line(&cwd_raw, adaptive_cwd_chars(main_pane));

        let (session_icon, header_title_raw) = match (active_session_id, session) {
            (Some(sid), Some(s)) => {
                let title = self.session_display_title(sid, &s.title);
                let kind_icon = match (self.session_active_agent(sid), s.kind) {
                    (Some(agent), _) => icons::agent_icon(agent),
                    (None, SessionKind::Agent) => Icon::Agent,
                    (None, SessionKind::Shell) => Icon::Terminal,
                };
                (kind_icon, format!("{ws_name} / {title}"))
            }
            _ => (Icon::Folder, format!("{ws_name} / {}", tr("Sem aba ativa"))),
        };
        let header_title = truncate_single_line(&header_title_raw, adaptive_title_chars(main_pane));

        let active_agent_status = active_session_id
            .filter(|&id| self.is_agent_session(id))
            .map(|id| self.agent_status(id));

        let status_text_raw = if let Some(agent_status) = active_agent_status {
            agent_status.description().to_string()
        } else {
            active_session_id
                .and_then(|id| self.session_status.get(&id).cloned())
                .unwrap_or_else(|| tr("Pronto").to_string())
        };
        let status_text = compact_status_text(&status_text_raw, compact_status);
        let is_online = active_session_id
            .map(|id| self.ptys.contains_key(&id))
            .unwrap_or(false);
        let status_color = if let Some(agent_status) = active_agent_status {
            agent_status_color(agent_status, &tokens)
        } else if is_online {
            tokens.success
        } else if active_session_id.is_some() {
            tokens.danger
        } else {
            tokens.text_muted
        };

        let title_col = container(
            column![
                text(header_title)
                    .size(13)
                    .font(tokens.font_medium())
                    .color(tokens.text_primary)
                    .wrapping(Wrapping::None),
                text(cwd_text)
                    .size(11)
                    .font(FONT_REGULAR)
                    .color(tokens.text_muted)
                    .wrapping(Wrapping::None),
            ]
            .spacing(1),
        )
        .width(Length::Fill)
        .clip(true);

        let mut bar_row = row![
            icons::icon(
                session_icon,
                15.0,
                if active_session_id.is_some() {
                    tokens.accent
                } else {
                    tokens.text_muted
                },
            ),
            title_col,
        ]
        .spacing(bar_spacing)
        .align_y(Alignment::Center);

        if let (Some(sid), Some(term)) = (active_session_id, active_term) {
            let offset = term.emulator().display_offset();
            if offset > 0 {
                bar_row = bar_row.push(
                    container(
                        text(format!("SCROLL -{offset}"))
                            .size(10)
                            .font(tokens.font_medium())
                            .wrapping(Wrapping::None),
                    )
                    .padding([3, 8])
                    .style(theme::status_badge(tokens.warning)),
                );
            }
            if let Some(ref notice) = self.block_notice {
                bar_row = bar_row.push(
                    container(
                        text(notice.as_str())
                            .size(10)
                            .font(tokens.font_medium())
                            .wrapping(Wrapping::None),
                    )
                    .padding([3, 8])
                    .style(theme::status_badge(tokens.success)),
                );
            }
            let session_blocks_on = self.session_blocks_enabled(sid);
            if active_agent_status.is_some() {
                bar_row = bar_row.push(
                    container(
                        text("RAW · AGENT")
                            .size(10)
                            .font(tokens.font_medium())
                            .wrapping(Wrapping::None),
                    )
                    .padding([3, 8])
                    .style(theme::status_badge(tokens.text_muted)),
                );
            } else if session_blocks_on && term.is_alt_screen() {
                bar_row = bar_row.push(
                    container(
                        text("RAW · ALT")
                            .size(10)
                            .font(tokens.font_medium())
                            .wrapping(Wrapping::None),
                    )
                    .padding([3, 8])
                    .style(theme::status_badge(tokens.warning)),
                );
            } else {
                let (mode_label, mode_color) = if session_blocks_on {
                    ("BLOCKS", tokens.accent)
                } else {
                    ("RAW", tokens.text_muted)
                };
                bar_row = bar_row.push(
                    button(
                        row![
                            icons::icon(Icon::Blocks, 11.0, mode_color),
                            text(mode_label)
                                .size(10)
                                .font(tokens.font_medium())
                                .wrapping(Wrapping::None),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding(if compact_actions { [3, 6] } else { [3, 8] })
                    .style(theme::mode_badge_button(mode_color))
                    .on_press(Message::ToggleBlocksMode),
                );
            }
            if show_grid_size {
                let size = term.size();
                bar_row = bar_row.push(
                    container(
                        text(format!("{}x{}", size.cols, size.rows))
                            .size(10)
                            .font(FONT_REGULAR)
                            .wrapping(Wrapping::None),
                    )
                    .padding([3, 8])
                    .style(theme::status_badge(tokens.text_muted)),
                );
            }
        }

        let status_badge_content: Element<'_, Message> = row![
            status_dot(status_color, 6.0),
            text(status_text)
                .size(11)
                .font(tokens.font_medium())
                .wrapping(Wrapping::None),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into();

        bar_row = bar_row.push_maybe(
            crate::remote_settings::status_indicator(&self.remote, tokens)
                .map(|e| e.map(Message::Remote)),
        );
        bar_row = bar_row.push(
            container(status_badge_content)
                .padding(if compact_actions { [3, 7] } else { [3, 8] })
                .style(theme::status_badge(status_color)),
        );

        if active_session_id.is_some() {
            let action_pad = if compact_actions { [4, 7] } else { [4, 9] };
            bar_row = bar_row
                .push(
                    button(
                        row![
                            icons::icon(Icon::Interrupt, 12.0, tokens.text_secondary),
                            ui_text("Ctrl+C", tokens).size(11).wrapping(Wrapping::None),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding(action_pad)
                    .style(theme::secondary_button)
                    .on_press(Message::SendInterrupt),
                )
                .push(
                    button(
                        row![
                            icons::icon(Icon::Clear, 12.0, tokens.text_secondary),
                            ui_text(tr("Limpar"), tokens)
                                .size(11)
                                .wrapping(Wrapping::None),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding(action_pad)
                    .style(theme::secondary_button)
                    .on_press(Message::ClearTerminal),
                );
        }

        container(bar_row)
            .padding(bar_padding)
            .width(Length::Fill)
            .style(theme::topbar_container)
            .into()
    }

    /// Barra de busca no scrollback (36 px) acima do grid do terminal ativo.
    fn view_terminal_search_bar(&self) -> Option<Element<'_, Message>> {
        let term = self
            .active_session_id()
            .and_then(|id| self.terminals.get(&id))?;
        let search = term.search()?;
        let tokens = self.active_tokens;

        let counter_color =
            if search.error.is_some() || (!search.query.is_empty() && search.index.is_empty()) {
                tokens.warning
            } else {
                tokens.text_muted
            };
        let regex_on = search.options.regex;
        let regex_btn = button(text(".*").size(12).font(FONT_REGULAR).color(if regex_on {
            tokens.accent
        } else {
            tokens.text_muted
        }))
        .padding([4, 7])
        .style(theme::nav_item_button(regex_on))
        .on_press(Message::TermSearchToggleRegex);

        let mut bar = row![
            icons::icon(Icon::Search, 13.0, tokens.text_muted),
            text_input(tr("Buscar no scrollback"), &search.query)
                .id(search.input_id.clone())
                .on_input(Message::TermSearchQueryChanged)
                .on_submit(Message::TermSearchSubmit)
                .font(tokens.font_regular())
                .padding([4, 2])
                .size(13)
                .width(Length::Fixed(300.0))
                .style(theme::terminal_search_input_style),
            regex_btn,
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        if let Some(err) = &search.error {
            bar = bar.push(
                ui_text(trf("padrão inválido: {err}", &[("err", err)]), tokens)
                    .size(12)
                    .color(tokens.warning)
                    .wrapping(Wrapping::None),
            );
        }

        bar = bar
            .push(horizontal_space())
            .push(
                text(search.counter())
                    .size(12)
                    .font(FONT_REGULAR)
                    .color(counter_color),
            )
            .push(
                button(icons::icon(Icon::ChevronUp, 12.0, tokens.text_secondary))
                    .padding([4, 6])
                    .style(theme::icon_ghost_button)
                    .on_press(Message::TermSearchPrev),
            )
            .push(
                button(icons::icon(Icon::ChevronDown, 12.0, tokens.text_secondary))
                    .padding([4, 6])
                    .style(theme::icon_ghost_button)
                    .on_press(Message::TermSearchNext),
            )
            .push(
                button(icons::icon(Icon::Close, 12.0, tokens.text_muted))
                    .padding([4, 6])
                    .style(theme::icon_ghost_button)
                    .on_press(Message::TermSearchClose),
            );

        Some(
            column![
                container(bar)
                    .padding([0, 12])
                    .height(Length::Fixed(36.0))
                    .align_y(Alignment::Center)
                    .width(Length::Fill)
                    .style(theme::editor_find_bar),
                horizontal_rule(1).style(theme::subtle_rule),
            ]
            .width(Length::Fill)
            .into(),
        )
    }

    fn view_tab_panes<'a>(&'a self, tab: &'a TerminalTab) -> Element<'a, Message> {
        let Some(grid_container) = self.view_pane_grid(
            tab,
            // Com o painel flutuante em foco, o teclado e dele.
            self.input_overlay_active() || self.floating.is_focused(),
            Message::FocusPane,
            Message::ResizePane,
            Message::ClosePane,
        ) else {
            return self.view_empty_state();
        };

        let grid_container: Element<'a, Message> = match self.view_terminal_search_bar() {
            Some(bar) => column![bar, grid_container]
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
            None => grid_container,
        };

        if self.config.background.scope == BackgroundScope::Terminal {
            let term_bg = self.active_tokens.terminal_palette.default_bg;
            let base_color = Color::from_rgb8(term_bg.r, term_bg.g, term_bg.b);
            if let Some(bg_widget) = self
                .background_image
                .view_background(&self.config.background, base_color)
            {
                return stack![bg_widget, grid_container]
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .into();
            }
        }

        if self.composer_active() {
            return stack![grid_container, self.view_composer()]
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
        }

        grid_container
    }

    /// Grade de paineis de uma aba de terminal. As mensagens de foco, redimensionamento e
    /// fechamento vem de fora porque a mesma grade aparece na janela principal e nas
    /// janelas destacadas.
    fn view_pane_grid<'a>(
        &'a self,
        tab: &'a TerminalTab,
        keyboard_blocked: bool,
        on_click: impl Fn(pane_grid::Pane) -> Message + 'a,
        on_resize: impl Fn(pane_grid::ResizeEvent) -> Message + 'a,
        on_close: impl Fn(pane_grid::Pane) -> Message,
    ) -> Option<Element<'a, Message>> {
        let (panes, focused_pane, _) = tab.terminal_parts()?;
        let tokens = self.active_tokens;
        let multi_pane = tab.pane_count() > 1;
        let mut appearance = self.appearance;
        appearance.cursor_blink_visible = self.cursor_blink_visible;
        let focus_zoom = self.focus_mode.is_on();

        let grid = pane_grid::PaneGrid::new(panes, |pane, &session_id, _is_maximized| {
            let is_focused = pane == focused_pane;
            let search_open = self
                .terminals
                .get(&session_id)
                .is_some_and(|t| t.search().is_some() || t.quick_select().is_some());
            let accepts_keyboard = is_focused && !keyboard_blocked && !search_open;
            let blocks_enabled = self.session_blocks_enabled(session_id);

            let body: Element<'a, Message> = if let Some(term) = self.terminals.get(&session_id) {
                // Block actions float inside the terminal canvas on hover/focus; there is no
                // fixed toolbar above the grid any more. No modo foco, o painel
                // focado ganha zoom de fonte; os outros ficam na aparencia global.
                let pane_appearance = if focus_zoom && is_focused {
                    focus_zoom_appearance(appearance)
                } else {
                    appearance
                };
                let widget: Element<'a, Message> = TerminalWidget::new(
                    term,
                    pane_appearance,
                    accepts_keyboard,
                    blocks_enabled,
                    &self.link_detector,
                    &self.active_link_context,
                    Message::Terminal,
                )
                .drop_target(
                    self.explorer_drag
                        .as_ref()
                        .is_some_and(drop_paths::ExplorerDrag::is_dragging),
                )
                .into();
                let emu = term.emulator();
                let archived = emu.archive().lines();
                if archived > 0 && emu.display_offset() == emu.history_size() {
                    // No topo do histórico vivo: avisa que há linhas mais antigas compactadas.
                    let strip = container(
                        row![
                            text(trf(
                                "{count} linhas mais antigas foram compactadas",
                                &[("count", &format_thousands(archived))],
                            ))
                            .size(11)
                            .font(tokens.font_regular())
                            .color(tokens.text_secondary)
                            .wrapping(Wrapping::None),
                            horizontal_space(),
                            button(text(tr("Ver histórico completo")).size(11))
                                .padding([3, 10])
                                .style(theme::secondary_button)
                                .on_press(Message::OpenFullScrollback(session_id)),
                        ]
                        .spacing(10)
                        .align_y(Alignment::Center),
                    )
                    .padding([4, 12])
                    .width(Length::Fill)
                    .style(theme::editor_find_bar);
                    stack![widget, strip].into()
                } else {
                    widget
                }
            } else {
                container(
                    column![
                        icons::icon(Icon::Terminal, 22.0, tokens.text_muted),
                        text(tr("Sessão encerrada"))
                            .size(13)
                            .font(tokens.font_medium())
                            .color(tokens.text_secondary),
                        ui_text(
                            tr("Feche este painel com Ctrl+W ou abra uma nova aba com Ctrl+T."),
                            tokens,
                        )
                        .size(11)
                        .color(tokens.text_muted),
                    ]
                    .spacing(6)
                    .align_x(Alignment::Center),
                )
                .padding(20)
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .into()
            };

            // Foco segue o mouse: entrar no corpo de outro painel avisa o
            // app, que decide (opcao ligada, sem overlay...) em HoverPane.
            // O mouse_area so observa a entrada e repassa os eventos ao
            // terminal; com um painel so nao ha o que seguir.
            let body: Element<'a, Message> = if multi_pane {
                // O terminal pinta o painel inteiro e cobriria a borda do container, entao
                // o anel de foco vai numa camada por cima, sem fundo e sem capturar o mouse.
                let ring = container(Space::new(Length::Fill, Length::Fill))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::pane_focus_ring(is_focused));
                mouse_area(stack![body, ring])
                    .on_enter(Message::HoverPane(pane))
                    .into()
            } else {
                body
            };

            let mut content = pane_grid::Content::new(body)
                .style(theme::pane_content_style(is_focused, multi_pane));

            if multi_pane {
                let session_ref = self.session_ref(session_id);
                let fallback = session_ref.map(|s| s.title.as_str()).unwrap_or("Terminal");
                let (title, shell) = self.session_display_parts(session_id, fallback);
                let kind_icon = match (
                    self.session_active_agent(session_id),
                    session_ref.map(|s| s.kind),
                ) {
                    (Some(agent), _) => icons::agent_icon(agent),
                    (None, Some(SessionKind::Agent)) => Icon::Agent,
                    _ => Icon::Terminal,
                };

                let mut title_row = row![].spacing(6).align_y(Alignment::Center);
                if is_focused {
                    title_row = title_row.push(status_dot(tokens.accent, 6.0));
                }
                title_row = title_row
                    .push(icons::icon(
                        kind_icon,
                        12.0,
                        if is_focused {
                            tokens.accent
                        } else {
                            tokens.text_muted
                        },
                    ))
                    .push(
                        text(title)
                            .size(11)
                            .font(if is_focused {
                                tokens.font_medium()
                            } else {
                                tokens.font_regular()
                            })
                            .color(if is_focused {
                                tokens.text_primary
                            } else {
                                tokens.text_muted
                            }),
                    );
                if let Some(shell) = shell {
                    title_row = title_row.push(
                        text(shell)
                            .size(11)
                            .font(tokens.font_regular())
                            .color(tokens.text_muted),
                    );
                }

                let mut controls_row = row![].spacing(6).align_y(Alignment::Center);
                if let Some(term) = self.terminals.get(&session_id) {
                    let sz = term.size();
                    controls_row = controls_row.push(
                        text(format!("{}x{}", sz.cols, sz.rows))
                            .size(10)
                            .font(FONT_REGULAR)
                            .color(tokens.text_muted),
                    );
                }
                controls_row = controls_row.push(
                    button(icons::icon(Icon::Close, 11.0, tokens.text_muted))
                        .padding([3, 5])
                        .style(theme::icon_ghost_button)
                        .on_press(on_close(pane)),
                );

                let title_bar = pane_grid::TitleBar::new(title_row)
                    .controls(pane_grid::Controls::new(controls_row))
                    .padding([4, 8])
                    .style(theme::pane_header_container(is_focused));

                content = content.title_bar(title_bar);
            }

            content
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .spacing(if multi_pane { 4 } else { 0 })
        .on_click(on_click)
        .on_resize(6, on_resize)
        .style(theme::pane_grid_style);

        Some(
            container(grid)
                .padding(if multi_pane { 4 } else { 0 })
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
        )
    }

    /// Overlay do compositor: cartao `raised` ancorado na base do painel do terminal.
    /// Painel de processos: lista por aba, linhas com hairline, numeros em mono.
    fn view_processes(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let mono = self.appearance.font_for_style(false, false);
        let header = row![
            text(tr("Processos"))
                .size(15)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
            ui_text(
                self.processes
                    .snapshot
                    .as_ref()
                    .map(|s| trf("{count} em execução", &[("count", &s.process_count())]))
                    .unwrap_or_default(),
                tokens
            )
            .size(12)
            .color(tokens.text_muted),
            horizontal_space(),
            button(icons::icon(Icon::Close, 14.0, tokens.text_muted))
                .padding([6, 6])
                .style(theme::icon_ghost_button)
                .on_press(Message::ProcessesClose),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let mut body = column![header].spacing(12);

        if !process_panel::SUPPORTED {
            body = body.push(
                ui_text(tr("Processos não disponíveis nesta plataforma"), tokens)
                    .size(13)
                    .color(tokens.text_muted),
            );
            return container(body)
                .padding(16)
                .width(Length::Fixed(720.0))
                .style(theme::palette_card)
                .into();
        }

        let search = text_input(tr("Buscar por nome ou PID"), &self.processes.query)
            .id(text_input::Id::new("orbit-processes-search"))
            .on_input(Message::ProcessesQuery)
            .font(tokens.font_regular())
            .padding([7, 10])
            .size(13)
            .style(theme::command_input_style);
        let sort_button = |label: &'static str, sort: ProcessSort| {
            button(ui_text(label, tokens).size(12))
                .padding([5, 10])
                .style(theme::palette_row_button(self.processes.sort == sort))
                .on_press(Message::ProcessesSort(sort))
        };
        body = body.push(
            row![
                search,
                sort_button(tr("Árvore"), ProcessSort::Tree),
                sort_button("CPU", ProcessSort::Cpu),
                sort_button(tr("Memória"), ProcessSort::Memory),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );

        let num = |value: String, width: f32| {
            text(value)
                .font(mono)
                .size(12)
                .color(tokens.text_secondary)
                .width(Length::Fixed(width))
                .align_x(alignment::Horizontal::Right)
        };
        let head = |label: &'static str, width: f32| {
            ui_text(label, tokens)
                .size(12)
                .color(tokens.text_muted)
                .width(Length::Fixed(width))
                .align_x(alignment::Horizontal::Right)
        };
        body = body.push(
            row![
                ui_text(tr("Processo"), tokens)
                    .size(12)
                    .color(tokens.text_muted)
                    .width(Length::Fill),
                head("PID", 64.0),
                head("CPU", 58.0),
                head(tr("Memória"), 78.0),
                head(tr("Tempo"), 64.0),
                container(horizontal_space()).width(Length::Fixed(112.0)),
            ]
            .spacing(8)
            .padding([0, 8]),
        );

        let now = std::time::Instant::now();
        let mut list = column![].spacing(0);
        match &self.processes.snapshot {
            None => {
                list = list.push(
                    ui_text(tr("Coletando..."), tokens)
                        .size(13)
                        .color(tokens.text_muted),
                );
            }
            Some(snapshot) => {
                let mut shown = 0usize;
                for group in &snapshot.groups {
                    let rows =
                        process_panel::view_rows(group, self.processes.sort, &self.processes.query);
                    if rows.is_empty() {
                        continue;
                    }
                    shown += rows.len();
                    list = list.push(
                        container(
                            ui_text(group.title.clone(), tokens)
                                .size(12)
                                .font(tokens.font_medium())
                                .color(tokens.text_muted),
                        )
                        .padding(Padding {
                            top: 12.0,
                            right: 8.0,
                            bottom: 4.0,
                            left: 8.0,
                        }),
                    );
                    for r in rows {
                        let stage = self.processes.stages.get(&r.pid).copied();
                        let label = process_panel::end_label(stage, now);
                        let danger = label == "Kill" || label == tr("Confirmar kill");
                        let action_color = if danger {
                            tokens.danger
                        } else {
                            tokens.text_muted
                        };
                        let indent = Length::Fixed(14.0 * r.depth as f32);
                        let line = row![
                            row![
                                container(horizontal_space()).width(indent),
                                text(r.name.clone())
                                    .font(tokens.font_regular())
                                    .size(13)
                                    .color(tokens.text_primary),
                            ]
                            .width(Length::Fill),
                            num(r.pid.to_string(), 64.0),
                            num(process_panel::fmt_cpu(r.cpu), 58.0),
                            num(process_panel::fmt_mem(r.rss), 78.0),
                            num(process_panel::fmt_duration(r.run_secs), 64.0),
                            button(
                                ui_text(label, tokens)
                                    .size(12)
                                    .color(action_color)
                                    .width(Length::Fill)
                                    .align_x(alignment::Horizontal::Right),
                            )
                            .padding([3, 8])
                            .width(Length::Fixed(112.0))
                            .style(theme::icon_ghost_button)
                            .on_press(Message::ProcessesEnd(group.session, r.pid)),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center)
                        .padding([4, 8]);
                        list = list.push(line);
                        list = list.push(horizontal_rule(1).style(theme::hairline_rule));
                    }
                }
                if shown == 0 {
                    list = list.push(
                        ui_text(tr("Nenhum processo encontrado"), tokens)
                            .size(13)
                            .color(tokens.text_muted),
                    );
                }
            }
        }
        body = body.push(scrollable(list).height(Length::Shrink));

        container(body)
            .padding(16)
            .width(Length::Fixed(720.0))
            .max_height(620.0)
            .style(theme::palette_card)
            .into()
    }

    /// Roda um comando `!` do compositor no diretorio da sessao, fora da thread da interface.
    fn run_composer_local(
        &mut self,
        session_id: SessionId,
        id: u64,
        command: String,
    ) -> Task<Message> {
        let cwd = self
            .session_ref(session_id)
            .map(|s| s.cwd.clone())
            .filter(|p| p.is_dir())
            .or_else(|| self.active_workspace_root())
            .unwrap_or_else(std::env::temp_dir);
        Task::perform(
            git_panel::run_blocking(move || {
                crate::bang_command::run_local_command(
                    &cwd,
                    &command,
                    crate::bang_command::LOCAL_COMMAND_TIMEOUT,
                )
            }),
            move |result| Message::ComposerLocalFinished(session_id, id, result),
        )
    }

    /// Cartoes dos comandos `!` da sessao, acima do compositor.
    fn view_composer_local_runs(&self, session: SessionId) -> Option<Element<'_, Message>> {
        let runs = self.composer.local_runs(session);
        if runs.is_empty() {
            return None;
        }
        let tokens = self.active_tokens;
        let mono = self.appearance.font_for_style(false, false);
        let mut col = column![].spacing(6);
        for run in runs {
            let status_color = if run.running {
                tokens.accent
            } else if run.failed() {
                tokens.danger
            } else {
                tokens.text_muted
            };
            let mut header = row![
                icons::icon(Icon::Terminal, 12.0, tokens.text_muted),
                text(truncate_single_line(&run.command, 80))
                    .font(mono)
                    .size(13)
                    .color(tokens.text_primary)
                    .wrapping(Wrapping::None),
                text(run.status_label())
                    .size(12)
                    .font(tokens.font_regular())
                    .color(status_color)
                    .wrapping(Wrapping::None),
                horizontal_space(),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            if !run.running {
                header = header.push(
                    tooltip(
                        button(icons::icon(Icon::Copy, 12.0, tokens.text_muted))
                            .padding(3)
                            .style(theme::icon_ghost_button)
                            .on_press(Message::ComposerLocalCopy(session, run.id)),
                        container(ui_text(tr("Copiar saída"), tokens).size(11)).padding([4, 8]),
                        tooltip::Position::Top,
                    )
                    .style(theme::tooltip_box),
                );
            }
            header = header.push(
                tooltip(
                    button(icons::icon(Icon::Close, 12.0, tokens.text_muted))
                        .padding(3)
                        .style(theme::icon_ghost_button)
                        .on_press(Message::ComposerLocalRemove(session, run.id)),
                    container(ui_text(tr("Não enviar ao agente"), tokens).size(11)).padding([4, 8]),
                    tooltip::Position::Top,
                )
                .style(theme::tooltip_box),
            );
            let mut card = column![header].spacing(6);
            if !run.output.trim().is_empty() {
                card = card.push(
                    scrollable(
                        text(run.output.trim_end().to_string())
                            .font(mono)
                            .size(12)
                            .color(tokens.text_secondary),
                    )
                    .style(theme::subtle_scrollbar)
                    .height(Length::Shrink),
                );
            }
            col = col.push(
                container(card)
                    .padding([8, 12])
                    .width(Length::Fill)
                    .max_height(180.0)
                    .style(theme::composer_suggestions_card),
            );
        }
        Some(col.into())
    }

    fn view_composer(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let list_open = self.composer.list_open();
        let vim = self.config.composer_vim.then_some(self.composer.vim);
        let agent_session = self
            .composer
            .open_session()
            .filter(|id| self.is_agent_session(*id));
        let editor = text_editor(&self.composer.content)
            .placeholder(tr("Escreva o prompt..."))
            .font(self.appearance.font_for_style(false, false))
            .size(Pixels(self.appearance.font_size.max(12.0)))
            .padding(12)
            .height(168.0)
            .key_binding(move |press| composer_key_binding(press, list_open, vim))
            .on_action(Message::ComposerAction)
            .style(theme::composer_editor_style);
        let hint_text = match agent_session {
            Some(id) if !self.composer.local_runs(id).is_empty() => {
                tr("Ctrl Enter envia com a saída como contexto · !comando roda local · Esc fecha")
            }
            Some(_) => tr("Ctrl Enter envia · !comando roda local · Esc fecha"),
            None => tr("Ctrl Enter envia · Esc fecha"),
        };
        let hint_text = match vim.map(|v| v.mode) {
            Some(VimMode::Normal) => {
                tr("NORMAL · i insere · p cola · Ctrl Enter envia · Esc fecha")
            }
            Some(VimMode::Insert) => tr("INSERIR · Ctrl Enter envia · Esc vai para o modo normal"),
            None => hint_text,
        };
        let hint = ui_text(hint_text, tokens).size(12).color(tokens.text_muted);
        let card = container(
            column![
                editor,
                container(hint).padding(Padding {
                    top: 0.0,
                    right: 14.0,
                    bottom: 10.0,
                    left: 14.0,
                })
            ]
            .spacing(0),
        )
        .width(Length::Fill)
        .style(theme::composer_card);
        let mut stack_col = column![].spacing(8);
        if let Some(runs) = agent_session.and_then(|id| self.view_composer_local_runs(id)) {
            stack_col = stack_col.push(runs);
        }
        if list_open {
            stack_col = stack_col.push(self.view_composer_suggestions());
        }
        stack_col = stack_col.push(card);
        container(stack_col)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(alignment::Vertical::Bottom)
            .padding([16, 20])
            .into()
    }

    /// Lista discreta de arquivos para o `@` em edicao (ate 6, linha ativa em `sel`).
    fn view_composer_suggestions(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let font = self.appearance.font_for_style(false, false);
        let active = self.composer.active_suggestion();
        let rows = self
            .composer
            .suggestions()
            .iter()
            .enumerate()
            .map(|(i, path)| {
                button(
                    text(path.as_str())
                        .font(font)
                        .size(13)
                        .color(tokens.text_primary),
                )
                .padding([5, 10])
                .width(Length::Fill)
                .style(theme::palette_row_button(i == active))
                .on_press(Message::ComposerSuggestionPick(i))
                .into()
            })
            .collect::<Vec<Element<'_, Message>>>();
        container(column(rows).spacing(1))
            .padding(4)
            .width(Length::Fill)
            .style(theme::composer_suggestions_card)
            .into()
    }

    fn view_file_editor(&self, file_id: FileId) -> Element<'_, Message> {
        if let Some(viewer) = self.image_viewers.get(&file_id) {
            return viewer
                .view(self.active_tokens)
                .map(move |msg| Message::ImageView(file_id, msg));
        }
        if let Some(viewer) = self.pdf_viewers.get(&file_id) {
            return viewer
                .view(self.active_tokens, self.panel_widths().main_pane)
                .map(move |msg| Message::Pdf(file_id, msg));
        }
        let Some(doc) = self.editors.get(&file_id) else {
            return self.view_empty_state();
        };
        if let Some(preview) = self.previews.get(&file_id) {
            let mono = self.appearance.font_for_style(false, false);
            return container(
                preview
                    .view(self.active_tokens, mono)
                    .map(move |msg| Message::EditorPreview(file_id, msg)),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
        }

        let tokens = self.active_tokens;
        let font = self.appearance.font_for_style(false, false);
        let font_size = self.appearance.font_size;
        let line_height_px = self.editor_line_height();
        let padding_top = EDITOR_PADDING_TOP;
        let padding_bottom = 24.0;
        let (cursor_line, _) = doc.cursor_position();

        let gutter = LineNumberGutter {
            line_count: doc.line_count(),
            cursor_line,
            highlight_line: doc.highlight_line,
            match_lines: doc.match_lines(),
            font,
            font_size,
            line_height: line_height_px,
            padding_top,
            padding_bottom,
            tokens,
        }
        .into_element();

        let syntax_theme = syntax_theme_for_tokens(&tokens);
        let markdown = crate::markdown_paste::is_markdown_path(&doc.path);
        let editor_widget = text_editor(&doc.content)
            .placeholder(tr("Arquivo vazio..."))
            .font(font)
            .size(Pixels(font_size))
            .line_height(LineHeight::Absolute(Pixels(line_height_px)))
            .padding(Padding {
                top: padding_top,
                right: 16.0,
                bottom: padding_bottom,
                left: 12.0,
            })
            .wrapping(Wrapping::None)
            .height(Length::Fixed(editor_content_height(
                doc.line_count(),
                line_height_px,
                padding_top,
                padding_bottom,
            )))
            .highlight(&doc.syntax_token, syntax_theme)
            .on_action(move |action| Message::EditorAction(file_id, action))
            .key_binding({
                let find_open = doc.find_open;
                move |press| editor_key_binding(press, find_open, markdown.then_some(file_id))
            })
            .style(theme::code_editor_transparent_style);

        let band = crate::editor::CurrentLineBand {
            cursor_line,
            highlight_line: doc.highlight_line,
            line_height: line_height_px,
            padding_top,
            height: editor_content_height(
                doc.line_count(),
                line_height_px,
                padding_top,
                padding_bottom,
            ),
            tokens,
        }
        .into_element();

        let diag_line_at = |i: usize| doc.content.line(i).map(|l| l.to_string());
        let diags = self
            .lsp_diags
            .get(&file_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let spans = crate::diagnostics::diagnostic_spans(diags, &diag_line_at);
        let editor_layers: Element<'_, Message> = if spans.is_empty() {
            stack![band, editor_widget].into()
        } else {
            let overlay = crate::diagnostics::DiagnosticsOverlay {
                spans,
                font_size,
                line_height: line_height_px,
                padding_top,
                height: editor_content_height(
                    doc.line_count(),
                    line_height_px,
                    padding_top,
                    padding_bottom,
                ),
                tokens,
            }
            .into_element();
            stack![band, editor_widget, overlay].into()
        };

        let editor_scroll = scrollable(
            row![gutter, editor_layers]
                .width(Length::Fill)
                .align_y(Alignment::Start),
        )
        .id(doc.scroll_id.clone())
        .on_scroll(move |viewport| Message::EditorScrolled(file_id, viewport))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::subtle_scrollbar);

        let mut col = column![].width(Length::Fill).height(Length::Fill);

        if doc.find_open {
            let count_text = if doc.find_query.is_empty() {
                tr("Digite para buscar").to_string()
            } else if doc.find_matches.is_empty() {
                tr("0 resultados").to_string()
            } else {
                let current = doc.find_current.map(|i| i + 1).unwrap_or(1);
                format!("{current} / {}", doc.find_matches.len())
            };

            let case_btn = button(text("Aa").size(11).font(FONT_REGULAR).color(
                if doc.find_case_sensitive {
                    tokens.accent
                } else {
                    tokens.text_secondary
                },
            ))
            .padding([5, 8])
            .style(theme::nav_item_button(doc.find_case_sensitive))
            .on_press(Message::EditorFindToggleCase);

            let replace_toggle = button(icons::icon(
                if doc.replace_open {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                12.0,
                tokens.text_secondary,
            ))
            .padding([5, 4])
            .style(theme::icon_ghost_button)
            .on_press(Message::EditorToggleReplace);

            let find_row = row![
                replace_toggle,
                icons::icon(Icon::Search, 14.0, tokens.accent),
                text_input(tr("Buscar no arquivo..."), &doc.find_query)
                    .id(doc.find_input_id.clone())
                    .on_input(Message::EditorFindQueryChanged)
                    .on_submit(Message::EditorFindSubmit)
                    .font(tokens.font_regular())
                    .padding([6, 10])
                    .size(13)
                    .width(Length::Fixed(280.0))
                    .style(theme::command_input_style),
                case_btn,
                container(ui_text(count_text, tokens).size(11).color(
                    if !doc.find_query.is_empty() && doc.find_matches.is_empty() {
                        tokens.warning
                    } else {
                        tokens.text_secondary
                    }
                ),)
                .padding([3, 8])
                .style(theme::shortcut_badge),
                button(icons::icon(Icon::ChevronUp, 13.0, tokens.text_secondary))
                    .padding([5, 7])
                    .style(theme::secondary_button)
                    .on_press(Message::EditorFindPrev),
                button(icons::icon(Icon::ChevronDown, 13.0, tokens.text_secondary))
                    .padding([5, 7])
                    .style(theme::secondary_button)
                    .on_press(Message::EditorFindNext),
                horizontal_space(),
                ui_text(
                    tr("Enter: Próximo · Shift+Enter: Anterior · Esc: Fechar"),
                    tokens
                )
                .size(11)
                .color(tokens.text_muted),
                button(icons::icon(Icon::Close, 12.0, tokens.text_muted))
                    .padding([5, 6])
                    .style(theme::icon_ghost_button)
                    .on_press(Message::EditorCloseFind),
            ]
            .spacing(8)
            .align_y(Alignment::Center);

            let mut find_rows = column![find_row].spacing(6);
            if doc.replace_open {
                let has_matches = !doc.find_matches.is_empty();
                let small = |label: String| text(label).size(12).font(tokens.font_regular());
                let replace_all_label = if has_matches {
                    trf(
                        "Substituir tudo ({count})",
                        &[("count", &doc.find_matches.len())],
                    )
                } else {
                    tr("Substituir tudo").to_string()
                };
                find_rows = find_rows.push(
                    row![
                        // Alinha o campo com o de busca (seta + lupa).
                        horizontal_space().width(Length::Fixed(42.0)),
                        text_input(tr("Substituir por..."), &doc.replace_text)
                            .id(doc.replace_input_id.clone())
                            .on_input(Message::EditorReplaceChanged)
                            .on_submit(Message::EditorReplaceOne)
                            .font(tokens.font_regular())
                            .padding([6, 10])
                            .size(13)
                            .width(Length::Fixed(280.0))
                            .style(theme::command_input_style),
                        button(small(tr("Substituir").to_string()))
                            .padding([5, 10])
                            .style(theme::secondary_button)
                            .on_press_maybe(has_matches.then_some(Message::EditorReplaceOne)),
                        button(small(replace_all_label))
                            .padding([5, 10])
                            .style(theme::secondary_button)
                            .on_press_maybe(has_matches.then_some(Message::EditorReplaceAll)),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );
            }

            let find_bar = container(find_rows)
                .padding([6, 12])
                .width(Length::Fill)
                .style(theme::editor_find_bar);

            col = col.push(
                column![find_bar, horizontal_rule(1).style(theme::subtle_rule)].width(Length::Fill),
            );
        } else {
            // Keep the widget tree shape stable so the editor scroll position (and its
            // scrollable state) survive opening/closing the find bar.
            col = col.push(Space::new(Length::Fill, Length::Fixed(0.0)));
        }

        col = col.push(
            container(editor_scroll)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(theme::editor_root_container),
        );

        if self.lsp_list_open && !diags.is_empty() {
            let items = crate::diagnostics::problem_items(diags, &diag_line_at);
            if !items.is_empty() {
                let mut list = column![].spacing(2);
                for item in items {
                    let (icon_kind, icon_color) = match item.severity {
                        LspSeverity::Error => (Icon::Close, tokens.danger),
                        LspSeverity::Warning => (Icon::Alert, tokens.warning),
                        _ => (Icon::Alert, tokens.text_muted),
                    };
                    let row_content = row![
                        icons::icon(icon_kind, 12.0, icon_color),
                        text(item.message)
                            .size(12)
                            .font(tokens.font_regular())
                            .color(tokens.text_primary)
                            .wrapping(Wrapping::None),
                        horizontal_space(),
                        text(format!("Ln {}", item.line + 1))
                            .size(12)
                            .font(FONT_REGULAR)
                            .color(tokens.text_muted)
                            .wrapping(Wrapping::None),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center);
                    list = list.push(
                        button(row_content)
                            .width(Length::Fill)
                            .padding([5, 8])
                            .style(theme::nav_item_button(false))
                            .on_press(Message::LspJump(file_id, item.line, item.col)),
                    );
                }
                let popup = container(scrollable(list).style(theme::subtle_scrollbar))
                    .width(Length::Fixed(440.0))
                    .max_height(260.0)
                    .padding(6)
                    .style(theme::tooltip_box);
                let layer = container(popup)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::End)
                    .padding(Padding {
                        top: 6.0,
                        right: 16.0,
                        bottom: 0.0,
                        left: 0.0,
                    });
                return stack![col, layer].into();
            }
        }

        col.into()
    }

    fn view_file_finder(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let entries = self.file_finder.filtered_entries();
        let selected = self.file_finder.selected_index();
        let ws_name = self
            .active_workspace()
            .map(|w| w.name.as_str())
            .unwrap_or("Local");

        let search_row = row![
            icons::icon(Icon::File, 15.0, tokens.accent),
            text_input(
                tr("Abrir arquivo do workspace (ex: app.rs ou src/main.rs:42)..."),
                self.file_finder.query()
            )
            .id(self.file_finder.input_id())
            .on_input(Message::QuickOpenQueryChanged)
            .on_submit(Message::QuickOpenConfirm)
            .font(tokens.font_regular())
            .padding([9, 12])
            .size(14)
            .style(theme::command_input_style),
            button(
                row![
                    icons::icon(Icon::Folder, 13.0, tokens.text_secondary),
                    ui_text(tr("Disco..."), tokens).size(11),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([6, 9])
            .style(theme::secondary_button)
            .on_press(Message::OpenFileDialog),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let mut list = column![].spacing(4);
        if self.file_finder.is_loading() && entries.is_empty() {
            list = list.push(
                container(
                    ui_text(
                        trf(
                            "Indexando arquivos de {ws_name}...",
                            &[("ws_name", &ws_name)],
                        ),
                        tokens,
                    )
                    .size(12)
                    .color(tokens.text_muted),
                )
                .padding([22, 16])
                .width(Length::Fill)
                .center_x(Length::Fill),
            );
        } else if entries.is_empty() {
            list = list.push(
                container(
                    column![
                        icons::icon(Icon::File, 18.0, tokens.text_muted),
                        text(tr("Nenhum arquivo encontrado"))
                            .size(13)
                            .font(tokens.font_medium())
                            .color(tokens.text_secondary),
                        ui_text(
                            tr("Arquivos ignorados pelo .gitignore são omitidos. Use Ctrl+O para abrir do disco."),
                            tokens,
                        )
                        .size(11)
                        .color(tokens.text_muted),
                    ]
                    .spacing(5)
                    .align_x(Alignment::Center),
                )
                .padding([22, 16])
                .width(Length::Fill)
                .center_x(Length::Fill),
            );
        } else {
            let (_, target_line) = crate::editor::split_query_line_suffix(self.file_finder.query());
            for (idx, entry) in entries.iter().enumerate() {
                let is_selected = idx == selected;
                let dir_part = entry
                    .rel_path
                    .rsplit_once('/')
                    .map(|(d, _)| d)
                    .unwrap_or("");

                let mut item_row = row![
                    icons::icon(
                        Icon::File,
                        13.0,
                        if is_selected {
                            tokens.accent
                        } else {
                            tokens.text_muted
                        },
                    ),
                    text(&entry.file_name)
                        .size(13)
                        .font(if is_selected {
                            tokens.font_medium()
                        } else {
                            tokens.font_regular()
                        })
                        .color(tokens.text_primary),
                ]
                .spacing(8)
                .align_y(Alignment::Center);

                if !dir_part.is_empty() {
                    item_row = item_row.push(
                        text(dir_part)
                            .size(11)
                            .font(FONT_REGULAR)
                            .color(tokens.text_muted),
                    );
                }

                item_row = item_row.push(horizontal_space());

                if let Some(ln) = target_line {
                    item_row = item_row.push(
                        container(
                            text(format!(":{ln}"))
                                .size(10)
                                .font(FONT_REGULAR)
                                .color(tokens.accent),
                        )
                        .padding([2, 6])
                        .style(theme::shortcut_badge),
                    );
                }

                let btn = button(item_row)
                    .width(Length::Fill)
                    .padding([8, 10])
                    .style(theme::palette_item_button(is_selected))
                    .on_press(Message::OpenFilePath {
                        path: entry.abs_path.clone(),
                        line: target_line,
                        col: None,
                    });

                list = list.push(btn);
            }
        }

        let footer = row![
            ui_text(tr("Setas: Navegar"), tokens)
                .size(11)
                .color(tokens.text_muted),
            ui_text(tr("Enter: Abrir"), tokens)
                .size(11)
                .color(tokens.text_muted),
            ui_text(tr("Esc: Fechar"), tokens)
                .size(11)
                .color(tokens.text_muted),
            horizontal_space(),
            ui_text(
                trf(
                    "{shown} / {total} arquivos",
                    &[
                        ("shown", &entries.len()),
                        ("total", &self.file_finder.total_files()),
                    ],
                ),
                tokens,
            )
            .size(11)
            .color(tokens.text_muted),
        ]
        .spacing(14)
        .align_y(Alignment::Center);

        let card = container(
            column![
                search_row,
                horizontal_rule(1).style(theme::subtle_rule),
                scrollable(list)
                    .height(Length::Shrink)
                    .width(Length::Fill)
                    .style(theme::subtle_scrollbar),
                horizontal_rule(1).style(theme::subtle_rule),
                footer,
            ]
            .spacing(10),
        )
        .padding(14)
        .width(Length::Fixed(600.0))
        .max_height(460.0)
        .style(theme::palette_card);

        mouse_area(card).on_press(Message::Noop).into()
    }

    fn view_link_confirm_modal(&self, pending: &PendingLinkOpen) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let header = row![
            icons::icon(Icon::Alert, 16.0, tokens.warning),
            text(tr("Abrir link suspeito?"))
                .size(15)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let actions = row![
            button(ui_text(tr("Cancelar"), tokens).size(12))
                .padding([7, 12])
                .style(theme::secondary_button)
                .on_press(Message::LinkOpenCancel),
            horizontal_space(),
            button(
                text(tr("Abrir mesmo assim"))
                    .size(12)
                    .font(tokens.font_medium())
            )
            .padding([7, 14])
            .style(theme::primary_button)
            .on_press(Message::LinkOpenConfirm),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let card = container(
            column![
                header,
                ui_text(pending.suspicious.reason(), tokens)
                    .size(13)
                    .color(tokens.text_secondary),
                text(pending.url.clone())
                    .size(12)
                    .font(self.appearance.font_for_style(false, false))
                    .color(tokens.text_primary),
                horizontal_rule(1).style(theme::subtle_rule),
                actions,
            ]
            .spacing(14),
        )
        .padding(18)
        .width(Length::Fixed(460.0))
        .style(theme::palette_card);

        mouse_area(card).on_press(Message::Noop).into()
    }

    fn view_dirty_close_modal(&self, action: &DirtyCloseAction) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let (title, body_text) = match action {
            DirtyCloseAction::CloseTab { file_id, .. } => {
                let name = self
                    .editors
                    .get(file_id)
                    .map(EditorDocument::file_name)
                    .unwrap_or_else(|| tr("arquivo").to_string());
                (
                    tr("Alterações não salvas"),
                    trf(
                        "O arquivo \"{name}\" possui alterações não salvas. Deseja salvar antes de fechar a aba?",
                        &[("name", &name)],
                    ),
                )
            }
            DirtyCloseAction::CloseWindow { dirty_files, .. } => {
                let names: Vec<String> = dirty_files
                    .iter()
                    .filter_map(|id| self.editors.get(id).map(EditorDocument::file_name))
                    .take(4)
                    .collect();
                let list = if names.is_empty() {
                    trf("{count} arquivo(s)", &[("count", &dirty_files.len())])
                } else {
                    names.join(", ")
                };
                (
                    tr("Salvar antes de sair?"),
                    trf(
                        "Existem alterações não salvas em: {list}. Deseja salvar tudo antes de encerrar o Orbit?",
                        &[("list", &list)],
                    ),
                )
            }
        };

        let header = row![
            icons::icon(Icon::Alert, 16.0, tokens.warning),
            text(title)
                .size(15)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let actions = row![
            button(ui_text(tr("Cancelar"), tokens).size(12))
                .padding([7, 12])
                .style(theme::secondary_button)
                .on_press(Message::DirtyCloseCancel),
            horizontal_space(),
            button(text(tr("Descartar")).size(12).font(tokens.font_medium()),)
                .padding([7, 12])
                .style(theme::danger_button)
                .on_press(Message::DirtyCloseDiscardAndProceed),
            button(
                row![
                    icons::icon(Icon::Save, 12.0, tokens.on_accent),
                    text(tr("Salvar e fechar"))
                        .size(12)
                        .font(tokens.font_medium()),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([7, 14])
            .style(theme::primary_button)
            .on_press(Message::DirtyCloseSaveAndProceed),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let card = container(
            column![
                header,
                ui_text(body_text, tokens)
                    .size(13)
                    .color(tokens.text_secondary),
                horizontal_rule(1).style(theme::subtle_rule),
                actions,
            ]
            .spacing(14),
        )
        .padding(18)
        .width(Length::Fixed(460.0))
        .style(theme::palette_card);

        mouse_area(card).on_press(Message::Noop).into()
    }

    fn view_empty_state(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;

        let logo = icons::orbit_logo(36.0, tokens.text_primary);
        let greeting = text("Orbit")
            .size(28)
            .font(tokens.font_semibold())
            .color(tokens.text_primary);
        let subtitle = ui_text(tr("Abra um projeto ou comece direto no terminal."), tokens)
            .size(15)
            .color(tokens.text_secondary);

        let group_label = |label: &'static str| {
            text(label)
                .size(12)
                .font(tokens.font_medium())
                .color(tokens.text_muted)
        };

        let welcome_row = |icon: Icon,
                           label: &'static str,
                           shortcut: Option<&'static str>,
                           focused: bool,
                           message: Message| {
            let mut row = row![
                icons::icon(icon, 16.0, tokens.text_secondary),
                text(label)
                    .size(13)
                    .font(tokens.font_regular())
                    .color(tokens.text_primary),
                horizontal_space(),
            ]
            .spacing(10)
            .align_y(Alignment::Center);
            if let Some(shortcut) = shortcut {
                row = row.push(
                    text(shortcut)
                        .size(12)
                        .font(FONT_REGULAR)
                        .color(tokens.text_muted),
                );
            }
            button(row)
                .width(Length::Fill)
                .height(Length::Fixed(40.0))
                .padding([0, 10])
                .style(theme::welcome_row_button(focused))
                .on_press(message)
        };

        let start_rows = [
            (
                Icon::FolderOpen,
                tr("Abrir pasta"),
                None,
                Message::BrowseNewWorkspaceFolder(true),
            ),
            (
                Icon::Terminal,
                tr("Novo terminal"),
                Some("Ctrl T"),
                Message::NewTab,
            ),
            (
                Icon::Agent,
                tr("Nova tarefa com agente"),
                Some("Ctrl Shift A"),
                Message::OpenAgentPicker,
            ),
        ];

        let mut start_section = column![group_label(tr("Começar"))].spacing(2);
        for (index, (icon, label, shortcut, message)) in start_rows.into_iter().enumerate() {
            start_section = start_section.push(welcome_row(
                icon,
                label,
                shortcut,
                self.welcome_focus == index,
                message,
            ));
        }

        let mut recent_workspaces: Vec<_> = self.workspaces.iter().collect();
        recent_workspaces
            .sort_by_key(|w| std::cmp::Reverse(w.last_opened_at.unwrap_or(w.created_at)));

        let mut recent_section = column![group_label(tr("Recentes"))].spacing(2);
        for workspace in recent_workspaces.into_iter().take(5) {
            let path = display_workspace_path(&workspace.cwd);
            let age = workspace
                .last_opened_at
                .map(relative_age_label)
                .unwrap_or_default();
            let row = row![
                icons::icon(Icon::Folder, 16.0, tokens.text_muted),
                text(workspace.name.clone())
                    .size(13)
                    .font(tokens.font_regular())
                    .color(tokens.text_primary),
                text(path)
                    .size(13)
                    .font(FONT_REGULAR)
                    .color(tokens.text_muted),
                horizontal_space(),
                text(age)
                    .size(12)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            recent_section = recent_section.push(
                button(row)
                    .width(Length::Fill)
                    .height(Length::Fixed(40.0))
                    .padding([0, 10])
                    .style(theme::welcome_row_button(false))
                    .on_press(Message::SelectWorkspace(workspace.id)),
            );
        }

        let footer = row![
            row![
                text("Ctrl K")
                    .size(12)
                    .font(FONT_REGULAR)
                    .color(tokens.text_secondary),
                ui_text(tr("comandos"), tokens)
                    .size(12)
                    .color(tokens.text_muted),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            row![
                text("Ctrl ,")
                    .size(12)
                    .font(FONT_REGULAR)
                    .color(tokens.text_secondary),
                ui_text(tr("configurações"), tokens)
                    .size(12)
                    .color(tokens.text_muted),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(20)
        .align_y(Alignment::Center);

        let top_pad = |value: f32| iced::Padding {
            top: value,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        };

        let body = column![
            logo,
            container(column![greeting, subtitle].spacing(6).width(Length::Fill))
                .padding(top_pad(24.0)),
            container(start_section).padding(top_pad(20.0)),
            container(recent_section).padding(top_pad(24.0)),
            container(footer).padding(top_pad(28.0)),
        ]
        .spacing(0)
        .width(Length::Fill);

        container(container(body).width(Length::Fixed(520.0)))
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .padding(32)
            .style(theme::editor_root_container)
            .into()
    }

    fn view_command_palette(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let items = self.palette.filtered_commands();
        let selected = self.palette.selected_index();
        let query = self.palette.query().trim().to_string();
        let file_target = self.palette.file_action_target();

        let search_row = container(
            row![
                icons::icon(Icon::Search, 16.0, tokens.text_muted),
                text_input(
                    if file_target.is_some() {
                        tr("Buscar ação...")
                    } else {
                        tr("Buscar ou executar...")
                    },
                    self.palette.query()
                )
                .id(self.palette.input_id())
                .on_input(Message::PaletteQueryChanged)
                .on_submit(Message::PaletteExecuteSelected)
                .font(tokens.font_regular())
                .padding(0)
                .size(15)
                .style(theme::palette_search_input),
                ui_text("Esc", tokens).size(12).color(tokens.text_muted),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .height(Length::Fixed(56.0))
        .padding([0, 18])
        .align_y(Alignment::Center);

        let mut list = column![].spacing(2);
        if items.is_empty() {
            list = list.push(
                container(
                    ui_text(tr("Nenhum comando encontrado"), tokens)
                        .size(13)
                        .color(tokens.text_secondary),
                )
                .padding([22, 16])
                .width(Length::Fill)
                .center_x(Length::Fill),
            );
        } else {
            let browsing = self.palette.browsing();
            let mut current_group = None;
            for (idx, desc) in items.iter().enumerate() {
                let group = if browsing {
                    BrowseSection::of(&desc.category).label()
                } else {
                    PaletteGroup::of(&desc.category).label()
                };
                if current_group != Some(group) {
                    let top = if current_group.is_none() { 4.0 } else { 12.0 };
                    list = list.push(
                        container(ui_text(tr(group), tokens).size(12).color(tokens.text_muted))
                            .padding(Padding {
                                top,
                                right: 10.0,
                                bottom: 4.0,
                                left: 10.0,
                            }),
                    );
                    current_group = Some(group);
                }
                let is_selected = idx == selected;
                let (before, hit, after) = split_match(&desc.title, &query);
                let mut title_row = row![].align_y(Alignment::Center);
                if !before.is_empty() {
                    title_row = title_row.push(
                        text(before)
                            .size(13)
                            .font(tokens.font_regular())
                            .color(tokens.text_primary),
                    );
                }
                if !hit.is_empty() {
                    title_row = title_row.push(
                        text(hit)
                            .size(13)
                            .font(tokens.font_semibold())
                            .color(tokens.accent),
                    );
                }
                if !after.is_empty() {
                    title_row = title_row.push(
                        text(after)
                            .size(13)
                            .font(tokens.font_regular())
                            .color(tokens.text_primary),
                    );
                }

                let mut item_row = row![
                    icons::icon(
                        command_icon(&desc.command).unwrap_or_else(|| palette_icon(&desc.category)),
                        15.0,
                        if is_selected {
                            tokens.accent
                        } else {
                            tokens.text_muted
                        },
                    ),
                    title_row,
                ]
                .spacing(12)
                .align_y(Alignment::Center);

                if let Command::SelectTheme(ref theme_id) = desc.command {
                    if let Some(theme_entry) = self.theme_catalog.find(theme_id) {
                        let swatches = row![
                            theme_swatch_dot(theme_entry.bg_root, theme_entry.border_subtle),
                            theme_swatch_dot(theme_entry.bg_surface, theme_entry.border_subtle),
                            theme_swatch_dot(theme_entry.accent, theme_entry.accent),
                        ]
                        .spacing(3)
                        .align_y(Alignment::Center);
                        item_row = item_row.push(swatches);
                        if self.config.theme.as_str() == theme_entry.id {
                            item_row = item_row
                                .push(ui_text(tr("Ativo"), tokens).size(12).color(tokens.accent));
                        }
                    }
                }

                item_row = item_row.push(horizontal_space());
                if let (true, Command::RunProjectTask { command, .. }) =
                    (is_selected, &desc.command)
                {
                    item_row = item_row.push(
                        text(command.clone())
                            .size(12)
                            .font(iced::Font::with_name("JetBrains Mono"))
                            .color(tokens.text_muted),
                    );
                }
                if let Some(ref shortcut) = desc.shortcut {
                    item_row = item_row.push(shortcut_keys(shortcut, tokens));
                }

                let btn = button(
                    container(item_row)
                        .height(Length::Fill)
                        .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .height(Length::Fixed(40.0))
                .padding([0, 10])
                .style(theme::palette_row_button(is_selected))
                .on_press(Message::ExecuteCommand(desc.command.clone()));

                let item_elem: Element<'_, Message> =
                    if let Command::SelectTheme(ref theme_id) = desc.command {
                        mouse_area(btn)
                            .on_enter(Message::PreviewThemeEnter(theme_id.clone()))
                            .on_exit(Message::PreviewThemeExit(theme_id.clone()))
                            .into()
                    } else {
                        btn.into()
                    };

                list = list.push(item_elem);
            }
        }

        if let Some(target) = file_target {
            list = column![container(
                row![
                    icons::icon(Icon::File, 13.0, tokens.text_muted),
                    ui_text(target.relative.clone(), tokens)
                        .size(12)
                        .color(tokens.text_secondary),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([4, 10])]
            .push(list)
            .spacing(2);
        }

        let footer = container(
            ui_text(
                if file_target.is_some() {
                    tr("↑↓ navegar  ·  ↵ executar  ·  Shift+Tab ou Esc voltar à busca")
                } else if matches!(
                    self.palette.selected_command(),
                    Some(Command::OpenWorkspaceFile { .. })
                ) {
                    tr("↑↓ navegar  ·  ↵ abrir  ·  Tab ações do arquivo")
                } else {
                    tr("↑↓ navegar  ·  ↵ executar  ·  > comandos  ·  @ arquivos  ·  ? agente")
                },
                tokens,
            )
            .size(12)
            .color(tokens.text_muted),
        )
        .padding([10, 18]);

        let card = container(column![
            self.view_palette_context_line(),
            search_row,
            horizontal_rule(1).style(theme::subtle_rule),
            container(
                scrollable(container(list).padding([6, 8]))
                    .height(Length::Shrink)
                    .width(Length::Fill)
                    .style(theme::subtle_scrollbar)
            )
            .max_height(400.0),
            horizontal_rule(1).style(theme::subtle_rule),
            footer,
        ])
        .width(Length::Fixed(640.0))
        .style(theme::palette_card);

        // Absorb clicks on empty card padding so they don't hit the close backdrop behind it.
        mouse_area(card).on_press(Message::Noop).into()
    }

    /// Linha discreta acima da busca da paleta: projeto, branch e estado (agentes e arquivos
    /// não salvos), numa linha só.
    fn view_palette_context_line(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let ws = self.active_workspace();
        let ws_name = ws.map(|w| w.name.as_str()).unwrap_or("Local");
        let branch = ws
            .and_then(|w| self.workspace_git_branches.get(&w.id))
            .and_then(|b| b.as_deref());
        let (running, waiting) = self.status_bar_agent_counts();
        let unsaved = self.editors.values().filter(|d| d.is_dirty()).count();
        let (state, attention) = palette_context_state(running, waiting, unsaved);
        let muted = |label: String| {
            text(label)
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.text_muted)
                .wrapping(Wrapping::None)
        };
        let mut line = row![
            icons::icon(Icon::Folder, 12.0, tokens.text_muted),
            muted(truncate_single_line(ws_name, 32)),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        if let Some(branch) = branch {
            line = line
                .push(Space::with_width(6))
                .push(icons::icon(Icon::GitBranch, 12.0, tokens.text_muted))
                .push(muted(truncate_single_line(branch, 32)));
        }
        line = line.push(horizontal_space()).push(
            row![
                status_dot(
                    if attention {
                        tokens.warning
                    } else {
                        tokens.text_muted
                    },
                    6.0
                ),
                text(state)
                    .size(12)
                    .font(tokens.font_regular())
                    .color(if attention {
                        tokens.text_secondary
                    } else {
                        tokens.text_muted
                    })
                    .wrapping(Wrapping::None),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
        container(line).padding([8, 18]).into()
    }

    fn view_settings_modal(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let preview_font = self.appearance.font_for_style(false, false);

        let header = row![
            container(icons::icon(Icon::Settings, 16.0, tokens.accent))
                .padding(6)
                .style(theme::brand_badge),
            column![
                text(tr("Configurações"))
                    .size(18)
                    .font(tokens.font_semibold())
                    .color(tokens.text_primary),
                ui_text(
                    tr("Alterações aplicadas ao vivo e salvas em config.toml"),
                    tokens,
                )
                .size(11)
                .color(tokens.text_muted),
            ]
            .spacing(2),
            horizontal_space(),
            button(icons::icon(Icon::Close, 13.0, tokens.text_muted))
                .padding([6, 6])
                .style(theme::icon_ghost_button)
                .on_press(Message::CloseSettings),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        // Layout metrics: nav column + body column (max 660) inside the modal.
        let modal_w = (self.window_size.width - 48.0).clamp(360.0, 960.0);
        let nav_w = if modal_w < 640.0 { 150.0 } else { 220.0 };
        let body_w = (modal_w - 32.0 - nav_w - 1.0 - 38.0).min(settings_ui::BODY_MAX_WIDTH);
        let narrow = body_w < settings_ui::STACK_BELOW;
        let density = DensityMetrics::for_density(self.config.block_density);

        // Theme block: three thumbnails + other themes in a pick list, live hover preview,
        // inline color editor, import/export and TOML hot-reload.
        let is_draft_preview = self.theme_editor.has_live_draft();
        let compare_name = self
            .theme_compare
            .target()
            .and_then(|id| self.theme_catalog.find(id))
            .map(|t| t.name.clone());
        let theme_status_label = if let Some(name) = compare_name {
            trf("Comparando: {name}", &[("name", &name)])
        } else if is_draft_preview {
            trf(
                "Rascunho ao vivo: {name}",
                &[("name", &self.active_theme_name)],
            )
        } else if self.preview_theme_id.is_some() {
            trf(
                "Preview ao vivo: {name}",
                &[("name", &self.active_theme_name)],
            )
        } else if self.config.theme.is_system() {
            trf("Sistema: {name}", &[("name", &self.active_theme_name)])
        } else {
            trf("Ativo: {name}", &[("name", &self.active_theme_name)])
        };

        let editor_open = self.theme_editor.is_open();
        let import_open = self.theme_editor.io_panel() == ThemeIoPanel::Import;
        let export_open = self.theme_editor.io_panel() == ThemeIoPanel::Export;

        let themes = self.theme_catalog.themes();
        let thumb_ids: Vec<&str> = vec!["orbit-dark", "orbit-light"];
        let mut thumbs = row![].spacing(12);
        for id in &thumb_ids {
            if let Some(entry) = themes.iter().find(|t| t.id == *id) {
                thumbs = thumbs.push(self.view_theme_thumb(entry, tokens));
            }
        }
        thumbs = thumbs.push(self.view_system_theme_thumb(tokens));
        let other_themes: Vec<ThemeChoice> = themes
            .iter()
            .filter(|t| !thumb_ids.contains(&t.id.as_str()))
            .map(|t| ThemeChoice {
                id: t.id.clone(),
                name: t.name.clone(),
            })
            .collect();

        let mut theme_title_row = row![settings_ui::section_title(tr("Tema"), tokens)]
            .spacing(8)
            .align_y(Alignment::Center);
        theme_title_row = theme_title_row.push(horizontal_space());
        if let Some(previous) = self
            .theme_compare
            .previous()
            .and_then(|id| self.theme_catalog.find(id))
        {
            // Segurar mostra o tema anterior; soltar (ou sair do botao) volta ao ativo.
            let holding = self.theme_compare.is_comparing();
            // Botao sem on_press: o mouse_area recebe o pressionar e o soltar.
            let compare = mouse_area(
                button(
                    row![
                        icons::icon(
                            Icon::Refresh,
                            11.0,
                            if holding {
                                tokens.accent
                            } else {
                                tokens.text_muted
                            }
                        ),
                        ui_text(tr("Comparar"), tokens)
                            .size(12)
                            .wrapping(Wrapping::None),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([4, 8])
                .style(theme::settings_text_action(holding)),
            )
            .on_press(Message::ThemeCompareHold)
            .on_release(Message::ThemeCompareRelease)
            .on_exit(Message::ThemeCompareRelease)
            .interaction(iced::mouse::Interaction::Pointer);
            theme_title_row = theme_title_row.push(
                tooltip(
                    compare,
                    container(
                        ui_text(
                            trf(
                                "Segure para ver {name} (tema anterior)",
                                &[("name", &previous.name)],
                            ),
                            tokens,
                        )
                        .size(12),
                    )
                    .padding([4, 8])
                    .style(theme::tooltip_box),
                    tooltip::Position::Bottom,
                )
                .gap(4),
            );
        }
        if !other_themes.is_empty() {
            theme_title_row = theme_title_row.push(
                pick_list(other_themes, None::<ThemeChoice>, |choice| {
                    Message::SelectTheme(choice.id)
                })
                .placeholder(tr("Outros temas"))
                .text_size(12)
                .padding([4, 10])
                .font(tokens.font_regular())
                .style(theme::settings_pick_list)
                .menu_style(theme::settings_pick_menu),
            );
        }

        let theme_action = |label: &'static str, icon: Icon, active: bool, msg: Message| {
            button(
                row![
                    icons::icon(
                        icon,
                        11.0,
                        if active {
                            tokens.accent
                        } else {
                            tokens.text_muted
                        }
                    ),
                    ui_text(label, tokens).size(12).wrapping(Wrapping::None),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([4, 8])
            .style(theme::settings_text_action(active))
            .on_press(msg)
        };
        let theme_actions = row![
            theme_action(
                if editor_open {
                    tr("Fechar editor")
                } else {
                    tr("Personalizar")
                },
                Icon::Edit,
                editor_open,
                Message::ThemeEditor(ThemeEditorMessage::ToggleOpen),
            ),
            theme_action(
                tr("Recarregar"),
                Icon::Refresh,
                false,
                Message::ReloadThemesNow
            ),
            theme_action(
                tr("Importar..."),
                Icon::Import,
                import_open,
                Message::ThemeEditor(ThemeEditorMessage::ToggleImportPanel),
            ),
            theme_action(
                tr("Exportar..."),
                Icon::Export,
                export_open,
                Message::ThemeEditor(ThemeEditorMessage::ToggleExportPanel),
            ),
        ]
        .spacing(2);

        let theme_hint = ui_text(
            tr("Passe o cursor sobre um tema para pré-visualizar; segure Alt para comparar sem salvar. Edite arquivos .toml em themes/ para hot-reload."),
            tokens,
        )
        .size(11)
        .color(tokens.text_muted);

        let mut theme_extra = column![theme_actions, theme_hint].spacing(8);

        if let Some(io_panel) = self.theme_editor.view_io_panel(tokens) {
            theme_extra = theme_extra.push(io_panel.map(Message::ThemeEditor));
        }

        if let Some(first_err) = self.theme_catalog.errors().first() {
            let file_label = first_err
                .path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("tema.toml");
            let extra = self.theme_catalog.errors().len().saturating_sub(1);
            let msg = if extra > 0 {
                trf(
                    "Erro em {file} (+{extra} arquivo(s)): {message}",
                    &[
                        ("file", &file_label),
                        ("extra", &extra),
                        ("message", &truncate_single_line(&first_err.message, 80)),
                    ],
                )
            } else {
                trf(
                    "Erro em {file}: {message}",
                    &[
                        ("file", &file_label),
                        ("message", &truncate_single_line(&first_err.message, 90)),
                    ],
                )
            };
            theme_extra = theme_extra.push(
                container(
                    row![
                        icons::icon(Icon::Alert, 13.0, tokens.warning),
                        ui_text(msg, tokens).size(11).color(tokens.warning),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([6, 8])
                .width(Length::Fill)
                .style(theme::status_badge(tokens.warning)),
            );
        }

        if self.theme_editor.is_open() {
            theme_extra = theme_extra
                .push(settings_ui::hairline())
                .push(self.theme_editor.view(tokens).map(Message::ThemeEditor));
        }

        let theme_block = settings_ui::card(
            column![
                theme_title_row,
                settings_ui::hairline(),
                settings_ui::settings_row(
                    tr("Tema"),
                    theme_status_label,
                    thumbs.into(),
                    narrow,
                    density,
                    tokens,
                ),
                container(theme_extra).padding([0, 0]),
            ]
            .spacing(0),
        );

        // Accent color (DESIGN-MINIMAL 2.3): six presets, selected with a double ring.
        let active_accent = self
            .config
            .accent
            .as_deref()
            .and_then(orbit_core::accent_preset)
            .map(|preset| preset.id);
        let mut accent_row = row![].spacing(6).align_y(Alignment::Center);
        for preset in orbit_core::ACCENT_PRESETS.iter() {
            let color = theme::hex_to_color(preset.for_appearance(tokens.is_light));
            let selected = active_accent == Some(preset.id);
            let swatch = container(
                container(Space::new(Length::Fixed(22.0), Length::Fixed(22.0)))
                    .style(theme::accent_swatch(color)),
            )
            .padding(3)
            .style(theme::accent_swatch_ring(color, selected));
            accent_row = accent_row.push(tooltip(
                button(swatch)
                    .padding(0)
                    .style(theme::bare_button)
                    .on_press(Message::SetAccent(Some(preset.id.to_string()))),
                container(ui_text(preset.label, tokens).size(11))
                    .padding([4, 8])
                    .style(theme::tooltip_box),
                tooltip::Position::Bottom,
            ));
        }
        accent_row = accent_row.push(
            button(
                ui_text(tr("Do tema"), tokens)
                    .size(12)
                    .wrapping(Wrapping::None),
            )
            .padding([4, 9])
            .style(theme::settings_text_action(self.config.accent.is_none()))
            .on_press(Message::SetAccent(None)),
        );
        let accent_block = settings_ui::card(column![
            settings_ui::section_title(tr("Cor de destaque"), tokens),
            settings_ui::hairline(),
            settings_ui::settings_row(
                tr("Acento"),
                tr("Foco, seleção, item ativo e ação primária. Vale para qualquer tema."),
                accent_row.into(),
                narrow,
                density,
                tokens,
            ),
        ]);

        // Fonts: pick list without border + size stepper, free-text family, live preview.
        let mut font_options: Vec<String> = FONT_PRESETS.iter().map(|f| f.to_string()).collect();
        if !font_options
            .iter()
            .any(|f| f.eq_ignore_ascii_case(&self.config.font_family))
        {
            font_options.insert(0, self.config.font_family.clone());
        }
        let font_selected = font_options
            .iter()
            .find(|f| f.eq_ignore_ascii_case(&self.config.font_family))
            .cloned();
        let font_pick = pick_list(font_options, font_selected, Message::SelectFontPreset)
            .text_size(12)
            .padding([5, 10])
            .font(FONT_REGULAR)
            .width(Length::Fixed(170.0))
            .style(theme::settings_pick_list)
            .menu_style(theme::settings_pick_menu);

        let can_decrease = self.config.font_size > MIN_FONT_SIZE + 0.01;
        let can_increase = self.config.font_size < MAX_FONT_SIZE - 0.01;
        let mut dec_btn = button(
            container(icons::icon(Icon::Minus, 12.0, tokens.text_primary))
                .center_x(Length::Fixed(18.0)),
        )
        .padding([6, 6])
        .style(theme::settings_stepper_button);
        if can_decrease {
            dec_btn = dec_btn.on_press(Message::DecreaseFontSize);
        }
        let mut inc_btn = button(
            container(icons::icon(Icon::Plus, 12.0, tokens.text_primary))
                .center_x(Length::Fixed(18.0)),
        )
        .padding([6, 6])
        .style(theme::settings_stepper_button);
        if can_increase {
            inc_btn = inc_btn.on_press(Message::IncreaseFontSize);
        }
        let size_label = if (self.config.font_size.fract()).abs() < 0.05 {
            format!("{:.0}", self.config.font_size)
        } else {
            format!("{:.1}", self.config.font_size)
        };
        let font_control = row![
            font_pick,
            row![
                dec_btn,
                container(
                    text(size_label)
                        .size(12)
                        .font(tokens.font_medium())
                        .color(tokens.text_primary),
                )
                .center_x(Length::Fixed(30.0)),
                inc_btn,
            ]
            .spacing(2)
            .align_y(Alignment::Center),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let font_input = text_input("JetBrains Mono", &self.settings_font_input)
            .id(text_input::Id::new("orbit-settings-font"))
            .on_input(Message::SetFontFamilyInput)
            .font(tokens.font_regular())
            .padding([5, 10])
            .size(12)
            .width(Length::Fixed(210.0))
            .style(theme::command_input_style);

        let font_preview = container(
            column![
                text("$ cargo test --workspace")
                    .size(self.config.font_size)
                    .font(preview_font)
                    .color(tokens.accent),
                text("test result: ok. 0 failed  [Orbit Terminal]")
                    .size(self.config.font_size)
                    .font(preview_font)
                    .color(tokens.text_primary),
            ]
            .spacing(2),
        )
        .padding([8, 10])
        .width(Length::Fill)
        .style(theme::settings_preview_box);

        let font_block = settings_ui::card(column![
            settings_ui::section_title(tr("Fontes"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![
                settings_ui::settings_row(
                    tr("Fonte do terminal"),
                    trf(
                        "Tamanho {min} a {max} px; vale para terminal e editor.",
                        &[
                            ("min", &format_args!("{MIN_FONT_SIZE:.0}")),
                            ("max", &format_args!("{MAX_FONT_SIZE:.0}")),
                        ],
                    ),
                    font_control.into(),
                    narrow,
                    density,
                    tokens,
                ),
                settings_ui::settings_row(
                    tr("Outra fonte"),
                    tr("Nome de qualquer fonte monoespaçada instalada."),
                    font_input.into(),
                    narrow,
                    density,
                    tokens,
                ),
                settings_ui::settings_row(
                    tr("Ligaduras"),
                    tr("Junta => != -> e outras sequências em um só desenho no terminal, quando a fonte tem ligaduras (JetBrains Mono, Fira Code, Cascadia Code)."),
                    toggler(self.config.font_ligatures)
                        .size(18)
                        .on_toggle(Message::SetFontLigatures)
                        .into(),
                    narrow,
                    density,
                    tokens,
                ),
                container(font_preview).padding([14, 0]).into(),
            ]),
        ]);

        let segment = |label: &'static str, value: BlockDensity| {
            button(
                container(ui_text(label, tokens).size(12))
                    .center_x(Length::Shrink)
                    .padding([0, 4]),
            )
            .padding([5, 12])
            .style(theme::settings_segment_button(
                self.config.block_density == value,
            ))
            .on_press(Message::SetBlockDensity(value))
        };
        let density_control = container(
            row![
                segment(tr("Confortável"), BlockDensity::Comfortable),
                segment(tr("Compacta"), BlockDensity::Compact),
            ]
            .spacing(2),
        )
        .padding(2)
        .style(theme::settings_segment_track);
        let actions_toggle = toggler(self.config.always_show_block_actions)
            .size(18)
            .on_toggle(Message::SetAlwaysShowBlockActions);
        let vertical_tabs_toggle = toggler(self.config.vertical_tabs)
            .size(18)
            .on_toggle(Message::SetVerticalTabs);
        let panels = self.config.panels;
        let panel_toggle = |on: bool, set: fn(&mut orbit_core::PanelVisibility, bool)| {
            toggler(on).size(18).on_toggle(move |value| {
                let mut next = panels;
                set(&mut next, value);
                Message::SetPanels(next)
            })
        };
        let panels_block = settings_ui::card(column![
            settings_ui::section_title(tr("Painéis"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![
                settings_ui::settings_row(
                    tr("Notas"),
                    tr("Vault do Obsidian na barra de atividades e comandos de notas na paleta."),
                    panel_toggle(panels.notes, |p, v| p.notes = v).into(),
                    narrow,
                    density,
                    tokens,
                ),
                settings_ui::settings_row(
                    "Docker",
                    tr("Painel de containers na paleta de comandos."),
                    panel_toggle(panels.docker, |p, v| p.docker = v).into(),
                    narrow,
                    density,
                    tokens,
                ),
                settings_ui::settings_row(
                    "Azure DevOps",
                    tr("Itens do sprint na paleta de comandos."),
                    panel_toggle(panels.azure_devops, |p, v| p.azure_devops = v).into(),
                    narrow,
                    density,
                    tokens,
                ),
            ]),
        ]);
        let tabs_block = settings_ui::card(column![
            settings_ui::section_title(tr("Abas"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![settings_ui::settings_row(
                tr("Barra de abas vertical"),
                tr("Mostra as abas numa coluna à esquerda em vez da barra superior."),
                vertical_tabs_toggle.into(),
                narrow,
                density,
                tokens,
            )]),
        ]);
        let language_segment = |label: &'static str, value: orbit_core::UiLanguage| {
            button(
                container(ui_text(label, tokens).size(12))
                    .center_x(Length::Shrink)
                    .padding([0, 4]),
            )
            .padding([5, 12])
            .style(theme::settings_segment_button(
                self.config.language == value,
            ))
            .on_press(Message::SetUiLanguage(value))
        };
        let language_control = container(
            row![
                language_segment(tr("Automático"), orbit_core::UiLanguage::System),
                language_segment(
                    orbit_core::Language::Portuguese.native_name(),
                    orbit_core::UiLanguage::Portuguese
                ),
                language_segment(
                    orbit_core::Language::English.native_name(),
                    orbit_core::UiLanguage::English
                ),
            ]
            .spacing(2),
        )
        .padding(2)
        .style(theme::settings_segment_track);
        let language_block = settings_ui::card(column![
            settings_ui::section_title(tr("Idioma"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![settings_ui::settings_row(
                tr("Idioma"),
                tr("Idioma dos textos da interface. Automático segue o idioma do sistema."),
                language_control.into(),
                narrow,
                density,
                tokens,
            )]),
        ]);
        let density_block = settings_ui::card(column![
            settings_ui::section_title(tr("Densidade"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![
                settings_ui::settings_row(
                    tr("Densidade dos blocos"),
                    tr("Espaçamento vertical de blocos, árvore de arquivos e listas."),
                    density_control.into(),
                    narrow,
                    density,
                    tokens,
                ),
                settings_ui::settings_row(
                    tr("Ações dos blocos sempre visíveis"),
                    tr("Mostra a barra de ações no bloco mais recente sem passar o mouse."),
                    actions_toggle.into(),
                    narrow,
                    density,
                    tokens,
                ),
            ]),
        ]);

        let transparency_block = settings_ui::card(column![
            settings_ui::section_title(tr("Transparência"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![self.view_window_opacity_row(narrow, density)]),
        ]);

        let background_block = settings_ui::card(column![
            settings_ui::section_title(tr("Imagem de fundo"), tokens),
            settings_ui::hairline(),
            self.background_image
                .view_settings_subsection(&self.config.background, tokens, narrow, density)
                .map(Message::BackgroundImage),
        ]);

        // Default shell section
        let shell_input = text_input(tr("Automático (padrão do SO)"), &self.settings_shell_input)
            .id(text_input::Id::new("orbit-settings-shell"))
            .on_input(Message::SetDefaultShellInput)
            .font(tokens.font_regular())
            .padding([7, 10])
            .size(13)
            .style(theme::command_input_style);

        let current_shell = self.config.normalized_default_shell();
        let mut shell_presets_row = row![button(ui_text(tr("Automático"), tokens).size(11))
            .padding([4, 9])
            .style(theme::choice_button(current_shell.is_none()))
            .on_press(Message::SelectShellPreset(None)),]
        .spacing(6);

        for (label, value) in os_shell_presets() {
            let selected = current_shell.is_some_and(|s| s.eq_ignore_ascii_case(&value));
            shell_presets_row = shell_presets_row.push(
                button(ui_text(label, tokens).size(11))
                    .padding([4, 9])
                    .style(theme::choice_button(selected))
                    .on_press(Message::SelectShellPreset(Some(value))),
            );
        }

        let inherit_tab_toggle = toggler(self.config.inherit_cwd_new_tab)
            .size(18)
            .on_toggle(Message::SetInheritCwdNewTab);
        let inherit_split_toggle = toggler(self.config.inherit_cwd_split)
            .size(18)
            .on_toggle(Message::SetInheritCwdSplit);
        let restore_toggle = toggler(self.config.restore_scrollback)
            .size(18)
            .on_toggle(Message::SetRestoreScrollback);
        let restore_block = settings_ui::card(column![
            settings_ui::section_title(tr("Sessões"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![settings_ui::settings_row(
                tr("Restaurar o conteúdo das abas"),
                tr("Guarda a tela e o histórico de cada aba de shell ao fechar e mostra de novo ao reabrir. Fica só neste computador."),
                restore_toggle.into(),
                narrow,
                density,
                tokens,
            )]),
        ]);
        let inherit_block = settings_ui::card(column![
            settings_ui::section_title(tr("Pasta inicial"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![
                settings_ui::settings_row(
                    tr("Nova aba herda a pasta atual"),
                    tr("A aba nova abre na pasta da sessão ativa, não na raiz do workspace."),
                    inherit_tab_toggle.into(),
                    narrow,
                    density,
                    tokens,
                ),
                settings_ui::settings_row(
                    tr("Novo split herda a pasta atual"),
                    tr("O painel dividido abre na pasta do painel em foco."),
                    inherit_split_toggle.into(),
                    narrow,
                    density,
                    tokens,
                ),
            ]),
        ]);

        let notify_cmd_toggle = toggler(self.config.notify_long_commands)
            .size(18)
            .on_toggle(Message::SetNotifyLongCommands);
        let notify_agent_toggle = toggler(self.config.notify_agent_events)
            .size(18)
            .on_toggle(Message::SetNotifyAgentEvents);
        let bell_segment = |mode: orbit_core::TerminalBell| {
            button(
                container(ui_text(tr(mode.label()), tokens).size(12))
                    .center_x(Length::Shrink)
                    .padding([0, 4]),
            )
            .padding([5, 12])
            .style(theme::settings_segment_button(
                self.config.terminal_bell == mode,
            ))
            .on_press(Message::SetTerminalBell(mode))
        };
        let bell_control = container(
            row(orbit_core::TerminalBell::ALL
                .into_iter()
                .map(|mode| bell_segment(mode).into()))
            .spacing(2),
        )
        .padding(2)
        .style(theme::settings_segment_track);
        let notify_test = button(ui_text(tr("Testar notificação"), tokens).size(11))
            .padding([4, 9])
            .style(theme::choice_button(false))
            .on_press(Message::TestNotification);
        let awake_segment = |label: &'static str, value: KeepAwakeMode| {
            button(
                container(ui_text(label, tokens).size(12))
                    .center_x(Length::Shrink)
                    .padding([0, 4]),
            )
            .padding([5, 12])
            .style(theme::settings_segment_button(
                self.config.keep_awake == value,
            ))
            .on_press(Message::SetKeepAwake(value))
        };
        let awake_control = container(
            row![
                awake_segment(tr("Na tomada"), KeepAwakeMode::OnAc),
                awake_segment(tr("Sempre"), KeepAwakeMode::Always),
                awake_segment(tr("Nunca"), KeepAwakeMode::Never),
            ]
            .spacing(2),
        )
        .padding(2)
        .style(theme::settings_segment_track);
        let hotkey_toggle = toggler(self.config.global_hotkey && crate::global_hotkey::SUPPORTED)
            .size(18)
            .on_toggle_maybe(crate::global_hotkey::SUPPORTED.then_some(Message::SetGlobalHotkey));
        let hotkey_hint = if crate::global_hotkey::SUPPORTED {
            tr("Win + ` (a tecla à esquerda do 1) traz o Orbit para frente de qualquer programa e esconde de novo.")
        } else {
            tr("Win + ` (a tecla à esquerda do 1). Disponível só no Windows.")
        };
        let url_toggle =
            toggler(self.config.url_scheme && crate::deep_link::REGISTRATION_SUPPORTED)
                .size(18)
                .on_toggle_maybe(
                    crate::deep_link::REGISTRATION_SUPPORTED.then_some(Message::SetUrlScheme),
                );
        let url_hint = if crate::deep_link::REGISTRATION_SUPPORTED {
            tr("Raycast, Alfred e outros lançadores abrem o Orbit com orbit://open?path=PASTA, orbit://new-tab?cwd=PASTA&text=COMANDO (o comando só fica digitado, sem rodar) e orbit://palette.")
        } else {
            tr("Raycast, Alfred e outros lançadores abrem o Orbit com orbit://. Disponível no Windows e no Linux.")
        };
        let window_block = settings_ui::card(column![
            settings_ui::section_title(tr("Janela"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![
                settings_ui::settings_row(
                    tr("Atalho global para mostrar e esconder"),
                    hotkey_hint,
                    hotkey_toggle.into(),
                    narrow,
                    density,
                    tokens,
                ),
                settings_ui::settings_row(
                    tr("Abrir endereços orbit://"),
                    url_hint,
                    url_toggle.into(),
                    narrow,
                    density,
                    tokens,
                ),
                settings_ui::settings_row(
                    tr("Confirmar ao fechar"),
                    tr("Pergunta antes de fechar aba, painel ou a janela com um agente ou comando ainda rodando. Várias abas também pergunta ao fechar a janela com mais de uma aba."),
                    close_guard::settings_control(self.config.close_confirm, tokens)
                        .map(Message::SetCloseConfirm),
                    narrow,
                    density,
                    tokens,
                ),
            ]),
        ]);
        let awake_block = settings_ui::card(column![
            settings_ui::section_title(tr("Energia"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![settings_ui::settings_row(
                tr("Manter o Windows acordado"),
                tr("Evita a suspensão ociosa enquanto um agente trabalha ou um comando roda há 10 s ou mais. A tela pode apagar."),
                awake_control.into(),
                narrow,
                density,
                tokens,
            )]),
        ]);

        let cursor_segment = |style: TerminalCursorStyle| {
            button(
                container(ui_text(tr(style.label()), tokens).size(12))
                    .center_x(Length::Shrink)
                    .padding([0, 4]),
            )
            .padding([5, 12])
            .style(theme::settings_segment_button(
                self.config.cursor_style == style,
            ))
            .on_press(Message::SetCursorStyle(style))
        };
        let cursor_style_control = container(
            row![
                cursor_segment(TerminalCursorStyle::Block),
                cursor_segment(TerminalCursorStyle::Beam),
                cursor_segment(TerminalCursorStyle::Underline),
            ]
            .spacing(2),
        )
        .padding(2)
        .style(theme::settings_segment_track);
        let cursor_blink_toggle = toggler(self.config.cursor_blink)
            .size(18)
            .on_toggle(Message::SetCursorBlink);
        let cursor_block = settings_ui::card(column![
            settings_ui::section_title("Cursor", tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![
                settings_ui::settings_row(
                    tr("Forma do cursor"),
                    tr("Programas podem trocar a forma temporariamente (ex.: editor em modo de inserção)."),
                    cursor_style_control.into(),
                    narrow,
                    density,
                    tokens,
                ),
                settings_ui::settings_row(
                    tr("Cursor piscando"),
                    tr("Pisca apenas no painel em foco; digitar mantém o cursor visível."),
                    cursor_blink_toggle.into(),
                    narrow,
                    density,
                    tokens,
                ),
            ]),
        ]);

        let paste_block = settings_ui::card(column![
            settings_ui::section_title(tr("Colar"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![settings_ui::settings_row(
                tr("Confirmar ao colar várias linhas"),
                tr("Mostra uma prévia antes de colar texto com quebras de linha ou caracteres de controle. Sem bracketed paste (cmd, PowerShell, SSH) cada linha executa na hora."),
                paste_guard::settings_control(self.config.paste_confirm, tokens)
                    .map(Message::SetPasteConfirm),
                narrow,
                density,
                tokens,
            )]),
        ]);

        let sticky_header_toggle = toggler(self.config.sticky_command_header)
            .size(18)
            .on_toggle(Message::SetStickyCommandHeader);
        let blocks_scroll_block = settings_ui::card(column![
            settings_ui::section_title(tr("Rolagem"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![settings_ui::settings_row(
                tr("Cabeçalho fixo do bloco ao rolar"),
                tr("Ao rolar uma saída longa, o comando do bloco fica preso no topo. Clique nele para voltar ao início do bloco."),
                sticky_header_toggle.into(),
                narrow,
                density,
                tokens,
            )]),
        ]);

        let composer_vim_toggle = toggler(self.config.composer_vim)
            .size(18)
            .on_toggle(Message::SetComposerVim);
        let composer_block = settings_ui::card(column![
            settings_ui::section_title(tr("Compositor de prompt"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![settings_ui::settings_row(
                tr("Modo Vim no compositor"),
                tr("No compositor (Ctrl+Shift+I), Esc vai para o modo normal, com h j k l, w b, 0 $, gg G, x, dd, dw, cw, C, D, o O e p. i ou a voltam a inserir; Esc no modo normal fecha."),
                composer_vim_toggle.into(),
                narrow,
                density,
                tokens,
            )]),
        ]);

        let corrections_toggle = toggler(self.config.command_corrections)
            .size(18)
            .on_toggle(Message::SetCommandCorrections);
        let corrections_block = settings_ui::card(column![
            settings_ui::section_title(tr("Comando não encontrado"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![settings_ui::settings_row(
                tr("Sugerir correção de comando"),
                tr("Quando o shell não acha o programa (\"gti status\"), escreve no prompt o nome mais parecido (\"git status\") sem rodar. Enter roda, Ctrl+U apaga."),
                corrections_toggle.into(),
                narrow,
                density,
                tokens,
            )]),
        ]);

        let prompt_chips_toggle = toggler(self.config.prompt_chips)
            .size(18)
            .on_toggle(Message::SetPromptChips);
        let prompt_chips_block = settings_ui::card(column![
            settings_ui::section_title(tr("Contexto do prompt"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![settings_ui::settings_row(
                tr("Chips de contexto no prompt"),
                tr("Mostra a pasta e o branch do Git à direita da linha do prompt. Somem quando o comando digitado chega perto."),
                prompt_chips_toggle.into(),
                narrow,
                density,
                tokens,
            )]),
        ]);

        let hide_secrets_toggle = toggler(self.config.hide_secrets_on_screen)
            .size(18)
            .on_toggle(Message::SetHideSecretsOnScreen);
        let secrets_block = settings_ui::card(column![
            settings_ui::section_title(tr("Segredos"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![settings_ui::settings_row(
                tr("Ocultar segredos na tela"),
                tr("Tokens, chaves de API, senhas e credenciais em URL aparecem como pontos no terminal. Copiar uma seleção ainda copia o valor real."),
                hide_secrets_toggle.into(),
                narrow,
                density,
                tokens,
            )]),
        ]);

        let focus_mouse_toggle = toggler(self.config.focus_follows_mouse)
            .size(18)
            .on_toggle(Message::SetFocusFollowsMouse);
        let focus_block = settings_ui::card(column![
            settings_ui::section_title(tr("Foco"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![settings_ui::settings_row(
                tr("Foco segue o mouse"),
                tr("Ao passar o mouse sobre outro painel dividido, o foco do teclado vai para ele. Desligado, o foco só muda ao clicar."),
                focus_mouse_toggle.into(),
                narrow,
                density,
                tokens,
            )]),
        ]);

        let kitty_keyboard_toggle = toggler(self.config.kitty_keyboard)
            .size(18)
            .on_toggle(Message::SetKittyKeyboard);
        let keyboard_block = settings_ui::card(column![
            settings_ui::section_title(tr("Teclado"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![settings_ui::settings_row(
                tr("Protocolo de teclado Kitty"),
                tr("Programas que pedem o protocolo (Neovim, Helix, fish) distinguem atalhos como Shift+Enter, Ctrl+I e Tab. Desligado, as teclas seguem a codificação tradicional."),
                kitty_keyboard_toggle.into(),
                narrow,
                density,
                tokens,
            )]),
        ]);

        let prompt_suggestions_toggle = toggler(self.config.prompt_suggestions)
            .size(18)
            .on_toggle(Message::SetPromptSuggestions);
        let suggestions_block = settings_ui::card(column![
            settings_ui::section_title(tr("Sugestões no prompt"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![settings_ui::settings_row(
                tr("Sugerir comandos do histórico"),
                tr("Mostra em cinza, depois do cursor, o resto do último comando que começa com o que você digitou, ou, com o prompt vazio, o comando que costuma vir depois do último. A seta para a direita aceita."),
                prompt_suggestions_toggle.into(),
                narrow,
                density,
                tokens,
            )]),
        ]);

        let prompt_ai_toggle = toggler(self.config.prompt_natural_language)
            .size(18)
            .on_toggle(Message::SetPromptNaturalLanguage);
        let prompt_ai_block = settings_ui::card(column![
            settings_ui::section_title(tr("IA no prompt"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![settings_ui::settings_row(
                tr("Pedir comandos em linguagem natural com #"),
                tr("Escreva # e o que quer fazer no prompt (por exemplo, # achar arquivos maiores que 1 GB) e aperte Enter: a IA devolve o comando no prompt, para você conferir antes de rodar."),
                prompt_ai_toggle.into(),
                narrow,
                density,
                tokens,
            )]),
        ]);

        let notify_block = settings_ui::card(column![
            settings_ui::section_title(tr("Notificações"), tokens),
            settings_ui::hairline(),
            settings_ui::rows(vec![
                settings_ui::settings_row(
                    tr("Notificar comandos longos (10 s+)"),
                    tr("Aviso do sistema quando um comando de 10 segundos ou mais termina."),
                    notify_cmd_toggle.into(),
                    narrow,
                    density,
                    tokens,
                ),
                settings_ui::settings_row(
                    tr("Notificar agentes (aguardando/encerrado)"),
                    tr("Aviso quando um agente passa a aguardar você ou é encerrado."),
                    notify_agent_toggle.into(),
                    narrow,
                    density,
                    tokens,
                ),
                settings_ui::settings_row(
                    tr("Sino do terminal"),
                    tr("O que fazer quando um programa toca o sino (BEL). Marcar põe um sino na aba que tocou fora de vista; notificar também avisa pelo sistema."),
                    bell_control.into(),
                    narrow,
                    density,
                    tokens,
                ),
                settings_ui::settings_row(
                    tr("Testar notificação"),
                    tr("Dispara uma notificação de exemplo."),
                    notify_test.into(),
                    narrow,
                    density,
                    tokens,
                ),
            ]),
        ]);

        let shell_section = container(
            column![
                text(tr("Shell padrão"))
                    .size(12)
                    .font(tokens.font_medium())
                    .color(tokens.text_muted),
                shell_input,
                shell_presets_row,
                ui_text(
                    tr("Aplicado ao abrir novas abas, splits e workspaces."),
                    tokens
                )
                .size(11)
                .color(tokens.text_muted),
            ]
            .spacing(8),
        )
        .padding(12)
        .width(Length::Fill)
        .style(theme::settings_section_card);

        // Config directory info section
        let config_dir_str = self.storage.config_dir().display().to_string();
        let themes_dir_str = self.storage.themes_dir().display().to_string();
        let storage_section = container(
            column![
                text(tr("Pasta de configuração e temas"))
                    .size(12)
                    .font(tokens.font_medium())
                    .color(tokens.text_muted),
                container(
                    text(config_dir_str)
                        .size(11)
                        .font(FONT_REGULAR)
                        .color(tokens.text_primary),
                )
                .padding([6, 8])
                .width(Length::Fill)
                .style(theme::shortcut_badge),
                container(
                    text(themes_dir_str)
                        .size(11)
                        .font(FONT_REGULAR)
                        .color(tokens.text_secondary),
                )
                .padding([6, 8])
                .width(Length::Fill)
                .style(theme::shortcut_badge),
                ui_text(
                    tr("Arquivos: config.toml (preferências), state.json (sessões/blocos) e themes/*.toml (temas com hot-reload)."),
                    tokens,
                )
                .size(11)
                .color(tokens.text_muted),
            ]
            .spacing(6),
        )
        .padding(12)
        .width(Length::Fill)
        .style(theme::settings_section_card);

        // Obsidian vaults section
        let mut vaults_list = column![].spacing(6);
        if self.config.vaults.is_empty() {
            vaults_list = vaults_list.push(
                ui_text(
                    tr("Nenhum vault configurado. Adicione uma pasta com arquivos .md."),
                    tokens,
                )
                .size(11)
                .color(tokens.text_muted),
            );
        } else {
            for (idx, vault_path) in self.config.vaults.iter().enumerate() {
                let exists = vault_path.is_dir();
                let mut entry_row = row![
                    icons::icon(
                        Icon::Folder,
                        13.0,
                        if exists {
                            tokens.accent
                        } else {
                            tokens.warning
                        },
                    ),
                    text(vault_path.display().to_string())
                        .size(11)
                        .font(FONT_REGULAR)
                        .color(if exists {
                            tokens.text_primary
                        } else {
                            tokens.warning
                        })
                        .width(Length::Fill),
                ]
                .spacing(6)
                .align_y(Alignment::Center);

                if idx == 0 {
                    entry_row = entry_row.push(
                        container(text(tr("Principal")).size(10).font(tokens.font_medium()))
                            .padding([2, 6])
                            .style(theme::status_badge(tokens.accent)),
                    );
                } else {
                    entry_row = entry_row.push(
                        button(ui_text(tr("Principal"), tokens).size(10))
                            .padding([2, 6])
                            .style(theme::secondary_button)
                            .on_press(Message::SettingsSetPrimaryVault(idx)),
                    );
                }

                if let Some(ws) = self.active_workspace() {
                    let linked = ws.has_linked_vault(vault_path);
                    entry_row = entry_row.push(
                        button(
                            ui_text(
                                if linked {
                                    tr("Mapeado ao projeto")
                                } else {
                                    tr("Usar neste projeto")
                                },
                                tokens,
                            )
                            .size(10),
                        )
                        .padding([2, 6])
                        .style(theme::choice_button(linked))
                        .on_press(Message::NotesToggleLinkVault(idx)),
                    );
                }

                entry_row = entry_row.push(
                    button(icons::icon(Icon::Trash, 12.0, tokens.text_muted))
                        .padding([4, 6])
                        .style(theme::icon_ghost_button)
                        .on_press(Message::SettingsRemoveVault(idx)),
                );

                vaults_list = vaults_list.push(
                    container(entry_row)
                        .padding([6, 8])
                        .width(Length::Fill)
                        .style(theme::shortcut_badge),
                );
            }
        }

        let vault_input = text_input(
            tr("Caminho da pasta do vault Obsidian..."),
            &self.settings_vault_input,
        )
        .id(text_input::Id::new("orbit-settings-vault"))
        .on_input(Message::SettingsVaultInputChanged)
        .on_submit(Message::SettingsAddVault)
        .font(tokens.font_regular())
        .padding([7, 10])
        .size(13)
        .width(Length::Fill)
        .style(theme::command_input_style);

        let vault_controls = row![
            vault_input,
            button(ui_text(tr("Adicionar"), tokens).size(11))
                .padding([6, 10])
                .style(theme::secondary_button)
                .on_press(Message::SettingsAddVault),
            button(
                row![
                    icons::icon(Icon::FolderPlus, 12.0, tokens.text_secondary),
                    ui_text(tr("Pasta..."), tokens).size(11),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([6, 10])
            .style(theme::secondary_button)
            .on_press(Message::SettingsPickVaultFolder),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        let mut vaults_col = column![
            text(tr("VAULTS DE NOTAS (OBSIDIAN)"))
                .size(10)
                .font(tokens.font_semibold())
                .color(tokens.text_muted),
            vaults_list,
            vault_controls,
            ui_text(
                tr("O primeiro vault é usado para Notas do Projeto (Projects/) e Daily Notes (Daily/)."),
                tokens,
            )
            .size(11)
            .color(tokens.text_muted),
        ]
        .spacing(8);

        if let Some(ws) = self.active_workspace() {
            vaults_col = vaults_col.push(
                container(
                    column![
                        text(trf("Referência da IA em {name}", &[("name", &ws.name)]))
                            .size(12)
                            .font(tokens.font_medium())
                            .color(tokens.text_muted),
                        ui_text(
                            tr("Vaults mapeados ao projeto ativo servem de referência para o Orquestrador, os agentes, o Block AI e Corrigir com agente. Use o botão de cada vault acima."),
                            tokens,
                        )
                        .size(11)
                        .color(tokens.text_muted),
                    ]
                    .spacing(4),
                )
                .padding([6, 8])
                .width(Length::Fill)
                .style(theme::shortcut_badge),
            );
        }

        if let Some(ref err) = self.settings_vault_error {
            vaults_col =
                vaults_col.push(ui_text(err.clone(), tokens).size(11).color(tokens.warning));
        }

        let vaults_section = container(vaults_col)
            .padding(12)
            .width(Length::Fill)
            .style(theme::settings_section_card);

        let template_choices = self.notes.template_choices();
        let current_template = crate::notes_panel::TemplateChoice::for_path(
            self.config.notes_template.as_deref(),
            &template_choices,
        );
        let template_missing = self
            .config
            .notes_template
            .as_deref()
            .is_some_and(|p| orbit_core::read_note_template(p).is_none());
        let mut template_col = column![
            text(tr("Modelo de novas notas"))
                .size(12)
                .font(tokens.font_medium())
                .color(tokens.text_muted),
            pick_list(
                template_choices,
                Some(current_template),
                Message::SettingsNotesTemplate,
            )
            .text_size(12)
            .padding([6, 10])
            .width(Length::Fill)
            .style(theme::settings_pick_list)
            .menu_style(theme::settings_pick_menu),
            ui_text(
                tr("Novas notas (botão +, explorador ou link para nota inexistente) nascem com o template. {{date}}, {{time}} e {{title}} são preenchidos."),
                tokens,
            )
            .size(11)
            .color(tokens.text_muted),
        ]
        .spacing(8);
        if template_missing {
            template_col = template_col.push(
                ui_text(
                    tr("Template não encontrado: novas notas nascem em branco."),
                    tokens,
                )
                .size(11)
                .color(tokens.warning),
            );
        }
        let template_section = container(template_col)
            .padding(12)
            .width(Length::Fill)
            .style(theme::settings_section_card);

        let section_content: Element<'_, Message> = match self.settings_section {
            SettingsSection::Appearance => column![
                theme_block,
                accent_block,
                font_block,
                tabs_block,
                panels_block,
                density_block,
                language_block,
                transparency_block,
                background_block
            ]
            .spacing(26)
            .into(),
            SettingsSection::Terminal => column![
                shell_section,
                cursor_block,
                paste_block,
                blocks_scroll_block,
                composer_block,
                corrections_block,
                prompt_chips_block,
                secrets_block,
                focus_block,
                keyboard_block,
                suggestions_block,
                prompt_ai_block,
                inherit_block,
                restore_block,
                notify_block,
                window_block,
                awake_block,
                self.view_ssh_settings(),
                storage_section
            ]
            .spacing(16)
            .into(),
            SettingsSection::Notes => column![vaults_section, template_section].spacing(10).into(),
            SettingsSection::Agents => column![
                agents_settings::view_section(
                    &self.agents_form,
                    &self.custom_agent_paths,
                    &self.detected_agents,
                    &self.config.claude_defaults,
                    tokens,
                    self.appearance.font_for_style(false, false),
                )
                .map(Message::AgentsSettings),
                self.view_env_settings(),
            ]
            .spacing(16)
            .into(),
            SettingsSection::Orchestrator => crate::advisor_settings::view(
                &self.advisor_settings(),
                self.manual_provider_picks(),
                narrow,
                density,
                tokens,
                Message::OrchestratorAdvisorEdit,
            ),
            SettingsSection::Shortcuts => crate::shortcut_settings::view(
                self.shortcut_recording,
                self.shortcut_notice.as_deref(),
                !self.config.keybindings.is_empty(),
                tokens,
            )
            .map(Message::ShortcutSettings),
            SettingsSection::Remote => column![container(
                crate::remote_settings::view_section(&self.remote, tokens).map(Message::Remote)
            )
            .padding(12)
            .width(Length::Fill)
            .style(theme::settings_section_card)]
            .spacing(10)
            .into(),
        };

        let search = text_input(tr("Buscar configurações"), &self.settings_query)
            .id(text_input::Id::new(settings_ui::SEARCH_INPUT_ID))
            .on_input(Message::SettingsQuery)
            .on_submit(Message::SettingsQuerySubmit)
            .font(tokens.font_regular())
            .size(13)
            .padding([6, 10])
            .style(theme::command_input_style);
        let mut section_nav = column![container(search).padding(Padding {
            bottom: 8.0,
            ..Padding::ZERO
        })]
        .spacing(2);
        for section in SettingsSection::ALL {
            let selected = self.settings_section == section;
            section_nav = section_nav.push(
                button(
                    row![
                        icons::icon(
                            section.icon(),
                            14.0,
                            if selected {
                                tokens.accent
                            } else {
                                tokens.text_muted
                            },
                        ),
                        ui_text(section.label(), tokens)
                            .size(13)
                            .font(if selected {
                                tokens.font_medium()
                            } else {
                                tokens.font_regular()
                            })
                            .wrapping(Wrapping::None),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([7, 12])
                .style(theme::settings_nav_button(selected))
                .on_press(Message::SettingsSelectSection(section)),
            );
        }
        let section_bar = container(section_nav)
            .width(Length::Fixed(nav_w))
            .padding(Padding {
                right: 10.0,
                ..Padding::ZERO
            });

        let section_content = if self.settings_query.trim().is_empty() {
            section_content
        } else {
            self.view_settings_results(tokens)
        };
        let (page_title, page_subtitle) = if self.settings_query.trim().is_empty() {
            (
                self.settings_section.label(),
                self.settings_section.subtitle(),
            )
        } else {
            (
                tr("Resultados"),
                tr("Clique numa opção para abrir a página dela."),
            )
        };
        let page_header = column![
            text(page_title)
                .size(18)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
            ui_text(page_subtitle, tokens)
                .size(12)
                .color(tokens.text_muted),
        ]
        .spacing(4);

        let body = scrollable(
            container(
                container(column![page_header, section_content].spacing(22))
                    .width(Length::Fill)
                    .max_width(settings_ui::BODY_MAX_WIDTH),
            )
            .padding(Padding {
                left: 24.0,
                right: 14.0,
                ..Padding::ZERO
            })
            .width(Length::Fill),
        )
        .id(scrollable::Id::new(SETTINGS_BODY_SCROLL))
        .height(Length::Fill)
        .width(Length::Fill)
        .style(theme::subtle_scrollbar);

        let footer = row![
            button(ui_text(tr("Restaurar padrões"), tokens).size(12))
                .padding([7, 12])
                .style(theme::secondary_button)
                .on_press(Message::ResetSettingsDefaults),
            horizontal_space(),
            ui_text(tr("Esc / Ctrl+,: Fechar"), tokens)
                .size(11)
                .color(tokens.text_muted),
            button(text(tr("Fechar")).size(12).font(tokens.font_medium()))
                .padding([7, 16])
                .style(theme::primary_button)
                .on_press(Message::CloseSettings),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let main_area = row![
            section_bar,
            vertical_rule(1).style(theme::hairline_rule),
            body,
        ]
        .height(Length::Fill);

        let card = container(
            column![
                header,
                main_area,
                horizontal_rule(1).style(theme::subtle_rule),
                footer,
            ]
            .spacing(12),
        )
        .padding(16)
        .width(Length::Fixed(modal_w))
        // Fixed (not max) height: the scrollable body fills what is left between the pinned
        // header and the footer, so "Restaurar padrões"/"Fechar" never get pushed out
        // when the theme editor or background section expands.
        .height(Length::Fixed(
            (self.window_size.height - 44.0 - 24.0).clamp(320.0, 640.0),
        ))
        .style(theme::palette_card);

        mouse_area(card).on_press(Message::Noop).into()
    }

    /// Resultados da busca das configuracoes: cada opcao leva para a pagina dela.
    fn view_settings_results(&self, tokens: ThemeTokens) -> Element<'_, Message> {
        let hits = settings_ui::search(SETTINGS_INDEX, &self.settings_query);
        if hits.is_empty() {
            return ui_text(tr("Nenhuma opção encontrada"), tokens)
                .size(13)
                .color(tokens.text_muted)
                .into();
        }
        let mut list = column![].spacing(2);
        for (idx, hit) in hits.into_iter().enumerate() {
            let line = row![
                settings_ui::row_label(tr(hit.label), tr(hit.description), tokens),
                ui_text(hit.section.label(), tokens)
                    .size(12)
                    .color(tokens.text_muted)
                    .wrapping(Wrapping::None),
            ]
            .spacing(12)
            .align_y(Alignment::Center);
            list = list.push(
                button(line)
                    .width(Length::Fill)
                    .padding([8, 10])
                    .style(theme::palette_row_button(idx == 0))
                    .on_press(Message::SettingsSelectSection(hit.section)),
            );
        }
        list.into()
    }

    /// Theme thumbnail (112x72): real preview of the theme (background, sidebar, accent and two
    /// "text" lines), 2px accent ring when selected or being previewed. Hover previews live.
    fn view_theme_thumb<'a>(
        &'a self,
        entry: &'a ResolvedTheme,
        tokens: ThemeTokens,
    ) -> Element<'a, Message> {
        let is_selected = self.config.theme.as_str() == entry.id;
        let is_previewing = self.preview_theme_id.as_deref() == Some(entry.id.as_str());
        let ring_on = is_selected || is_previewing;

        let bg = theme::hex_to_color(entry.bg_root);
        let side = theme::hex_to_color(entry.bg_sidebar);
        let accent = theme::hex_to_color(entry.accent);
        let text_a = theme::with_alpha(theme::hex_to_color(entry.text_primary), 0.55);
        let text_b = theme::with_alpha(theme::hex_to_color(entry.text_secondary), 0.35);

        let block = |w: f32, h: f32, color: Color, radius: f32| {
            container(Space::new(Length::Fixed(w), Length::Fixed(h)))
                .style(theme::settings_thumb_block(color, radius))
        };
        let preview = row![
            block(20.0, 62.0, side, 5.0),
            container(
                column![
                    block(26.0, 4.0, accent, 2.0),
                    Space::new(Length::Fixed(1.0), Length::Fixed(2.0)),
                    block(54.0, 3.0, text_a, 1.5),
                    block(38.0, 3.0, text_b, 1.5),
                ]
                .spacing(6),
            )
            .padding([12, 10]),
        ];
        let frame = container(preview)
            .padding(3)
            .width(Length::Fixed(112.0))
            .height(Length::Fixed(72.0))
            .clip(true)
            .style(theme::settings_theme_thumb(
                bg,
                tokens.accent,
                ring_on,
                tokens.line2,
            ));

        let label = match entry.id.as_str() {
            "orbit-dark" => tr("Escuro").to_string(),
            "orbit-light" => tr("Claro").to_string(),
            _ => truncate_single_line(&entry.name, 14),
        };
        let thumb_btn = button(
            column![
                frame,
                text(label)
                    .size(12)
                    .font(if ring_on {
                        tokens.font_medium()
                    } else {
                        tokens.font_regular()
                    })
                    .color(if ring_on {
                        tokens.text_primary
                    } else {
                        tokens.text_muted
                    }),
            ]
            .spacing(6)
            .align_x(Alignment::Center),
        )
        .padding(0)
        .style(theme::bare_button)
        .on_press(Message::SelectTheme(entry.id.clone()));

        mouse_area(thumb_btn)
            .on_enter(Message::PreviewThemeEnter(entry.id.clone()))
            .on_exit(Message::PreviewThemeExit(entry.id.clone()))
            .into()
    }

    /// "Sistema" thumbnail: left half dark theme, right half light theme, ring when active.
    fn view_system_theme_thumb<'a>(&'a self, tokens: ThemeTokens) -> Element<'a, Message> {
        let ring_on = self.config.theme.is_system();
        let half = |id: &str, left: bool| -> Element<'a, Message> {
            let entry = self.theme_catalog.resolve_or_default(id);
            let bg = theme::hex_to_color(entry.bg_root);
            let side = theme::hex_to_color(entry.bg_sidebar);
            let accent = theme::hex_to_color(entry.accent);
            let text_a = theme::with_alpha(theme::hex_to_color(entry.text_primary), 0.55);
            let text_b = theme::with_alpha(theme::hex_to_color(entry.text_secondary), 0.35);
            let block = |w: f32, h: f32, color: Color, radius: f32| {
                container(Space::new(Length::Fixed(w), Length::Fixed(h)))
                    .style(theme::settings_thumb_block(color, radius))
            };
            let content: Element<'a, Message> = if left {
                row![
                    block(20.0, 62.0, side, 5.0),
                    container(column![block(26.0, 4.0, accent, 2.0)].spacing(6)).padding([12, 6]),
                ]
                .into()
            } else {
                container(
                    column![block(26.0, 3.0, text_a, 1.5), block(18.0, 3.0, text_b, 1.5),]
                        .spacing(6),
                )
                .padding([22, 8])
                .into()
            };
            container(content)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(theme::settings_thumb_block(bg, 0.0))
                .into()
        };
        let frame = container(row![half("orbit-dark", true), half("orbit-light", false)])
            .padding(3)
            .width(Length::Fixed(112.0))
            .height(Length::Fixed(72.0))
            .clip(true)
            .style(theme::settings_theme_thumb(
                Color::TRANSPARENT,
                tokens.accent,
                ring_on,
                tokens.line2,
            ));
        let thumb_btn = button(
            column![
                frame,
                text(tr("Sistema"))
                    .size(12)
                    .font(if ring_on {
                        tokens.font_medium()
                    } else {
                        tokens.font_regular()
                    })
                    .color(if ring_on {
                        tokens.text_primary
                    } else {
                        tokens.text_muted
                    }),
            ]
            .spacing(6)
            .align_x(Alignment::Center),
        )
        .padding(0)
        .style(theme::bare_button)
        .on_press(Message::SelectTheme(
            orbit_core::SYSTEM_THEME_ID.to_string(),
        ));
        thumb_btn.into()
    }

    fn view_agent_picker(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let active_cwd = self
            .active_workspace()
            .map(|w| shorten_cwd(&w.cwd.display().to_string()))
            .unwrap_or_else(|| ".".to_string());

        let available_count = self
            .detected_agents
            .iter()
            .filter(|a| a.is_available())
            .count()
            + self
                .custom_agent_paths
                .iter()
                .filter(|(_, p)| p.is_some())
                .count();

        let header = row![
            container(icons::icon(Icon::Agent, 16.0, tokens.accent))
                .padding(6)
                .style(theme::brand_badge),
            column![
                text(tr("Novo agente"))
                    .size(18)
                    .font(tokens.font_semibold())
                    .color(tokens.text_primary),
                text(trf(
                    "Diretório de trabalho: {path}",
                    &[("path", &active_cwd)]
                ))
                .size(11)
                .font(FONT_REGULAR)
                .color(tokens.text_muted),
            ]
            .spacing(2),
            horizontal_space(),
            button(
                row![
                    icons::icon(Icon::Refresh, 12.0, tokens.text_secondary),
                    ui_text(tr("Reescanear"), tokens).size(11),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([5, 10])
            .style(theme::secondary_button)
            .on_press(Message::RescanAgents),
            button(icons::icon(Icon::Close, 13.0, tokens.text_muted))
                .padding([6, 6])
                .style(theme::icon_ghost_button)
                .on_press(Message::CloseAgentPicker),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut list = column![].spacing(6);
        if available_count == 0 {
            list = list.push(
                container(
                    row![
                        icons::icon(Icon::Alert, 15.0, tokens.warning),
                        ui_text(
                            tr("Nenhum CLI de agente foi encontrado no PATH. Instale claude, codex, gemini ou agy e clique em Reescanear."),
                            tokens,
                        )
                        .size(11)
                        .color(tokens.text_secondary),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([8, 10])
                .width(Length::Fill)
                .style(theme::settings_section_card),
            );
        }

        for (idx, agent) in self.detected_agents.iter().enumerate() {
            let available = agent.is_available();
            let is_selected = available && idx == self.agent_picker_selected;
            let dot_color = if available {
                tokens.success
            } else {
                tokens.text_muted
            };

            let path_label = agent
                .short_path()
                .unwrap_or_else(|| tr("Não encontrado no PATH").to_string());
            let availability_badge = if available {
                container(text(tr("Disponível")).size(10).font(tokens.font_medium()))
                    .padding([2, 7])
                    .style(theme::status_badge(tokens.success))
            } else {
                container(ui_text(tr("Ausente"), tokens).size(10))
                    .padding([2, 7])
                    .style(theme::status_badge(tokens.text_muted))
            };

            let title_line = row![
                status_dot(dot_color, 7.0),
                text(&agent.name)
                    .size(13)
                    .font(if available {
                        tokens.font_medium()
                    } else {
                        tokens.font_regular()
                    })
                    .color(if available {
                        tokens.text_primary
                    } else {
                        tokens.text_muted
                    }),
                container(text(&agent.binary).size(10).font(FONT_REGULAR))
                    .padding([1, 6])
                    .style(theme::shortcut_badge),
                horizontal_space(),
                availability_badge,
            ]
            .spacing(8)
            .align_y(Alignment::Center);

            let detail_line = text(path_label)
                .size(11)
                .font(FONT_REGULAR)
                .color(tokens.text_muted);

            let mut item_btn = button(column![title_line, detail_line].spacing(4))
                .width(Length::Fill)
                .padding([10, 12])
                .style(theme::agent_picker_item_button(is_selected, available));

            if available {
                item_btn = item_btn.on_press(Message::LaunchAgent(agent.kind));
            }

            list = list.push(item_btn);
        }

        let builtin_count = self.detected_agents.len();
        for (offset, (agent, path)) in self.custom_agent_paths.iter().enumerate() {
            let available = path.is_some();
            let is_selected = available && builtin_count + offset == self.agent_picker_selected;
            let program = agent.program_and_args().map(|(p, _)| p).unwrap_or_default();
            let title_line = row![
                status_dot(
                    if available {
                        tokens.success
                    } else {
                        tokens.text_muted
                    },
                    7.0
                ),
                text(&agent.name)
                    .size(13)
                    .font(tokens.font_medium())
                    .color(if available {
                        tokens.text_primary
                    } else {
                        tokens.text_muted
                    }),
                container(text(program).size(10).font(FONT_REGULAR))
                    .padding([1, 6])
                    .style(theme::shortcut_badge),
                horizontal_space(),
                container(ui_text(tr("Personalizado"), tokens).size(10))
                    .padding([2, 7])
                    .style(theme::status_badge(tokens.text_muted)),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            let detail = text(if available {
                agent.command.clone()
            } else {
                tr("Programa não encontrado").to_string()
            })
            .size(11)
            .font(FONT_REGULAR)
            .color(tokens.text_muted);
            let mut item_btn = button(column![title_line, detail].spacing(4))
                .width(Length::Fill)
                .padding([10, 12])
                .style(theme::agent_picker_item_button(is_selected, available));
            if available {
                item_btn = item_btn.on_press(Message::LaunchCustomAgent(agent.id.clone()));
            }
            list = list.push(item_btn);
        }

        let footer = row![
            ui_text(tr("Setas: Navegar"), tokens)
                .size(11)
                .color(tokens.text_muted),
            ui_text(tr("Enter: Abrir"), tokens)
                .size(11)
                .color(tokens.text_muted),
            ui_text(tr("R: Reescanear"), tokens)
                .size(11)
                .color(tokens.text_muted),
            ui_text("W: Worktree", tokens)
                .size(11)
                .color(tokens.text_muted),
            ui_text(tr("Esc: Fechar"), tokens)
                .size(11)
                .color(tokens.text_muted),
            horizontal_space(),
            ui_text(
                trf(
                    "{available}/{total} detectados",
                    &[
                        ("available", &available_count),
                        (
                            "total",
                            &(self.detected_agents.len() + self.custom_agent_paths.len()),
                        ),
                    ],
                ),
                tokens,
            )
            .size(11)
            .color(tokens.text_muted),
        ]
        .spacing(12)
        .align_y(Alignment::Center);

        let card = container(
            column![
                header,
                horizontal_rule(1).style(theme::subtle_rule),
                list,
                self.view_agent_isolation_toggle(),
                horizontal_rule(1).style(theme::subtle_rule),
                footer,
            ]
            .spacing(10),
        )
        .padding(16)
        .width(Length::Fixed(560.0))
        .style(theme::palette_card);

        mouse_area(card).on_press(Message::Noop).into()
    }

    fn view_agent_notifications(&self) -> Option<Element<'_, Message>> {
        let tokens = self.active_tokens;
        let mut pending: Vec<(SessionId, String, Option<String>)> = Vec::new();
        // O painel em foco ja esta diante do usuario: avisar que ele "aguarda entrada" a cada
        // pausa na digitacao so faria o aviso aparecer e sumir enquanto se digita.
        let in_view = self
            .window_focused
            .then(|| self.active_session_id())
            .flatten();
        for ws in &self.workspaces {
            for session in &ws.sessions {
                if Some(session.id) == in_view {
                    continue;
                }
                if let Some(tracker) = self.agent_trackers.get(&session.id) {
                    if tracker.has_pending_notification() {
                        let ws_label = (ws.id != self.active_workspace).then(|| ws.name.clone());
                        let title = self.session_display_title(session.id, &session.title);
                        pending.push((session.id, title, ws_label));
                    }
                }
            }
        }

        if pending.is_empty() {
            return None;
        }

        // Cartoes flutuantes no canto, como avisos de sistema: fundo elevado, sombra e
        // um ponto de estado, em vez de uma faixa amarela ocupando a largura toda.
        let mut stack_col = column![].spacing(8).width(Length::Fixed(NOTICE_CARD_WIDTH));
        let visible_limit = 3;
        let extra = pending.len().saturating_sub(visible_limit);

        for (session_id, title, ws_label) in pending.into_iter().take(visible_limit) {
            let dot_color = if self.pulse_phase {
                tokens.warning
            } else {
                Color::from_rgba(tokens.warning.r, tokens.warning.g, tokens.warning.b, 0.45)
            };
            let detail = match ws_label {
                Some(ws_name) => trf(
                    "Aguardando sua resposta em {workspace}",
                    &[("workspace", &ws_name)],
                ),
                None => tr("Aguardando sua resposta").to_string(),
            };
            let agent_icon = self
                .session_active_agent(session_id)
                .map_or(Icon::Agent, icons::agent_icon);

            let badge = container(icons::icon(agent_icon, 16.0, tokens.warning))
                .center_x(Length::Fixed(32.0))
                .center_y(Length::Fixed(32.0))
                .style(theme::notice_card_badge);
            let card_row = row![
                stack![
                    badge,
                    column![
                        Space::new(Length::Shrink, Length::Fixed(1.0)),
                        row![
                            Space::new(Length::Fixed(24.0), Length::Shrink),
                            status_dot(dot_color, 8.0)
                        ],
                    ],
                ],
                column![
                    text(truncate_single_line(&title, 32))
                        .size(theme::type_scale::BODY)
                        .font(tokens.font_medium())
                        .color(tokens.text_primary)
                        .wrapping(Wrapping::None),
                    text(detail)
                        .size(theme::type_scale::META)
                        .font(tokens.font_regular())
                        .color(tokens.text_muted)
                        .wrapping(Wrapping::None),
                ]
                .spacing(2)
                .width(Length::Fill),
                button(
                    text(tr("Abrir"))
                        .size(theme::type_scale::META)
                        .font(tokens.font_medium())
                )
                .padding([5, 12])
                .style(theme::secondary_button)
                .on_press(Message::FocusAgentNotification(session_id)),
                button(icons::icon(Icon::Close, 12.0, tokens.text_muted))
                    .padding([5, 5])
                    .style(theme::icon_ghost_button)
                    .on_press(Message::DismissAgentNotification(session_id)),
            ]
            .spacing(10)
            .align_y(Alignment::Center);

            stack_col = stack_col.push(
                container(card_row)
                    .padding([10, 12])
                    .width(Length::Fill)
                    .style(theme::notice_card),
            );
        }

        if extra > 0 {
            stack_col = stack_col.push(
                container(
                    ui_text(
                        trf(
                            "+{extra} outro(s) agente(s) aguardando entrada",
                            &[("extra", &extra)],
                        ),
                        tokens,
                    )
                    .size(theme::type_scale::META)
                    .color(tokens.text_secondary),
                )
                .padding([6, 12])
                .width(Length::Fill)
                .style(theme::notice_card),
            );
        }

        Some(
            // Abaixo da faixa de titulo dos paineis, para nao cobrir o nome do painel.
            row![horizontal_space(), stack_col]
                .padding(Padding {
                    top: 40.0,
                    right: 16.0,
                    bottom: 0.0,
                    left: 16.0,
                })
                .width(Length::Fill)
                .into(),
        )
    }

    fn handle_shortcut(&mut self, shortcut: AppShortcut) -> Task<Message> {
        // Ctrl+Shift+setas e F2 sao teclas de edicao dentro da paleta, do compositor e de
        // outros campos abertos: la nao mexem no split nem no titulo da aba.
        if shortcut.is_text_editing_conflict() && self.input_overlay_active() {
            return Task::none();
        }
        if let Some(task) = self.floating_shortcut(shortcut) {
            return task;
        }
        match shortcut {
            AppShortcut::ToggleCommandPalette => {
                self.refresh_ssh_targets();
                self.agent_picker_open = false;
                self.close_settings();
                self.clear_theme_preview();
                if !self.palette.is_open() {
                    self.reload_snippets(true);
                }
                if self.palette.toggle() {
                    self.sync_terminal_focus();
                    let index = self.index_palette_files();
                    return Task::batch([text_input::focus(self.palette.input_id()), index]);
                }
                self.sync_terminal_focus();
                Task::none()
            }
            AppShortcut::ToggleSettings => {
                if self.settings_open {
                    self.close_settings();
                    Task::none()
                } else {
                    self.open_settings()
                }
            }
            AppShortcut::ToggleSidebar => {
                self.sidebar_visible = !self.sidebar_visible;
                Task::none()
            }
            AppShortcut::ToggleInspector => {
                self.inspector_visible = !self.inspector_visible;
                Task::none()
            }
            AppShortcut::AgentVoice => {
                self.voice_shortcut();
                Task::none()
            }
            AppShortcut::OpenAgentPicker => {
                if self.agent_picker_open {
                    self.agent_picker_open = false;
                    self.sync_terminal_focus();
                } else {
                    self.open_agent_picker();
                }
                Task::none()
            }
            AppShortcut::NewTab => self.execute_command(Command::NewTab),
            AppShortcut::ReopenClosed => self.execute_command(Command::ReopenClosed),
            AppShortcut::ClosePane => self.execute_command(Command::ClosePane),
            AppShortcut::SplitVertical => self.execute_command(Command::SplitVertical),
            AppShortcut::SplitHorizontal => self.execute_command(Command::SplitHorizontal),
            AppShortcut::NextTab => self.execute_command(Command::NextTab),
            AppShortcut::PrevTab => self.execute_command(Command::PrevTab),
            AppShortcut::ToggleBlocksMode => self.execute_command(Command::ToggleBlocksMode),
            AppShortcut::ResizePane(step) => {
                let resized = self
                    .active_tabs_mut()
                    .and_then(TabManager::active_tab_mut)
                    .is_some_and(|tab| tab.resize_focused(step));
                if resized {
                    self.persist_state();
                }
                Task::none()
            }
            AppShortcut::RenameTab => self.execute_command(Command::RenameTab),
            AppShortcut::SelectPrevBlock => {
                if self.active_effective_blocks_mode() {
                    return self.execute_command(Command::SelectPrevBlock);
                }
                Task::none()
            }
            AppShortcut::SelectNextBlock => {
                if self.active_effective_blocks_mode() {
                    return self.execute_command(Command::SelectNextBlock);
                }
                Task::none()
            }
            AppShortcut::QuickOpenFile => self.toggle_file_finder(),
            AppShortcut::OpenFileDialog => self.trigger_open_file_dialog(),
            AppShortcut::SaveFile => {
                if self.notes.is_open() && self.notes.is_editing() {
                    if let Err(err) = self.notes.save_active_note(&self.config.vaults) {
                        self.notes.error = Some(err);
                    }
                } else {
                    return self.save_active_editor();
                }
                Task::none()
            }
            AppShortcut::FindInFile => {
                if self.active_editor().is_some() {
                    self.open_find_in_active_editor()
                } else if self
                    .active_session_id()
                    .and_then(|id| self.terminals.get(&id))
                    .is_some_and(|t| !t.is_alt_screen())
                {
                    // Na tela alternativa o Ctrl+F ja foi para o PTY (pagina-abaixo).
                    self.open_terminal_search()
                } else {
                    Task::none()
                }
            }
            AppShortcut::FindInTerminal => {
                let alt_screen = self.active_editor().is_none()
                    && self
                        .active_session_id()
                        .and_then(|id| self.terminals.get(&id))
                        .is_some_and(|t| t.is_alt_screen());
                if alt_screen {
                    self.open_terminal_search()
                } else {
                    self.execute_command(Command::GlobalSearch)
                }
            }
            AppShortcut::ToggleComposer => {
                let Some(session) = self.active_session_id().filter(|id| {
                    self.active_file_id().is_none() && self.terminals.contains_key(id)
                }) else {
                    return Task::none();
                };
                if self.composer.is_open_for(session) {
                    self.composer.close();
                    self.sync_terminal_focus();
                    Task::none()
                } else {
                    self.composer.open(session);
                    let root = self
                        .session_ref(session)
                        .map(|s| s.cwd.clone())
                        .filter(|p| p.is_dir())
                        .or_else(|| self.active_workspace_root());
                    if let Some(root) = root {
                        self.composer.load_files(&root);
                    }
                    self.sync_terminal_focus();
                    focus_code_editor()
                }
            }
            AppShortcut::ToggleNotes => self.execute_command(Command::ToggleNotes),
            AppShortcut::ToggleProcesses => self.execute_command(Command::ToggleProcesses),
            AppShortcut::ToggleGit => self.execute_command(Command::ToggleGit),
            AppShortcut::ToggleAgentFlow => self.toggle_agent_flow(),
            AppShortcut::QuickSelect => {
                self.toggle_quick_select();
                Task::none()
            }
            AppShortcut::HistorySearch => {
                if self.active_effective_blocks_mode() {
                    return self.execute_command(Command::HistorySearch);
                }
                Task::none()
            }
            AppShortcut::ToggleBrowser => self.execute_command(Command::ToggleBrowser),
            AppShortcut::SelectTab(index) => {
                if let Some(tabs) = self.active_tabs_mut() {
                    tabs.select_tab_index(index);
                }
                self.sync_active_tool_tab();
                self.acknowledge_focused_agent();
                self.sync_terminal_focus();
                self.persist_state();
                Task::none()
            }
        }
    }

    fn execute_command(&mut self, command: Command) -> Task<Message> {
        let file_target = self.palette.file_action_target().cloned();
        if self.palette.is_open() {
            self.palette.close();
        }
        if !matches!(command, Command::SelectTheme(_)) {
            self.clear_theme_preview();
        }

        let mut task = Task::none();
        match command {
            Command::NewTab => self.open_new_tab(SessionKind::Shell),
            Command::ReopenClosed => task = self.reopen_closed(),
            Command::OpenAgentPicker => self.open_agent_picker(),
            Command::ToggleAgentInbox => self.toggle_agent_inbox(),
            Command::LaunchAgent(kind) => self.launch_agent(kind),
            Command::ConnectSsh(name) => self.connect_ssh(&name),
            Command::LaunchCustomAgent(id) => self.launch_custom_agent(&id),
            Command::RescanAgents => self.rescan_agents(),
            Command::CompactAgentContext => self.compact_agent_context(),
            Command::ShowAgentRun => return self.open_agent_run(),
            Command::ToggleAgentFlow => return self.toggle_agent_flow(),
            Command::AgentVoice => self.voice_from_palette(),
            Command::AgentDictateAgy => self.agy_dictate(),
            Command::MicrophoneSettings => self.open_microphone_settings(),
            Command::ClosePane => self.close_focused_pane(),
            Command::SplitVertical => self.split_active_pane(pane_grid::Axis::Vertical),
            Command::AgentGrid => self.open_agent_grid(),
            Command::SplitTabIntoTabs => self.split_active_tab_into_tabs(),
            Command::SplitHorizontal => self.split_active_pane(pane_grid::Axis::Horizontal),
            Command::NextTab => {
                if let Some(tabs) = self.active_tabs_mut() {
                    tabs.next_tab();
                }
                self.sync_active_tool_tab();
                self.acknowledge_focused_agent();
                self.persist_state();
            }
            Command::PrevTab => {
                if let Some(tabs) = self.active_tabs_mut() {
                    tabs.prev_tab();
                }
                self.sync_active_tool_tab();
                self.acknowledge_focused_agent();
                self.persist_state();
            }
            Command::MoveTabToWindow => return self.move_active_tab_to_window(),
            Command::ToggleFloatingPanel => return self.toggle_floating_panel(),
            Command::FocusNextPane => {
                if let Some(tabs) = self.active_tabs_mut() {
                    tabs.focus_next_pane();
                }
                self.acknowledge_focused_agent();
                self.persist_state();
            }
            Command::ToggleBlocksMode => self.toggle_blocks_mode(),
            Command::ShareTabByLink => return self.share_active_tab_by_link(),
            Command::StopSharingTab => return self.stop_sharing_active_tab(),
            Command::EnableShellBlocksHere => self.enable_shell_blocks_here(),
            Command::SelectPrevBlock => {
                if let Some(sid) = self.active_session_id() {
                    self.block_notice = None;
                    if let Some(term) = self.terminals.get_mut(&sid) {
                        term.select_prev_block();
                    }
                }
            }
            Command::ToggleBlockBookmark => {
                if let Some((sid, bid)) = self.active_selected_block_ids() {
                    self.toggle_block_bookmark(sid, bid);
                }
            }
            Command::SelectPrevBookmarkedBlock | Command::SelectNextBookmarkedBlock => {
                let older = command == Command::SelectPrevBookmarkedBlock;
                if let Some(sid) = self.active_session_id() {
                    let found = self
                        .terminals
                        .get_mut(&sid)
                        .is_some_and(|term| term.select_bookmarked_block(older));
                    self.block_notice = (!found).then(|| {
                        tr("Nenhum bloco favorito nesta aba. Marque um pela estrela na barra do bloco.")
                            .to_string()
                    });
                }
            }
            Command::SelectNextBlock => {
                if let Some(sid) = self.active_session_id() {
                    self.block_notice = None;
                    if let Some(term) = self.terminals.get_mut(&sid) {
                        term.select_next_block();
                    }
                }
            }
            Command::CopyBlockCmd => {
                if let Some((sid, bid)) = self.active_selected_block_ids() {
                    task = self.copy_block_command(sid, bid);
                }
            }
            Command::CopyBlockOutput => {
                if let Some((sid, bid)) = self.active_selected_block_ids() {
                    task = self.copy_block_output(sid, bid);
                }
            }
            Command::FilterBlockOutput => {
                if let Some((sid, bid)) = self.active_selected_block_ids() {
                    task = self.open_block_filter(sid, bid);
                } else {
                    self.block_notice = Some(tr("Selecione um bloco primeiro").to_string());
                }
            }
            Command::CopyBlockMarkdown | Command::CopyBlockMarkdownRaw => {
                let mask = command == Command::CopyBlockMarkdown;
                if let Some((sid, bid)) = self.active_selected_block_ids() {
                    task = self.copy_block_markdown(sid, bid, mask);
                } else {
                    self.block_notice = Some(tr("Selecione um bloco primeiro").to_string());
                }
            }
            Command::OpenBlockOutputInEditor => {
                if let Some((sid, bid)) = self.active_selected_block_ids() {
                    task = self.open_block_output_in_editor(sid, bid);
                } else {
                    self.block_notice = Some(tr("Selecione um bloco primeiro").to_string());
                }
            }
            Command::OpenSelectionInEditor => {
                task = self.open_selection_in_editor();
            }
            Command::ExplainBlockError => {
                let target = self.active_selected_block_ids().or_else(|| {
                    let sid = self.active_session_id()?;
                    let block = self
                        .terminals
                        .get(&sid)?
                        .blocks()
                        .blocks()
                        .iter()
                        .rev()
                        .find(|b| b.exit_code.is_some_and(|c| c != 0))?;
                    Some((sid, block.id))
                });
                match target {
                    Some((sid, bid)) => task = self.explain_block_error(sid, bid),
                    None => {
                        self.block_notice = Some(tr("Nenhum bloco com erro para explicar").into())
                    }
                }
            }
            Command::AiGenerateShell => task = self.open_generate_command(),
            Command::RerunBlock => {
                if let Some((sid, bid)) = self.active_selected_block_ids() {
                    self.rerun_block(sid, bid);
                }
            }
            Command::ClearTerminal => self.clear_active_terminal(),
            Command::SendInterrupt => self.send_interrupt_to_active(),
            Command::ToggleBroadcastInput => self.toggle_broadcast_input(),
            Command::ToggleHideSecrets => {
                let on = !self.config.hide_secrets_on_screen;
                self.config.hide_secrets_on_screen = on;
                self.persist_config();
                self.apply_config_live(false);
                self.block_notice = Some(
                    if on {
                        tr("Segredos ocultos na tela")
                    } else {
                        tr("Segredos visíveis na tela")
                    }
                    .to_string(),
                );
            }
            Command::NewWorkspace => {
                task = self.open_new_workspace_form();
            }
            Command::OpenSettings => task = self.open_settings(),
            Command::OpenFirstRun => self.open_first_run(),
            Command::SelectTheme(theme_id) => self.select_theme(&theme_id),
            Command::ThemeFromImage => {
                task = self.update(Message::BackgroundImage(
                    BackgroundImageMessage::PickThemeImage,
                ));
            }
            Command::QuickOpenFile => task = self.toggle_file_finder(),
            Command::OpenFileDialog => task = self.trigger_open_file_dialog(),
            Command::SaveFile => task = self.save_active_editor(),
            Command::FindInFile => task = self.open_find_in_active_editor(),
            Command::ToggleGitBlame => {
                let on = self.git_blame.toggle();
                self.block_notice = Some(
                    if on {
                        tr("Git Blame ligado")
                    } else {
                        tr("Git Blame desligado")
                    }
                    .to_string(),
                );
                task = self.refresh_git_blame();
            }
            Command::ToggleSidebar => {
                self.sidebar_visible = !self.sidebar_visible;
            }
            Command::ToggleInspector => {
                self.inspector_visible = !self.inspector_visible;
            }
            Command::ToggleFocusMode => self.toggle_focus_mode(),
            Command::ToggleExplorer => {
                if self.active_activity == ActivityItem::Files {
                    self.sidebar_visible = !self.sidebar_visible;
                } else {
                    self.active_activity = ActivityItem::Files;
                    self.sidebar_visible = true;
                }
                if !self.explorer.is_open() {
                    self.explorer.toggle();
                }
                self.persist_state();
            }
            Command::ToggleNotes => {
                self.active_activity = ActivityItem::Notes;
                self.open_tool_tab(ToolTabKind::Notes);
                self.notes.set_open(true);
                self.notes.rescan(&self.config.vaults);
                self.persist_state();
            }
            Command::ToggleBrowser => {
                self.active_activity = ActivityItem::Browser;
                self.open_tool_tab(ToolTabKind::Browser);
                task = text_input::focus(text_input::Id::new("orbit-browser-address-input"));
            }
            Command::ToggleProcesses => {
                if self.processes.is_open() {
                    self.processes.close();
                } else {
                    let roots = self.process_roots();
                    self.processes.open(roots);
                    task = text_input::focus(text_input::Id::new("orbit-processes-search"));
                }
            }
            Command::RenameTab => return self.start_tab_rename(),
            Command::OpenGitArea => {
                if self.active_activity == ActivityItem::Git && self.git_tab_active() {
                    return Task::none();
                }
                return self.handle_activity_select(ActivityItem::Git);
            }
            Command::ToggleGit => {
                if self.git.is_open() {
                    self.git.close();
                } else {
                    let cwd = self
                        .active_live_cwd()
                        .or_else(|| self.active_workspace_root());
                    self.git
                        .set_collapse_generated(self.config.git_collapse_generated);
                    task = self.git.open(cwd).map(Message::Git);
                }
            }
            Command::HistorySearch => {
                task = self.open_history_search();
            }
            Command::GlobalSearch => {
                task = self.open_global_search();
            }
            Command::ToggleDocker => {
                if self.docker.is_open() {
                    self.docker.close();
                } else {
                    task = Task::batch([
                        self.docker.open().map(Message::Docker),
                        text_input::focus(text_input::Id::new(docker_panel::FILTER_INPUT_ID)),
                    ]);
                }
            }
            Command::AgentOptions => task = self.open_agent_options(None),
            Command::SaveScrollback => {
                task = self.save_scrollback();
            }
            Command::OpenProjectNote => {
                self.open_project_note_in_panel();
            }
            Command::OpenDailyNote => {
                self.open_daily_note_in_panel();
            }
            Command::CreateNote => {
                self.active_activity = ActivityItem::Notes;
                self.open_tool_tab(ToolTabKind::Notes);
                self.notes.set_open(true);
                self.notes.begin_create_note();
                task = text_input::focus(text_input::Id::new("orbit-notes-new-input"));
            }
            Command::RenameTag => {
                task = self.begin_tag_rename();
            }
            Command::OpenProjectLinks => {
                self.open_project_links_modal();
            }
            Command::AzureBoards => {
                let (org, project) = self
                    .active_workspace()
                    .map(|w| (w.azure_devops.org.clone(), w.azure_devops.project.clone()))
                    .unwrap_or_default();
                task = self.azure.open(&org, &project).map(Message::Azure);
            }
            Command::ReloadLinkRules => {
                self.reload_link_rules_from_disk();
            }
            Command::CheckForUpdates => {
                task = Self::update_check_task(true);
            }
            Command::OpenProjectLink { url, .. } => {
                let external = self.modifiers.shift();
                self.open_web_url(&url, external);
            }
            Command::RunSnippet { name } => {
                task = self.start_snippet(&name);
            }
            Command::EditSnippets => {
                let path = self.snippets_path();
                match orbit_core::snippets::ensure_file(&path) {
                    Ok(()) => task = self.open_file_in_active_workspace(path, None, None),
                    Err(err) => {
                        self.block_notice = Some(trf(
                            "Não foi possível criar snippets.toml: {err}",
                            &[("err", &err)],
                        ));
                    }
                }
            }
            Command::SaveLaunchConfig => task = self.save_launch_config(),
            Command::EditLaunchConfigs => task = self.edit_launch_configs(),
            Command::ActivateEnvProfile { name } => {
                self.block_notice = Some(self.activate_env_profile(name));
            }
            Command::OpenEnvSettings => {
                // O cartão de variáveis é o último de Agentes.
                task = Task::batch([
                    self.open_settings(),
                    scrollable::snap_to(
                        scrollable::Id::new(SETTINGS_BODY_SCROLL),
                        scrollable::RelativeOffset::END,
                    ),
                ]);
                self.settings_section = SettingsSection::Agents;
            }
            Command::OpenLaunchConfig { name } => self.open_launch_config(&name),
            Command::RunProjectTask { name, command } => {
                self.run_project_task(&name, &command);
            }
            Command::OpenWorkspaceFile { path, line } => {
                task = self.open_file_in_active_workspace(path, line, None);
            }
            Command::FileAction(action) => {
                if let Some(target) = file_target {
                    task = self.run_palette_file_action(action, target);
                }
            }
            Command::OpenFolderInExternalEditor(editor) => {
                if let Some(folder) = self
                    .active_live_cwd()
                    .or_else(|| self.active_workspace_root())
                {
                    self.open_in_external_editor(editor, &folder, None);
                }
            }
        }

        self.sync_terminal_focus();
        task
    }

    /// PTYs vivos (shells e agentes) com o titulo da aba, na ordem de criacao da sessao.
    fn process_roots(&self) -> Vec<process_panel::RootSpec> {
        let mut roots: Vec<_> = self
            .ptys
            .iter()
            .filter_map(|(sid, pty)| {
                let pid = pty.pid()?;
                let session = self.session_ref(*sid)?;
                Some((session.created_at, *sid, session.title.clone(), pid))
            })
            .collect();
        roots.sort_by_key(|(created, sid, _, _)| (*created, *sid));
        roots
            .into_iter()
            .map(|(_, sid, title, pid)| (sid, title, pid))
            .collect()
    }

    /// `true` quando o compositor esta aberto para o terminal exibido agora.
    fn composer_active(&self) -> bool {
        self.active_file_id().is_none()
            && self
                .active_session_id()
                .is_some_and(|id| self.composer.is_open_for(id))
    }

    /// Abre (ou fecha) a busca global do workspace ativo.
    fn open_global_search(&mut self) -> Task<Message> {
        if self.global.is_open() {
            self.global.close();
            self.sync_terminal_focus();
            return Task::none();
        }
        let Some(ws) = self.active_workspace() else {
            return Task::none();
        };
        let name = ws.name.clone();
        let root = Some(ws.cwd.clone()).filter(|p| p.is_dir());
        let blocks: Vec<global_search::BlockDoc> = ws
            .sessions
            .iter()
            .filter_map(|s| {
                let term = self.terminals.get(&s.id)?;
                let tab = self.session_display_title(s.id, &s.title);
                Some(
                    term.blocks()
                        .blocks()
                        .iter()
                        .filter(|b| !b.command.trim().is_empty())
                        .map(|b| global_search::BlockDoc::from_block(s.id, &tab, b))
                        .collect::<Vec<_>>(),
                )
            })
            .flatten()
            .collect();
        if self.notes.index().notes().is_empty() && !self.config.vaults.is_empty() {
            self.notes.rescan(&self.config.vaults);
        }
        let notes = self.notes.index().clone();
        self.palette.close();
        self.history.close();
        self.agent_picker_open = false;
        let task = self.global.open(name, root, notes, blocks);
        self.sync_terminal_focus();
        task.map(Message::Global)
    }

    /// Abre (ou fecha) o histórico de comandos do workspace para o terminal focado.
    fn open_history_search(&mut self) -> Task<Message> {
        if self.history.is_open() {
            self.history.close();
            self.sync_terminal_focus();
            return Task::none();
        }
        let Some(target) = self
            .active_session_id()
            .filter(|id| self.active_file_id().is_none() && self.terminals.contains_key(id))
        else {
            return Task::none();
        };
        let Some(ws) = self.active_workspace() else {
            return Task::none();
        };
        let name = ws.name.clone();
        let saved = command_history::load(&command_history::history_path(
            self.storage.config_dir(),
            ws.id,
        ));
        let live = ws
            .sessions
            .iter()
            .filter_map(|s| self.terminals.get(&s.id))
            .flat_map(|t| t.blocks().blocks())
            .filter_map(command_history::HistoryRecord::from_block);
        let entries = history_search::collect_records(saved.into_iter().chain(live));
        self.palette.close();
        self.agent_picker_open = false;
        let task = self.history.open(target, name, entries);
        self.sync_terminal_focus();
        task
    }

    /// Mostra o WebView embutido so com a aba do navegador na tela e nada do Orbit por cima
    /// (ele e uma janela nativa e desenharia sobre a paleta, as configuracoes etc.).
    pub fn sync_embedded_browser(&mut self) {
        if !self.native_browser.is_embedded() {
            return;
        }
        let tab_visible = self
            .active_tab()
            .and_then(TerminalTab::tool_kind)
            .is_some_and(|kind| kind == ToolTabKind::Browser);
        let visible = tab_visible
            && self.browser.current_url().is_some()
            && !self.input_overlay_active()
            && !self.agent_inbox_open;
        self.native_browser.set_embedded_visible(visible);
    }

    /// F2: edicao inline do titulo da aba de terminal ativa, comecando pelo titulo atual.
    fn start_tab_rename(&mut self) -> Task<Message> {
        let Some(tab) = self
            .active_tab()
            .filter(|tab| tab.terminal_parts().is_some())
        else {
            return Task::none();
        };
        let current = self.tab_display_title(tab);
        self.tab_rename = Some((tab.id, current));
        self.sync_terminal_focus();
        let id = text_input::Id::new(TAB_RENAME_INPUT_ID);
        Task::batch([text_input::focus(id.clone()), text_input::select_all(id)])
    }

    fn input_overlay_active(&self) -> bool {
        self.tab_rename.is_some()
            || self.palette.is_open()
            || self.composer_active()
            || self.file_finder.is_open()
            || self.explorer.has_inline_action()
            || self.notes.creating_note
            || (self.notes.is_open() && self.notes.is_editing())
            || self.pending_close.is_some()
            || self.pending_dirty_close.is_some()
            || self.pending_link_open.is_some()
            || self.pending_paste.is_some()
            || self.first_run_open
            || self.peek.is_open()
            || self.agent_picker_open
            || self.settings_open
            || self.processes.is_open()
            || self.agent_run.is_some()
            || self.history.is_open()
            || self.block_filter.is_open()
            || self.global.is_open()
            || self.docker.is_open()
            || self.azure.is_open()
            || self.project_links_open
            || self.new_workspace_form_open
            || self.block_ai.is_open()
            || self.snippet_runner.is_open()
            || self.tab_switcher.is_visible()
    }

    fn open_settings(&mut self) -> Task<Message> {
        self.settings_section = SettingsSection::Appearance;
        if self.palette.is_open() {
            self.palette.close();
        }
        self.clear_theme_preview();
        self.agent_picker_open = false;
        self.new_workspace_form_open = false;
        self.reload_themes_from_disk();
        let active_theme = self
            .theme_catalog
            .resolve_or_default(self.base_theme_id())
            .clone();
        self.theme_editor.sync_to_theme(&active_theme);
        self.settings_font_input = self.config.font_family.clone();
        self.settings_shell_input = self.config.default_shell.clone().unwrap_or_default();
        self.settings_vault_input.clear();
        self.settings_vault_error = None;
        self.settings_query.clear();
        self.settings_open = true;
        self.sync_terminal_focus();
        text_input::focus(text_input::Id::new(settings_ui::SEARCH_INPUT_ID))
    }

    fn close_settings(&mut self) {
        if !self.settings_open && !self.theme_editor.is_open() {
            return;
        }
        self.settings_open = false;
        self.shortcut_recording = None;
        self.shortcut_notice = None;
        self.theme_compare.reset();
        let saved_theme = self
            .theme_catalog
            .resolve_or_default(self.base_theme_id())
            .clone();
        self.theme_editor.close_and_discard(&saved_theme);
        self.preview_theme_id = None;
        self.sync_active_theme_live();
        self.sync_terminal_focus();
    }

    fn select_system_theme(&mut self) {
        let changed = !self.config.theme.is_system();
        self.config.theme = ThemeSelection::system();
        self.os_dark = orbit_core::system_prefers_dark();
        self.preview_theme_id = None;
        let resolved = self
            .theme_catalog
            .resolve_or_default(self.base_theme_id())
            .clone();
        self.theme_editor.sync_to_theme(&resolved);
        self.sync_active_theme_live();
        if changed {
            self.persist_config();
        }
    }

    /// Seleciona um tema e lembra o anterior para o botao "Comparar".
    fn select_theme(&mut self, theme_id: &str) {
        let before = self.base_theme_id().to_string();
        self.apply_theme_selection(theme_id);
        if self.base_theme_id() != before {
            self.theme_compare.remember_previous(&before);
        }
    }

    fn apply_theme_selection(&mut self, theme_id: &str) {
        if theme_id == orbit_core::SYSTEM_THEME_ID {
            self.select_system_theme();
            return;
        }
        let resolved = self.theme_catalog.resolve_or_default(theme_id).clone();
        let next = ThemeSelection::new(&resolved.id);
        let changed = self.config.theme != next;
        self.config.theme = next;
        self.preview_theme_id = None;
        self.theme_editor.sync_to_theme(&resolved);
        self.sync_active_theme_live();
        if changed {
            self.persist_config();
        }
    }

    fn clear_theme_preview(&mut self) {
        if self.preview_theme_id.take().is_some() {
            self.sync_active_theme_live();
        }
    }

    fn sync_palette_theme_preview(&mut self) {
        match self.palette.selected_command() {
            Some(Command::SelectTheme(theme_id)) => {
                if self.preview_theme_id.as_deref() != Some(theme_id.as_str()) {
                    self.preview_theme_id = Some(theme_id);
                    self.sync_active_theme_live();
                }
            }
            _ => {
                self.clear_theme_preview();
            }
        }
    }

    /// Re-read `config.toml` after an external edit. Invalid files keep the running config and
    /// show a notice with the offending line.
    fn reload_config_from_disk(&mut self) {
        use orbit_core::config_reload::{evaluate_reload, ReloadOutcome};
        let raw = match std::fs::read_to_string(self.storage.config_path()) {
            Ok(raw) => raw,
            Err(_) => return,
        };
        let outcome = evaluate_reload(&raw, &self.config);
        config_reload_notice(
            &outcome,
            &mut self.block_notice,
            &mut self.config_error_notice,
        );
        if let ReloadOutcome::Applied(next) = outcome {
            self.config = *next;
            if self.config.theme.is_system() {
                self.os_dark = orbit_core::system_prefers_dark();
            }
            self.preview_theme_id = None;
            self.apply_config_live(true);
        }
    }

    fn reload_themes_from_disk(&mut self) {
        self.theme_catalog = ThemeCatalog::load_from_dir(self.theme_watcher.themes_dir());
        self.theme_watcher.reset_snapshot();
        self.palette.set_themes(self.theme_catalog.themes());
        if let Some(ref preview_id) = self.preview_theme_id {
            if self.theme_catalog.find(preview_id).is_none() {
                self.preview_theme_id = None;
            }
        }
        let catalog = &self.theme_catalog;
        self.theme_compare.forget(|id| catalog.find(id).is_some());
        if !self.theme_editor.is_dirty() {
            let active = self
                .theme_catalog
                .resolve_or_default(self.base_theme_id())
                .clone();
            self.theme_editor.sync_to_theme(&active);
        }
        self.sync_active_theme_live();
    }

    /// Reload catalog after an in-app theme write and mark the watcher so our own save does not
    /// bounce back as an external change.
    fn reload_themes_after_internal_write(&mut self) {
        self.theme_catalog = ThemeCatalog::load_from_dir(self.theme_watcher.themes_dir());
        self.theme_watcher.mark_internal_write();
        self.palette.set_themes(self.theme_catalog.themes());
    }

    fn handle_theme_editor_message(&mut self, msg: ThemeEditorMessage) -> Task<Message> {
        match msg {
            ThemeEditorMessage::ToggleOpen => {
                let current = self
                    .theme_catalog
                    .resolve_or_default(self.base_theme_id())
                    .clone();
                self.preview_theme_id = None;
                self.theme_editor.toggle_open(&current);
                self.sync_active_theme_live();
            }
            ThemeEditorMessage::HexInputChanged(token, raw) => {
                if self.theme_editor.on_hex_input(token, raw) {
                    self.preview_theme_id = None;
                    self.sync_active_theme_live();
                }
            }
            ThemeEditorMessage::TogglePicker(token) => {
                self.theme_editor.toggle_picker(token);
            }
            ThemeEditorMessage::ClosePicker => {
                self.theme_editor.close_picker();
            }
            ThemeEditorMessage::SelectAnsiToken(token) => {
                self.theme_editor.select_ansi_token(token);
            }
            ThemeEditorMessage::PickerHueChanged(hue) => {
                if self.theme_editor.update_picker_hue(hue) {
                    self.preview_theme_id = None;
                    self.sync_active_theme_live();
                }
            }
            ThemeEditorMessage::PickerSatChanged(sat) => {
                if self.theme_editor.update_picker_sat(sat) {
                    self.preview_theme_id = None;
                    self.sync_active_theme_live();
                }
            }
            ThemeEditorMessage::PickerLightChanged(light) => {
                if self.theme_editor.update_picker_light(light) {
                    self.preview_theme_id = None;
                    self.sync_active_theme_live();
                }
            }
            ThemeEditorMessage::Save => {
                let themes_dir = self.theme_watcher.themes_dir().to_path_buf();
                let target_id = self.theme_editor.draft().source_id().to_string();
                let working = self.theme_editor.draft().working_file().clone();
                match save_user_theme(&themes_dir, &target_id, &working) {
                    Ok(saved) => {
                        self.reload_themes_after_internal_write();
                        self.config.theme = ThemeSelection::new(&saved.id);
                        self.persist_config();
                        self.theme_editor.mark_saved(
                            saved.id,
                            saved.name.clone(),
                            false,
                            trf("Tema \"{name}\" salvo.", &[("name", &saved.name)]),
                        );
                        self.sync_active_theme_live();
                    }
                    Err(err) => {
                        self.theme_editor.set_error(err.to_string());
                    }
                }
            }
            ThemeEditorMessage::BeginSaveAs => {
                self.theme_editor.begin_save_as();
                return text_input::focus(text_input::Id::new("orbit-theme-save-as"));
            }
            ThemeEditorMessage::SaveAsNameChanged(name) => {
                self.theme_editor.set_save_as_name(name);
            }
            ThemeEditorMessage::ConfirmSaveAs => {
                let requested = match self.theme_editor.inline_action() {
                    ThemeEditorInlineAction::SaveAs(name) => name.clone(),
                    _ => return Task::none(),
                };
                let themes_dir = self.theme_watcher.themes_dir().to_path_buf();
                let working = self.theme_editor.draft().working_file().clone();
                match save_as_new_theme(&themes_dir, &working, &requested) {
                    Ok(saved) => {
                        self.reload_themes_after_internal_write();
                        self.config.theme = ThemeSelection::new(&saved.id);
                        self.persist_config();
                        self.theme_editor.mark_saved(
                            saved.id.clone(),
                            saved.name.clone(),
                            false,
                            trf(
                                "Salvo como \"{name}\" ({id}.toml).",
                                &[("name", &saved.name), ("id", &saved.id)],
                            ),
                        );
                        self.sync_active_theme_live();
                    }
                    Err(err) => {
                        self.theme_editor.set_error(err.to_string());
                    }
                }
            }
            ThemeEditorMessage::Duplicate => {
                let themes_dir = self.theme_watcher.themes_dir().to_path_buf();
                let working = self.theme_editor.draft().working_file().clone();
                let existing_names: std::collections::HashSet<String> = self
                    .theme_catalog
                    .themes()
                    .iter()
                    .map(|t| t.name.clone())
                    .collect();
                match duplicate_theme(&themes_dir, &working, None, &existing_names) {
                    Ok(saved) => {
                        self.reload_themes_after_internal_write();
                        self.config.theme = ThemeSelection::new(&saved.id);
                        self.persist_config();
                        self.theme_editor.mark_saved(
                            saved.id.clone(),
                            saved.name.clone(),
                            false,
                            trf("Duplicado como \"{name}\".", &[("name", &saved.name)]),
                        );
                        self.sync_active_theme_live();
                    }
                    Err(err) => {
                        self.theme_editor.set_error(err.to_string());
                    }
                }
            }
            ThemeEditorMessage::BeginRename => {
                self.theme_editor.begin_rename();
                return text_input::focus(text_input::Id::new("orbit-theme-rename"));
            }
            ThemeEditorMessage::RenameNameChanged(name) => {
                self.theme_editor.set_rename_name(name);
            }
            ThemeEditorMessage::ConfirmRename => {
                let new_name = match self.theme_editor.inline_action() {
                    ThemeEditorInlineAction::Rename(name) => name.clone(),
                    _ => return Task::none(),
                };
                let themes_dir = self.theme_watcher.themes_dir().to_path_buf();
                let current_id = self.theme_editor.draft().source_id().to_string();
                let working = self.theme_editor.draft().working_file().clone();
                match rename_user_theme(&themes_dir, &current_id, &working, &new_name) {
                    Ok(saved) => {
                        self.reload_themes_after_internal_write();
                        self.config.theme = ThemeSelection::new(&saved.id);
                        self.persist_config();
                        self.theme_editor.mark_saved(
                            saved.id,
                            saved.name.clone(),
                            false,
                            trf("Renomeado para \"{name}\".", &[("name", &saved.name)]),
                        );
                        self.sync_active_theme_live();
                    }
                    Err(err) => {
                        self.theme_editor.set_error(err.to_string());
                    }
                }
            }
            ThemeEditorMessage::RequestDelete => {
                self.theme_editor.request_delete();
            }
            ThemeEditorMessage::ConfirmDelete => {
                let themes_dir = self.theme_watcher.themes_dir().to_path_buf();
                let target_id = self.theme_editor.draft().source_id().to_string();
                let deleted_name = self.theme_editor.draft().name().to_string();
                match delete_user_theme(&themes_dir, &target_id) {
                    Ok(()) => {
                        self.reload_themes_after_internal_write();
                        let fallback = self
                            .theme_catalog
                            .resolve_or_default(DEFAULT_THEME_ID)
                            .clone();
                        self.config.theme = ThemeSelection::new(&fallback.id);
                        self.persist_config();
                        self.theme_editor.sync_to_theme(&fallback);
                        self.theme_editor.set_info(trf(
                            "Tema \"{deleted_name}\" excluído.",
                            &[("deleted_name", &deleted_name)],
                        ));
                        self.sync_active_theme_live();
                    }
                    Err(err) => {
                        self.theme_editor.set_error(err.to_string());
                    }
                }
            }
            ThemeEditorMessage::CancelInlineAction => {
                self.theme_editor.cancel_inline_action();
            }
            ThemeEditorMessage::Discard => {
                self.theme_editor.discard();
                self.preview_theme_id = None;
                self.sync_active_theme_live();
            }
            ThemeEditorMessage::ResetDefault => {
                if self.theme_editor.draft().source_is_builtin()
                    && !self.theme_editor.draft().is_imported()
                {
                    let default_theme = self
                        .theme_catalog
                        .resolve_or_default(DEFAULT_THEME_ID)
                        .clone();
                    let next = ThemeSelection::new(&default_theme.id);
                    let changed = self.config.theme != next;
                    self.config.theme = next;
                    self.preview_theme_id = None;
                    self.theme_editor.sync_to_theme(&default_theme);
                    self.sync_active_theme_live();
                    if changed {
                        self.persist_config();
                    }
                } else {
                    self.theme_editor.reset_to_default();
                    self.preview_theme_id = None;
                    self.sync_active_theme_live();
                }
            }
            ThemeEditorMessage::ToggleImportPanel => {
                self.theme_editor.toggle_import_panel();
            }
            ThemeEditorMessage::ToggleExportPanel => {
                self.theme_editor.toggle_export_panel();
            }
            ThemeEditorMessage::CloseIoPanel => {
                self.theme_editor.close_io_panel();
            }
            ThemeEditorMessage::PickImportFile => {
                let start_dir = Some(self.theme_watcher.themes_dir().to_path_buf());
                return Task::perform(pick_theme_import_file(start_dir), |path| {
                    Message::ThemeEditor(ThemeEditorMessage::ImportFilePicked(path))
                });
            }
            ThemeEditorMessage::ImportFilePicked(Some(path)) => {
                match import_themes_from_path(&path) {
                    Ok(result) => {
                        if self.theme_editor.handle_import_result(result) {
                            self.preview_theme_id = None;
                            self.sync_active_theme_live();
                        }
                    }
                    Err(err) => {
                        self.theme_editor.set_error(err.to_string());
                    }
                }
            }
            ThemeEditorMessage::ImportFilePicked(None) => {}
            ThemeEditorMessage::ImportPasteAction(action) => {
                self.theme_editor.perform_import_paste_action(action);
            }
            ThemeEditorMessage::ConfirmImportPaste => {
                let raw = self.theme_editor.import_paste_text();
                match import_themes_from_str(&raw, None) {
                    Ok(result) => {
                        if self.theme_editor.handle_import_result(result) {
                            self.preview_theme_id = None;
                            self.sync_active_theme_live();
                        }
                    }
                    Err(err) => {
                        self.theme_editor.set_error(err.to_string());
                    }
                }
            }
            ThemeEditorMessage::SelectImportedScheme(idx) => {
                if self.theme_editor.select_pending_scheme(idx) {
                    self.preview_theme_id = None;
                    self.sync_active_theme_live();
                }
            }
            ThemeEditorMessage::SelectExportFormat(fmt) => {
                self.theme_editor.select_export_format(fmt);
            }
            ThemeEditorMessage::ConfirmExportFile => {
                let fmt = self.theme_editor.export_format();
                let slug = normalize_theme_id(self.theme_editor.draft().name());
                let filename = fmt.suggested_filename(&slug);
                let start_dir = Some(self.theme_watcher.themes_dir().to_path_buf());
                return Task::perform(pick_theme_export_file(start_dir, filename, fmt), |path| {
                    Message::ThemeEditor(ThemeEditorMessage::ExportFilePicked(path))
                });
            }
            ThemeEditorMessage::ExportFilePicked(Some(path)) => {
                let fmt = self.theme_editor.export_format();
                let working = self.theme_editor.draft().working_file();
                match export_theme(working, fmt) {
                    Ok(content) => match std::fs::write(&path, content.as_bytes()) {
                        Ok(()) => {
                            let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("tema");
                            self.theme_editor.close_io_panel();
                            self.theme_editor.set_info(trf(
                                "Tema exportado ({format}) em {fname}.",
                                &[("format", &fmt.label()), ("fname", &fname)],
                            ));
                        }
                        Err(err) => {
                            self.theme_editor
                                .set_error(trf("Erro ao gravar arquivo: {err}", &[("err", &err)]));
                        }
                    },
                    Err(err) => {
                        self.theme_editor
                            .set_error(trf("Erro ao exportar tema: {err}", &[("err", &err)]));
                    }
                }
            }
            ThemeEditorMessage::ExportFilePicked(None) => {}
        }
        Task::none()
    }

    fn spawn_background_decode_task(&mut self) -> Task<Message> {
        let Some((generation, request)) =
            self.background_image.begin_decode(&self.config.background)
        else {
            return Task::none();
        };
        let bg = self.active_tokens.terminal_palette.default_bg;
        let fallback_bg = HexColor::rgb(bg.r, bg.g, bg.b);
        Task::perform(
            decode_background_image_async(generation, request, fallback_bg),
            Message::BackgroundImage,
        )
    }

    fn handle_background_image_message(&mut self, msg: BackgroundImageMessage) -> Task<Message> {
        match msg {
            BackgroundImageMessage::ToggleSection => {
                self.background_image.toggle_section();
            }
            BackgroundImageMessage::PickFile => {
                let start_dir = self
                    .config
                    .background
                    .normalized_path()
                    .and_then(|p| p.parent().map(PathBuf::from))
                    .or_else(|| self.active_workspace().map(|w| w.cwd.clone()));
                return Task::perform(pick_background_image_file(start_dir), |path| {
                    Message::BackgroundImage(BackgroundImageMessage::FilePicked(path))
                });
            }
            BackgroundImageMessage::FilePicked(Some(path)) => {
                self.config.background.path = Some(path);
                self.config.background = self.config.background.clone().sanitized();
                self.persist_config();
                return self.spawn_background_decode_task();
            }
            BackgroundImageMessage::FilePicked(None) => {}
            BackgroundImageMessage::ThemeFromImage => {
                if let Some(path) = self.config.background.normalized_path() {
                    return Task::perform(
                        build_theme_from_image_async(path.to_path_buf()),
                        Message::BackgroundImage,
                    );
                }
            }
            BackgroundImageMessage::PickThemeImage => {
                let start_dir = self
                    .config
                    .background
                    .normalized_path()
                    .and_then(|p| p.parent().map(PathBuf::from))
                    .or_else(|| self.active_workspace().map(|w| w.cwd.clone()));
                return Task::perform(pick_theme_image_file(start_dir), |path| {
                    Message::BackgroundImage(BackgroundImageMessage::ThemeImagePicked(path))
                });
            }
            BackgroundImageMessage::ThemeImagePicked(Some(path)) => {
                return Task::perform(build_theme_from_image_async(path), Message::BackgroundImage);
            }
            BackgroundImageMessage::ThemeImagePicked(None) => {}
            BackgroundImageMessage::ThemeFromImageBuilt(Ok(file)) => {
                let themes_dir = self.theme_watcher.themes_dir().to_path_buf();
                let name = file.name.clone();
                return match save_as_new_theme(&themes_dir, &file, &name) {
                    Ok(saved) => {
                        self.reload_themes_after_internal_write();
                        self.config.theme = ThemeSelection::new(&saved.id);
                        self.persist_config();
                        self.sync_active_theme_live();
                        self.flash_update_notice(&trf(
                            "Tema \"{name}\" criado e aplicado ({id}.toml).",
                            &[("name", &saved.name), ("id", &saved.id)],
                        ))
                    }
                    Err(err) => self.flash_update_notice(&trf(
                        "Não foi possível criar o tema: {err}",
                        &[("err", &err.to_string())],
                    )),
                };
            }
            BackgroundImageMessage::ThemeFromImageBuilt(Err(err)) => {
                return self.flash_update_notice(&trf(
                    "Não foi possível criar o tema: {err}",
                    &[("err", &err)],
                ));
            }
            BackgroundImageMessage::RemoveImage => {
                self.config.background.path = None;
                self.background_image.clear();
                self.apply_config_live(false);
                self.persist_config();
            }
            BackgroundImageMessage::SelectMode(mode) => {
                if self.config.background.mode != mode {
                    self.config.background.mode = mode;
                    self.persist_config();
                    if self.config.background.is_enabled()
                        && self.background_image.needs_redecode_for_mode(mode)
                    {
                        return self.spawn_background_decode_task();
                    }
                }
            }
            BackgroundImageMessage::SelectScope(scope) => {
                if self.config.background.scope != scope {
                    self.config.background.scope = scope;
                    self.apply_config_live(false);
                    self.persist_config();
                }
            }
            BackgroundImageMessage::OpacityChanged(pct) => {
                let next = orbit_core::BackgroundImageConfig::clamp_opacity(pct / 100.0);
                if (self.config.background.opacity - next).abs() >= 0.001 {
                    self.config.background.opacity = next;
                    self.persist_config();
                }
            }
            BackgroundImageMessage::OverlayChanged(pct) => {
                let next = orbit_core::BackgroundImageConfig::clamp_overlay(pct / 100.0);
                if (self.config.background.overlay - next).abs() >= 0.001 {
                    self.config.background.overlay = next;
                    if self.config.background.scope == BackgroundScope::Window {
                        self.apply_config_live(false);
                    }
                    self.persist_config();
                }
            }
            BackgroundImageMessage::BlurChanged(px) => {
                let next = orbit_core::BackgroundImageConfig::clamp_blur(px);
                if (self.config.background.blur - next).abs() >= 0.01 {
                    self.config.background.blur = next;
                }
            }
            BackgroundImageMessage::BlurReleased => {
                self.persist_config();
                if self.config.background.is_enabled()
                    && self
                        .background_image
                        .needs_redecode_for_blur(self.config.background.blur)
                {
                    return self.spawn_background_decode_task();
                }
            }
            BackgroundImageMessage::AdjustContrast => {
                if let Some(assessment) = self
                    .background_image
                    .contrast_assessment(&self.config.background, &self.active_tokens)
                {
                    if let Some(recommended) = assessment.recommended_overlay {
                        self.config.background.overlay = recommended;
                        self.apply_config_live(false);
                        self.persist_config();
                    }
                }
            }
            BackgroundImageMessage::ImageDecoded {
                generation,
                request,
                result,
            } => {
                if self
                    .background_image
                    .finish_decode(generation, request, result)
                {
                    self.apply_config_live(false);
                }
            }
        }
        Task::none()
    }

    /// Catalog theme id behind the saved selection (resolves "system" via the OS preference).
    fn base_theme_id(&self) -> &str {
        self.config.theme.resolved_id(self.os_dark)
    }

    fn effective_active_theme(&self) -> ResolvedTheme {
        // A comparacao vem antes do rascunho do editor, sem mexer nele.
        if let Some(theme) = self
            .theme_compare
            .target()
            .filter(|_| self.settings_open)
            .and_then(|id| self.theme_catalog.find(id))
        {
            return theme.clone();
        }
        if self.settings_open && self.theme_editor.has_live_draft() {
            return self.theme_editor.draft().resolve_preview();
        }
        let target_id = self
            .preview_theme_id
            .as_deref()
            .unwrap_or_else(|| self.base_theme_id());
        self.theme_catalog.resolve_or_default(target_id).clone()
    }

    fn build_active_tokens(&self, resolved: &ResolvedTheme) -> ThemeTokens {
        let has_active_bg = self
            .background_image
            .has_active_image(&self.config.background);
        ThemeTokens::from_resolved(&apply_accent(resolved, self.config.accent.as_deref()))
            .with_background_effects(
                has_active_bg,
                self.config.background.scope,
                self.config.background.overlay,
            )
            .with_window_opacity(self.effective_window_opacity())
    }

    fn sync_active_theme_live(&mut self) {
        let resolved = self.effective_active_theme();
        let next_id = resolved.id.clone();
        let next_name = resolved.name.clone();
        let next_tokens = self.build_active_tokens(&resolved);

        if self.active_theme_id != next_id
            || self.active_theme_name != next_name
            || self.active_tokens != next_tokens
        {
            self.active_theme_id = next_id;
            self.active_theme_name = next_name;
            self.active_tokens = next_tokens;
            self.apply_config_live(false);
        }
    }

    fn handle_shortcut_settings(&mut self, msg: crate::shortcut_settings::Msg) {
        use crate::shortcut_settings::{self as ss, Msg};
        match msg {
            Msg::StartRecording(action) => {
                self.shortcut_recording = Some(action);
                self.shortcut_notice = None;
                return;
            }
            Msg::CancelRecording => {
                self.shortcut_recording = None;
                return;
            }
            Msg::Captured(chord) => {
                let Some(action) = self.shortcut_recording.take() else {
                    return;
                };
                match ss::assign(&mut self.config.keybindings, action, chord) {
                    Ok(()) => self.shortcut_notice = None,
                    Err(notice) => {
                        self.shortcut_notice = Some(notice);
                        return;
                    }
                }
            }
            Msg::ResetOne(action) => {
                ss::reset(&mut self.config.keybindings, action);
                self.shortcut_notice = None;
            }
            Msg::ResetAll => {
                self.config.keybindings.clear();
                self.shortcut_notice = None;
            }
        }
        crate::shortcuts::set_overrides(&self.config.keybindings);
        self.palette.refresh_shortcuts();
        self.persist_config();
    }

    fn apply_config_live(&mut self, resize_terminals: bool) {
        crate::i18n::apply_preference(self.config.language);
        crate::shortcuts::set_overrides(&self.config.keybindings);
        self.palette.refresh_shortcuts();
        let resolved = self.effective_active_theme();
        self.active_theme_id = resolved.id.clone();
        self.active_theme_name = resolved.name.clone();
        self.active_tokens = self.build_active_tokens(&resolved);

        self.appearance =
            TerminalAppearance::from_config_and_tokens(&self.config, self.active_tokens);
        for term in self.terminals.values_mut() {
            term.apply_appearance(&self.appearance);
        }

        if resize_terminals {
            let bounds_snapshot: Vec<(SessionId, f32, f32)> = self
                .session_inner_bounds
                .iter()
                .map(|(&sid, &(w, h))| (sid, w, h))
                .collect();
            for (sid, inner_w, inner_h) in bounds_snapshot {
                let target = GridSize::from_pixels(
                    inner_w,
                    inner_h,
                    self.appearance.cell_width,
                    self.appearance.cell_height,
                );
                if Some(sid) == self.active_session_id() {
                    self.last_grid_size = target;
                }
                self.resize_session(sid, target.cols, target.rows);
            }
        }
    }

    /// Pede um link de uso único para outra pessoa acompanhar a aba ativa, só lendo.
    fn share_active_tab_by_link(&mut self) -> Task<Message> {
        let Some(sid) = self.active_session_id() else {
            return Task::none();
        };
        if self.is_agent_session(sid) || !self.ptys.contains_key(&sid) {
            self.block_notice =
                Some(tr("Só dá para compartilhar uma aba de terminal aberta.").to_string());
            return Task::none();
        }
        let title = self
            .session_titles
            .get(&sid)
            .cloned()
            .or_else(|| self.session_ref(sid).map(|s| s.title.clone()))
            .unwrap_or_default();
        self.remote
            .update(
                crate::remote::RemoteMsg::RequestShare {
                    session_id: sid.to_string(),
                    title,
                },
                Vec::new,
            )
            .map(Message::Remote)
            .chain(self.take_share_ready_task())
    }

    fn take_share_ready_task(&mut self) -> Task<Message> {
        match self.remote.take_share_ready() {
            Some(ready) => self.on_share_link_ready(ready),
            None => Task::none(),
        }
    }

    fn on_share_link_ready(
        &mut self,
        ready: Result<crate::remote::ShareOffer, String>,
    ) -> Task<Message> {
        match ready {
            Ok(share) => {
                let minutes = (share.offer.expires_at - Utc::now()).num_minutes().max(1);
                self.block_notice = Some(trf(
                    "Link de \"{title}\" copiado. Mande para uma pessoa: vale uma vez, precisa ser aberto em {minutes} min e mostra só esta aba, sem digitar, por até {hours} h. Ctrl+K > Parar de compartilhar encerra antes.",
                    &[
                        ("title", &share.title),
                        ("minutes", &minutes),
                        ("hours", &crate::remote::SHARE_DURATION_HOURS),
                    ],
                ));
                iced::clipboard::write(share.link())
            }
            Err(err) => {
                self.block_notice = Some(err);
                Task::none()
            }
        }
    }

    fn stop_sharing_active_tab(&mut self) -> Task<Message> {
        let Some(sid) = self.active_session_id() else {
            return Task::none();
        };
        let key = sid.to_string();
        if !self.remote.is_shared(&key) {
            self.block_notice = Some(tr("Esta aba não está compartilhada.").to_string());
            return Task::none();
        }
        self.block_notice = Some(
            tr("Compartilhamento encerrado: o link não vale mais e o convidado saiu.").to_string(),
        );
        self.remote
            .update(crate::remote::RemoteMsg::StopShare(key), Vec::new)
            .map(Message::Remote)
    }

    /// Revoga convidados com prazo vencido ou cuja aba fechou.
    fn expire_remote_shares(&mut self) -> Task<Message> {
        let alive: HashSet<String> = self.ptys.keys().map(|id| id.to_string()).collect();
        self.remote
            .expire_shares(|sid| alive.contains(sid))
            .map(Message::Remote)
    }

    /// Pedido de um convidado que entrou por link: só vê a aba compartilhada e não digita.
    fn handle_guest_message(
        &mut self,
        device_id: String,
        grant: crate::remote::ShareGrant,
        message: RemoteMessage,
    ) -> Task<Message> {
        let session = grant
            .session_id
            .parse::<SessionId>()
            .ok()
            .filter(|id| self.ptys.contains_key(id));
        if grant.expires_at <= Utc::now() || session.is_none() {
            return self.expire_remote_shares();
        }
        match crate::remote::guest_decision(&message, &grant.session_id) {
            crate::remote::GuestDecision::Allow => {
                self.handle_remote_message_unchecked(device_id, message)
            }
            crate::remote::GuestDecision::FilteredWorkspaces => {
                let workspaces = crate::remote::guest_workspace_summaries(
                    &self.workspaces,
                    &grant.session_id,
                    |id| self.agent_trackers.get(&id).map(AgentStateMachine::status),
                );
                self.send_remote_message(device_id, RemoteMessage::Workspaces { workspaces })
            }
            crate::remote::GuestDecision::Deny => self.send_remote_message(
                device_id,
                RemoteMessage::Error {
                    code: orbit_core::remote::error_codes::READ_ONLY.to_string(),
                    message: "This link only shows one tab, read-only.".to_string(),
                },
            ),
        }
    }

    fn handle_remote_message(
        &mut self,
        device_id: String,
        message: RemoteMessage,
    ) -> Task<Message> {
        if let Some(grant) = self.remote.guest_grant(&device_id).cloned() {
            return self.handle_guest_message(device_id, grant, message);
        }
        self.handle_remote_message_unchecked(device_id, message)
    }

    fn handle_remote_message_unchecked(
        &mut self,
        device_id: String,
        message: RemoteMessage,
    ) -> Task<Message> {
        match message {
            RemoteMessage::Hello { .. } => self.send_remote_message(
                device_id,
                RemoteMessage::Hello {
                    version: orbit_core::remote::PROTOCOL_VERSION,
                    device_name: self
                        .config
                        .remote
                        .desktop_name
                        .clone()
                        .unwrap_or_else(|| "Orbit Desktop".to_string()),
                },
            ),
            RemoteMessage::Ping { nonce } => {
                self.send_remote_message(device_id, RemoteMessage::Pong { nonce })
            }
            RemoteMessage::ListWorkspaces => {
                let workspaces = crate::remote::workspace_summaries(&self.workspaces, |id| {
                    self.agent_trackers.get(&id).map(AgentStateMachine::status)
                });
                self.send_remote_message(device_id, RemoteMessage::Workspaces { workspaces })
            }
            RemoteMessage::ListOrchestratorRuns { limit } => {
                let reply = crate::remote::orchestrator_runs_message(
                    &orbit_core::orchestrator_history::load_runs(),
                    crate::remote::orchestrator_runs_limit(limit),
                );
                self.send_remote_message(device_id, reply)
            }
            RemoteMessage::Subscribe { session_id, window } => {
                let parsed = session_id.parse::<SessionId>().ok();
                if parsed
                    .is_some_and(|id| self.session_ref(id).is_some() && self.ptys.contains_key(&id))
                {
                    let (snapshot, size) = parsed
                        .and_then(|id| self.terminals.get(&id))
                        .map(|term| {
                            let size = term.size();
                            (
                                term.emulator().screen_snapshot(REMOTE_SNAPSHOT_HISTORY),
                                (size.cols, size.rows),
                            )
                        })
                        .unwrap_or_else(|| {
                            (
                                String::new(),
                                (GridSize::DEFAULT.cols, GridSize::DEFAULT.rows),
                            )
                        });
                    let messages = self.remote.subscribe_terminal(
                        &device_id,
                        &session_id,
                        window,
                        snapshot.as_bytes(),
                        size,
                    );
                    Task::batch(
                        messages
                            .into_iter()
                            .map(|message| self.send_remote_message(device_id.clone(), message)),
                    )
                } else {
                    self.send_remote_message(
                        device_id,
                        RemoteMessage::Error {
                            code: orbit_core::remote::error_codes::SESSION_NOT_FOUND.to_string(),
                            message: "The requested session is not running.".to_string(),
                        },
                    )
                }
            }
            RemoteMessage::Ack { session_id, seq } => {
                let tasks: Vec<Task<Message>> = self
                    .remote
                    .acknowledge_terminal(&device_id, &session_id, seq)
                    .into_iter()
                    .map(|message| self.send_remote_message(device_id.clone(), message))
                    .collect();
                Task::batch(tasks)
            }
            RemoteMessage::Input { session_id, data } => {
                if data.len() > 64 * 1024 {
                    return self.send_remote_message(
                        device_id,
                        RemoteMessage::Error {
                            code: orbit_core::remote::error_codes::INVALID_PAYLOAD.to_string(),
                            message: "Terminal input exceeds 64 KiB.".to_string(),
                        },
                    );
                }
                let parsed = session_id.parse::<SessionId>().ok();
                if let Some(id) = parsed
                    .filter(|id| self.session_ref(*id).is_some() && self.ptys.contains_key(id))
                {
                    let plan = self.remote_input.input(id, &data, Instant::now());
                    self.run_remote_input_plan(id, plan)
                } else {
                    self.send_remote_message(
                        device_id,
                        RemoteMessage::Error {
                            code: orbit_core::remote::error_codes::SESSION_NOT_FOUND.to_string(),
                            message: "The requested session is not running.".to_string(),
                        },
                    )
                }
            }
            RemoteMessage::StartAgent {
                workspace_id,
                prompt,
                provider,
            } => {
                if prompt.len() > 8192 {
                    return self.send_remote_message(
                        device_id,
                        RemoteMessage::Error {
                            code: orbit_core::remote::error_codes::INVALID_PAYLOAD.to_string(),
                            message: "Agent prompt must be at most 8192 bytes.".to_string(),
                        },
                    );
                }
                let Some(workspace_id) = workspace_id.parse::<WorkspaceId>().ok() else {
                    return self.send_remote_message(
                        device_id,
                        RemoteMessage::Error {
                            code: orbit_core::remote::error_codes::WORKSPACE_NOT_FOUND.to_string(),
                            message: "The requested workspace does not exist.".to_string(),
                        },
                    );
                };
                let provider = provider.as_deref().map(str::trim).filter(|s| !s.is_empty());
                let agent = self.detected_agents.iter().find(|agent| {
                    agent.is_available()
                        && provider.is_some_and(|value| {
                            agent.name.eq_ignore_ascii_case(value)
                                || agent.kind.binary().eq_ignore_ascii_case(value)
                                || agent.kind.tab_title().eq_ignore_ascii_case(value)
                        })
                });
                let kind = match (provider, agent) {
                    (Some(_), Some(agent)) => agent.kind,
                    (Some(_), None) => {
                        return self.send_remote_message(
                            device_id,
                            RemoteMessage::Error {
                                code: orbit_core::remote::error_codes::INVALID_PAYLOAD.to_string(),
                                message: "The requested agent provider is unavailable.".to_string(),
                            },
                        );
                    }
                    (None, _) => {
                        let Some(agent) = self
                            .detected_agents
                            .iter()
                            .find(|agent| agent.is_available())
                        else {
                            return self.send_remote_message(
                                device_id,
                                RemoteMessage::Error {
                                    code: orbit_core::remote::error_codes::INTERNAL_ERROR
                                        .to_string(),
                                    message: "No agent provider is available.".to_string(),
                                },
                            );
                        };
                        agent.kind
                    }
                };
                match self.start_remote_agent(workspace_id, kind, &prompt) {
                    Ok(session_id) => Task::batch([
                        self.send_remote_message(
                            device_id.clone(),
                            RemoteMessage::AgentStatus {
                                session_id: session_id.to_string(),
                                status: RemoteAgentStatus::Running,
                                detail: Some("Sessão do agente iniciada".to_string()),
                            },
                        ),
                        self.send_remote_session_started(device_id, session_id),
                    ]),
                    Err(message) => self.send_remote_message(
                        device_id,
                        RemoteMessage::Error {
                            code: orbit_core::remote::error_codes::INTERNAL_ERROR.to_string(),
                            message,
                        },
                    ),
                }
            }
            RemoteMessage::StartTerminal { workspace_id } => {
                let Some(workspace_id) = workspace_id.parse::<WorkspaceId>().ok() else {
                    return self.send_remote_message(
                        device_id,
                        RemoteMessage::Error {
                            code: orbit_core::remote::error_codes::WORKSPACE_NOT_FOUND.to_string(),
                            message: "The requested workspace does not exist.".to_string(),
                        },
                    );
                };
                match self.start_remote_shell(workspace_id) {
                    Ok(session_id) => self.send_remote_session_started(device_id, session_id),
                    Err(message) => self.send_remote_message(
                        device_id,
                        RemoteMessage::Error {
                            code: orbit_core::remote::error_codes::INTERNAL_ERROR.to_string(),
                            message,
                        },
                    ),
                }
            }
            RemoteMessage::ApprovalDecision { id, .. } => self.send_remote_message(
                device_id,
                RemoteMessage::Error {
                    code: orbit_core::remote::error_codes::APPROVAL_NOT_FOUND.to_string(),
                    message: format!("No pending approval exists for {id}."),
                },
            ),
            _ => Task::none(),
        }
    }

    fn send_remote_message(&self, device_id: String, message: RemoteMessage) -> Task<Message> {
        self.remote
            .send_task(device_id, message)
            .map(Message::Remote)
    }

    fn start_remote_agent(
        &mut self,
        workspace_id: WorkspaceId,
        kind: AgentKind,
        prompt: &str,
    ) -> Result<SessionId, String> {
        let prompt = prompt.trim();
        let input = if prompt.is_empty() {
            String::new()
        } else {
            format!("{prompt}\n")
        };
        self.start_agent_with_input(workspace_id, kind, input.as_bytes())
    }

    /// Abre uma aba de shell na pasta de `workspace_id`, a pedido de um aparelho pareado.
    /// Não muda o workspace nem a aba em foco no computador.
    fn start_remote_shell(&mut self, workspace_id: WorkspaceId) -> Result<SessionId, String> {
        self.session_counter += 1;
        let title = format!("Shell {}", self.session_counter);
        let (session_id, cwd) = {
            let workspace = self
                .workspaces
                .iter_mut()
                .find(|workspace| workspace.id == workspace_id)
                .ok_or_else(|| "The requested workspace does not exist.".to_string())?;
            let id = workspace.add_session(title.clone(), SessionKind::Shell);
            (id, workspace.cwd.clone())
        };
        self.session_display_modes
            .insert(session_id, self.default_display_mode);
        self.init_session_runtime(session_id, cwd);
        if !self.ptys.contains_key(&session_id) {
            self.session_display_modes.remove(&session_id);
            self.session_status.remove(&session_id);
            self.terminals.remove(&session_id);
            if let Some(workspace) = self
                .workspaces
                .iter_mut()
                .find(|workspace| workspace.id == workspace_id)
            {
                workspace.remove_session(session_id);
            }
            return Err("Could not start a shell in this workspace.".to_string());
        }
        self.workspace_tabs
            .entry(workspace_id)
            .or_default()
            .open_tab(session_id, title);
        self.persist_state();
        Ok(session_id)
    }

    /// Manda a lista atualizada e depois o id da aba nova, para o celular abrir a aba.
    fn send_remote_session_started(
        &self,
        device_id: String,
        session_id: SessionId,
    ) -> Task<Message> {
        let workspaces = crate::remote::workspace_summaries(&self.workspaces, |id| {
            self.agent_trackers.get(&id).map(AgentStateMachine::status)
        });
        Task::batch([
            self.send_remote_message(device_id.clone(), RemoteMessage::Workspaces { workspaces }),
            self.send_remote_message(
                device_id,
                RemoteMessage::SessionStarted {
                    session_id: session_id.to_string(),
                },
            ),
        ])
    }

    /// Starts `kind` in a new tab of `workspace_id` and writes `input` to its PTY.
    fn start_agent_with_input(
        &mut self,
        workspace_id: WorkspaceId,
        kind: AgentKind,
        input: &[u8],
    ) -> Result<SessionId, String> {
        let binary_path = self
            .detected_agents
            .iter()
            .find(|agent| agent.kind == kind && agent.is_available())
            .and_then(|agent| agent.resolved_path.clone())
            .ok_or_else(|| format!("Agent '{}' is unavailable.", kind.binary()))?;
        let (session_id, cwd) = {
            let workspace = self
                .workspaces
                .iter_mut()
                .find(|workspace| workspace.id == workspace_id)
                .ok_or_else(|| "The requested workspace does not exist.".to_string())?;
            let cwd = workspace.cwd.clone();
            let session_id = workspace.add_agent_session(kind);
            (session_id, cwd)
        };
        self.session_display_modes
            .insert(session_id, DisplayMode::Raw);
        self.init_agent_runtime(session_id, kind, binary_path, cwd, LaunchMode::New);
        if !self.ptys.contains_key(&session_id) {
            self.agent_trackers.remove(&session_id);
            self.notifier.forget(session_id);
            self.session_display_modes.remove(&session_id);
            self.session_status.remove(&session_id);
            self.terminals.remove(&session_id);
            if let Some(workspace) = self
                .workspaces
                .iter_mut()
                .find(|workspace| workspace.id == workspace_id)
            {
                workspace.remove_session(session_id);
            }
            return Err(trf(
                "Não foi possível iniciar o agente '{name}'.",
                &[("name", &kind.binary())],
            ));
        }
        self.workspace_tabs
            .entry(workspace_id)
            .or_default()
            .open_tab(session_id, kind.tab_title());
        self.write_to_pty(session_id, input);
        self.persist_state();
        Ok(session_id)
    }

    /// Saved MANUAL table, or the active provider's defaults.
    fn manual_profile(&self) -> ManualProfile {
        self.config
            .orchestrator_manual_profile
            .clone()
            .unwrap_or_else(|| {
                let providers = orchestrator_providers(&self.detected_agents);
                let kind = resolve_active_provider(
                    &providers,
                    self.config.orchestrator_provider.as_deref(),
                )
                .map_or(AgentKind::Claude, |p| p.kind);
                ManualProfile::default_for(kind)
            })
    }

    /// Saved ADVISOR settings, or the defaults of the active provider.
    fn advisor_settings(&self) -> AdvisorSettings {
        self.config.orchestrator_advisor.clone().unwrap_or_else(|| {
            let providers = orchestrator_providers(&self.detected_agents);
            let kind =
                resolve_active_provider(&providers, self.config.orchestrator_provider.as_deref())
                    .map_or(AgentKind::Claude, |p| p.kind);
            AdvisorSettings::default_for(kind)
        })
    }

    /// Providers offered in MANUAL pick lists (all of them in fake/dev mode).
    fn manual_provider_picks(&self) -> Vec<ProviderPick> {
        let fake =
            std::env::var_os(crate::orchestrator_ui::FAKE_PLAN_ENV).is_some_and(|v| !v.is_empty());
        orchestrator_providers(&self.detected_agents)
            .into_iter()
            .filter(|p| p.available || fake)
            .map(|p| ProviderPick { kind: p.kind })
            .collect()
    }

    fn persist_config(&self) {
        let _ = self.storage.save_config(&self.config);
    }

    /// Shows the saved screen of a restored shell session above its new prompt.
    fn restore_session_scrollback(&mut self, session_id: SessionId) {
        if !self.config.restore_scrollback {
            return;
        }
        let Some(saved) = self.storage.load_scrollback(session_id) else {
            return;
        };
        if let Some(term) = self.terminals.get_mut(&session_id) {
            term.restore_scrollback(&saved, tr("── sessão anterior ──"));
        }
    }

    /// Saved screens of the open shell sessions: `(changed, all ids with text)`.
    fn collect_scrollbacks(
        &mut self,
        only_changed: bool,
    ) -> (Vec<(SessionId, String)>, Vec<SessionId>) {
        let mut changed = Vec::new();
        let mut keep = Vec::new();
        let shell_ids: Vec<SessionId> = self
            .workspaces
            .iter()
            .flat_map(|ws| ws.sessions.iter())
            .filter(|s| s.kind == SessionKind::Shell)
            .map(|s| s.id)
            .filter(|id| !self.agent_trackers.contains_key(id))
            .collect();
        for id in shell_ids {
            let Some(term) = self.terminals.get(&id) else {
                continue;
            };
            let emu = term.emulator();
            let mark = (emu.cursor_abs_line(), emu.cursor_column());
            let unchanged = self.scrollback_saved.get(&id) == Some(&mark);
            if only_changed && unchanged {
                if self.scrollback_saved.contains_key(&id) {
                    keep.push(id);
                }
                continue;
            }
            match term.saved_scrollback() {
                Some(text) => {
                    changed.push((id, text));
                    keep.push(id);
                    self.scrollback_saved.insert(id, mark);
                }
                None => {
                    self.scrollback_saved.remove(&id);
                }
            }
        }
        self.scrollback_saved.retain(|id, _| keep.contains(id));
        (changed, keep)
    }

    /// Periodic save on a worker thread, so a crash loses at most one interval.
    fn save_scrollbacks(&mut self, only_changed: bool) {
        if !self.config.restore_scrollback {
            return;
        }
        let (changed, keep) = self.collect_scrollbacks(only_changed);
        if only_changed && changed.is_empty() {
            return;
        }
        let storage = self.storage.clone();
        std::thread::spawn(move || {
            let _ = storage.save_scrollbacks(&changed, &keep);
        });
    }

    /// Final save when the window closes.
    fn save_scrollbacks_now(&mut self) {
        if !self.config.restore_scrollback {
            return;
        }
        let (changed, keep) = self.collect_scrollbacks(false);
        let _ = self.storage.save_scrollbacks(&changed, &keep);
    }

    fn persist_state(&self) {
        let snapshot = self.build_persisted_state();
        let _ = self.storage.save_state(&snapshot);
    }

    fn build_persisted_state(&self) -> PersistedState {
        let mut persisted_workspaces = Vec::with_capacity(self.workspaces.len());

        for ws in &self.workspaces {
            let mut persisted_tabs = Vec::new();
            let candidate_active_tab_index = self.workspace_tabs.get(&ws.id).and_then(|manager| {
                let active_index = manager.active_index()?;
                let active_tab = manager.tabs().get(active_index)?;
                let preceding_persisted = manager.tabs()[..active_index]
                    .iter()
                    .filter(|tab| tab.tool_kind().is_none())
                    .count();
                Some(if active_tab.tool_kind().is_some() {
                    preceding_persisted.saturating_sub(1)
                } else {
                    preceding_persisted
                })
            });

            if let Some(tab_mgr) = self.workspace_tabs.get(&ws.id) {
                for tab in tab_mgr.tabs() {
                    if let Some(file_id) = tab.file_id() {
                        if let Some(viewer) = self.pdf_viewers.get(&file_id) {
                            persisted_tabs.push(PersistedTab {
                                kind: PersistedTabKind::File,
                                title: viewer.file_name(),
                                active_session_index: 0,
                                layout: None,
                                sessions: Vec::new(),
                                file_path: Some(viewer.path.clone()),
                                custom_title: None,
                            });
                        } else if let Some(viewer) = self.image_viewers.get(&file_id) {
                            persisted_tabs.push(PersistedTab {
                                kind: PersistedTabKind::File,
                                title: viewer.file_name(),
                                active_session_index: 0,
                                layout: None,
                                sessions: Vec::new(),
                                file_path: Some(viewer.path.clone()),
                                custom_title: None,
                            });
                        } else if let Some(doc) =
                            self.editors.get(&file_id).filter(|d| !d.is_virtual())
                        {
                            persisted_tabs.push(PersistedTab {
                                kind: PersistedTabKind::File,
                                title: doc.file_name(),
                                active_session_index: 0,
                                layout: None,
                                sessions: Vec::new(),
                                file_path: Some(doc.path.clone()),
                                custom_title: None,
                            });
                        }
                        continue;
                    }
                    let Some((ordered_sids, active_session_index, layout)) = tab.export_layout()
                    else {
                        continue;
                    };
                    let mut persisted_sessions = Vec::with_capacity(ordered_sids.len());

                    for sid in ordered_sids {
                        let Some(session) = ws.session(sid) else {
                            continue;
                        };
                        let blocks = if let Some(term) = self.terminals.get(&sid) {
                            persist_blocks(term.blocks().blocks())
                        } else {
                            persist_blocks(&session.blocks)
                        };
                        let display_mode = self.session_display_mode(sid);
                        persisted_sessions.push(PersistedSession {
                            id: session.id,
                            title: session.title.clone(),
                            kind: session.kind,
                            agent_kind: session.agent_kind,
                            agent_options: session.agent_options.clone(),
                            custom_agent: session.custom_agent.clone(),
                            cwd: session.cwd.clone(),
                            display_mode,
                            blocks,
                        });
                    }

                    if !persisted_sessions.is_empty() {
                        persisted_tabs.push(PersistedTab {
                            kind: PersistedTabKind::Terminal,
                            title: self.tab_display_title(tab),
                            active_session_index,
                            layout: Some(layout),
                            sessions: persisted_sessions,
                            file_path: None,
                            custom_title: tab.custom_title.clone(),
                        });
                    }
                }
            }

            let active_tab_index = candidate_active_tab_index
                .filter(|_| !persisted_tabs.is_empty())
                .map(|index| index.min(persisted_tabs.len() - 1));

            persisted_workspaces.push(PersistedWorkspace {
                id: ws.id,
                name: ws.name.clone(),
                root_path: ws.cwd.clone(),
                active_tab_index,
                tabs: persisted_tabs,
                project_links: ws.project_links.clone(),
                azure_devops: ws.azure_devops.clone(),
                last_opened_at: ws.last_opened_at,
                linked_vaults: ws.linked_vaults.clone(),
            });
        }

        PersistedState {
            version: STATE_SCHEMA_VERSION,
            active_workspace_id: Some(self.active_workspace),
            workspaces: persisted_workspaces,
            explorer_open: self.explorer.is_open(),
            notes_open: self.notes.is_open(),
        }
    }

    fn session_display_mode(&self, session_id: SessionId) -> DisplayMode {
        if self.is_agent_session(session_id) {
            return DisplayMode::Raw;
        }
        self.session_display_modes
            .get(&session_id)
            .copied()
            .unwrap_or(self.default_display_mode)
    }

    /// Liga os blocos no shell que roda agora na aba (SSH, `docker exec`, `bash` dentro de
    /// outro shell): digita uma linha que instala os marcadores OSC 133 nele, sem gravar
    /// arquivo nenhum do outro lado.
    fn enable_shell_blocks_here(&mut self) {
        let Some(sid) = self.active_session_id() else {
            return;
        };
        if self.is_agent_session(sid) {
            self.block_notice = Some(tr("Os blocos valem só para abas de terminal.").to_string());
            return;
        }
        let Some(pty) = self.ptys.get(&sid) else {
            return;
        };
        let mut line = orbit_pty::remote_integration_command(tr(
            "Orbit: este shell não é bash nem zsh, então os blocos não foram ligados.",
        ));
        line.push('\r');
        let _ = pty.write_bytes(line.as_bytes());
        if !self.session_display_mode(sid).is_blocks() {
            self.session_display_modes.insert(sid, DisplayMode::Blocks);
            if let Some(term) = self.terminals.get_mut(&sid) {
                term.invalidate_cache();
            }
            self.persist_state();
        }
        self.block_notice = Some(
            tr("Blocos ligados neste shell (bash ou zsh). O próximo comando já vira um bloco.")
                .to_string(),
        );
    }

    fn toggle_blocks_mode(&mut self) {
        let next_mode = if let Some(sid) = self.active_session_id() {
            let next = self.session_display_mode(sid).toggle();
            self.session_display_modes.insert(sid, next);
            next
        } else {
            self.default_display_mode.toggle()
        };
        self.default_display_mode = next_mode;
        self.block_notice = None;
        for term in self.terminals.values_mut() {
            term.invalidate_cache();
        }
        self.persist_state();
    }

    fn session_blocks_enabled(&self, session_id: SessionId) -> bool {
        if self.is_agent_session(session_id) {
            return false;
        }
        self.session_display_mode(session_id).is_blocks()
    }

    fn active_effective_blocks_mode(&self) -> bool {
        let Some(sid) = self.active_session_id() else {
            return false;
        };
        if !self.session_blocks_enabled(sid) {
            return false;
        }
        self.terminals
            .get(&sid)
            .map(|t| !t.is_alt_screen())
            .unwrap_or(false)
    }

    fn toggle_block_bookmark(&mut self, session_id: SessionId, block_id: BlockId) {
        let state = self
            .terminals
            .get_mut(&session_id)
            .and_then(|term| term.toggle_block_bookmark(block_id));
        if let Some(on) = state {
            self.block_notice = Some(
                if on {
                    tr("Bloco favoritado")
                } else {
                    tr("Bloco tirado dos favoritos")
                }
                .to_string(),
            );
        }
    }

    fn active_selected_block_ids(&self) -> Option<(SessionId, BlockId)> {
        let sid = self.active_session_id()?;
        let bid = self.terminals.get(&sid)?.blocks().selected_block()?.id;
        Some((sid, bid))
    }

    fn copy_block_command(&mut self, session_id: SessionId, block_id: BlockId) -> Task<Message> {
        if let Some(cmd) = self
            .terminals
            .get(&session_id)
            .and_then(|t| t.block_command(block_id))
        {
            self.block_notice = Some(tr("Comando copiado").to_string());
            return iced::clipboard::write(cmd);
        }
        Task::none()
    }

    /// Copia o bloco como Markdown (cerca console + legenda). Com `mask`, segredos viram `••••`.
    fn copy_block_markdown(
        &mut self,
        session_id: SessionId,
        block_id: BlockId,
        mask: bool,
    ) -> Task<Message> {
        let Some((md, masked)) = self
            .terminals
            .get(&session_id)
            .and_then(|t| t.block_markdown(block_id, mask))
        else {
            return Task::none();
        };
        self.block_notice = Some(if !mask {
            tr("Copiado como Markdown (sem mascarar)").to_string()
        } else if masked > 0 {
            trf(
                "Copiado como Markdown ({masked} segredo(s) mascarado(s))",
                &[("masked", &masked)],
            )
        } else {
            tr("Copiado como Markdown").to_string()
        });
        iced::clipboard::write(md)
    }

    fn copy_block_output(&mut self, session_id: SessionId, block_id: BlockId) -> Task<Message> {
        if let Some(output) = self
            .terminals
            .get(&session_id)
            .and_then(|t| t.extract_block_output(block_id))
        {
            if output.is_empty() {
                self.block_notice = Some(tr("Bloco sem saída").to_string());
                return Task::none();
            }
            self.block_notice = Some(tr("Saída copiada").to_string());
            return iced::clipboard::write(output);
        }
        Task::none()
    }

    /// Abre o filtro de linhas com a saída atual do bloco.
    fn open_block_filter(&mut self, session_id: SessionId, block_id: BlockId) -> Task<Message> {
        let Some(term) = self.terminals.get(&session_id) else {
            return Task::none();
        };
        let Some(command) = term
            .blocks()
            .block_by_id(block_id)
            .map(|b| b.command.clone())
        else {
            return Task::none();
        };
        let output = term.extract_block_output(block_id).unwrap_or_default();
        self.palette.close();
        self.history.close();
        let task = self.block_filter.open(&command, &output);
        self.sync_terminal_focus();
        task
    }

    /// Abre `text` num buffer virtual (sem arquivo) numa aba de editor do workspace ativo.
    fn open_virtual_buffer(&mut self, title: String, text: &str) -> Task<Message> {
        let doc = EditorDocument::from_virtual(title, text);
        let id = doc.id;
        self.editors.insert(id, doc);
        self.workspace_tabs
            .entry(self.active_workspace)
            .or_default()
            .open_file_tab(id);
        self.block_notice = None;
        self.sync_terminal_focus();
        focus_code_editor()
    }

    fn open_block_output_in_editor(
        &mut self,
        session_id: SessionId,
        block_id: BlockId,
    ) -> Task<Message> {
        let Some(term) = self.terminals.get(&session_id) else {
            return Task::none();
        };
        let output = term.extract_block_output(block_id).unwrap_or_default();
        if output.trim().is_empty() {
            self.block_notice = Some(tr("Bloco sem saída").to_string());
            return Task::none();
        }
        let cmd = term.block_command(block_id).unwrap_or_default();
        let first_line = cmd.lines().next().unwrap_or_default().trim();
        let title = trf(
            "Saída - {line}",
            &[("line", &truncate_single_line(first_line, 24))],
        );
        self.open_virtual_buffer(title, &output)
    }

    fn open_selection_in_editor(&mut self) -> Task<Message> {
        let Some(sid) = self.active_session_id() else {
            return Task::none();
        };
        let selection = self
            .terminals
            .get(&sid)
            .and_then(|t| t.selection_text())
            .filter(|t| !t.trim().is_empty());
        let Some(text) = selection else {
            self.block_notice = Some(tr("Nenhuma seleção no terminal").to_string());
            return Task::none();
        };
        let tab = self
            .active_tab()
            .map(|t| self.tab_display_title(t))
            .unwrap_or_else(|| "terminal".to_string());
        let title = trf(
            "Seleção - {tab}",
            &[("tab", &truncate_single_line(&tab, 24))],
        );
        self.open_virtual_buffer(title, &text)
    }

    fn handle_block_action(
        &mut self,
        session_id: SessionId,
        block_id: BlockId,
        action: BlockAction,
    ) -> Task<Message> {
        match action {
            BlockAction::CopyCommand => return self.copy_block_command(session_id, block_id),
            BlockAction::CopyOutput => return self.copy_block_output(session_id, block_id),
            BlockAction::Filter => return self.open_block_filter(session_id, block_id),
            BlockAction::CopyMarkdown => {
                return self.copy_block_markdown(session_id, block_id, true)
            }
            BlockAction::Rerun => self.rerun_block(session_id, block_id),
            BlockAction::Stop => {
                if let Some(pty) = self.ptys.get(&session_id) {
                    match pty.send_interrupt() {
                        Ok(()) => self.block_notice = Some(tr("Interrupção enviada").to_string()),
                        Err(err) => {
                            self.block_notice = Some(trf(
                                "Não foi possível parar o comando: {err}",
                                &[("err", &err)],
                            ))
                        }
                    }
                }
            }
            BlockAction::FixWithAgent => self.fix_block_with_agent(session_id, block_id),
            BlockAction::ExplainError => return self.explain_block_error(session_id, block_id),
            BlockAction::Bookmark => self.toggle_block_bookmark(session_id, block_id),
            BlockAction::More => {
                // Focus the block so the palette's block commands act on it.
                if let Some(term) = self.terminals.get_mut(&session_id) {
                    term.select_block_by_id(block_id);
                }
                if !self.palette.is_open() {
                    return self.handle_shortcut(AppShortcut::ToggleCommandPalette);
                }
            }
        }
        Task::none()
    }

    /// CLI de IA local para as ações de bloco (claude, senão gemini).
    fn block_ai_provider(&mut self) -> Option<(AgentKind, PathBuf)> {
        let pick = |agents: &[DetectedAgent]| {
            block_ai::pick_provider(
                agents
                    .iter()
                    .filter_map(|a| a.resolved_path.as_deref().map(|p| (a.kind, p))),
            )
        };
        if pick(&self.detected_agents).is_none() {
            self.rescan_agents();
        }
        pick(&self.detected_agents)
    }

    /// Pede à CLI local uma explicação curta do erro do bloco.
    fn explain_block_error(&mut self, session_id: SessionId, block_id: BlockId) -> Task<Message> {
        let Some(term) = self.terminals.get(&session_id) else {
            return Task::none();
        };
        let Some(block) = term.blocks().block_by_id(block_id).cloned() else {
            return Task::none();
        };
        let output = term.extract_block_output(block_id).unwrap_or_default();
        let provider = self.block_ai_provider();
        let vault_context = self.active_vault_context(Some(&block.command), 2500);
        self.block_ai.set_vault_context(vault_context);
        self.palette.close();
        let task = self.block_ai.open_explain(
            provider,
            session_id,
            block_id,
            &block.command,
            &output,
            block.exit_code,
            block.cwd.clone(),
        );
        self.sync_terminal_focus();
        task.map(Message::BlockAi)
    }

    /// Abre o pedido de comando em linguagem natural para o terminal focado.
    fn open_generate_command(&mut self) -> Task<Message> {
        let Some(sid) = self
            .active_session_id()
            .filter(|id| self.active_file_id().is_none() && self.terminals.contains_key(id))
        else {
            self.block_notice = Some(tr("Abra um terminal para gerar um comando").into());
            return Task::none();
        };
        self.open_generate_for(sid)
    }

    /// Enter on a `# pedido` prompt line: the line is erased and the request goes to the AI,
    /// whose command comes back to the prompt for the user to check and run.
    fn ask_ai_from_prompt(&mut self, sid: SessionId, request: String) -> Task<Message> {
        let program = orbit_pty::resolve_shell_program(self.config.normalized_default_shell()).0;
        let clear_line: &[u8] = match orbit_pty::detect_shell_kind(&program) {
            // PSReadLine: Esc reverts the line.
            orbit_pty::ShellKind::PowerShell => b"\x1b",
            // End of line, then erase back to its start (bash, zsh, fish).
            _ => b"\x05\x15",
        };
        self.write_to_pty(sid, clear_line);
        let open = self.open_generate_for(sid);
        let _ = self.block_ai.update(block_ai::Msg::Input(request));
        let (_, submit) = self.block_ai.update(block_ai::Msg::Submit);
        Task::batch([open, submit.map(Message::BlockAi)])
    }

    fn open_generate_for(&mut self, sid: SessionId) -> Task<Message> {
        let cwd = self
            .terminals
            .get(&sid)
            .and_then(|t| t.blocks().blocks().iter().rev().find_map(|b| b.cwd.clone()))
            .map(PathBuf::from)
            .or_else(|| self.active_workspace().map(|ws| ws.cwd.clone()));
        let shell = block_ai::shell_label(self.config.normalized_default_shell());
        let provider = self.block_ai_provider();
        let vault_context = self.active_vault_context(None, 2500);
        self.block_ai.set_vault_context(vault_context);
        self.palette.close();
        let task = self.block_ai.open_generate(provider, sid, cwd, shell);
        self.sync_terminal_focus();
        task.map(Message::BlockAi)
    }

    /// Opens an agent session in the block's workspace with the failing command and its output.
    fn fix_block_with_agent(&mut self, session_id: SessionId, block_id: BlockId) {
        let Some(term) = self.terminals.get(&session_id) else {
            return;
        };
        let Some(block) = term.blocks().block_by_id(block_id) else {
            return;
        };
        let output = term.extract_block_output(block_id).unwrap_or_default();
        let (command, exit_code, block_cwd) =
            (block.command.clone(), block.exit_code, block.cwd.clone());
        let vault_context = self.active_vault_context(Some(&command), 2500);
        let prompt = build_fix_prompt(
            &command,
            &output,
            exit_code,
            block_cwd.as_deref(),
            vault_context.as_deref(),
        );
        let Some(workspace_id) = self
            .workspaces
            .iter()
            .find(|workspace| workspace.session(session_id).is_some())
            .map(|workspace| workspace.id)
        else {
            return;
        };
        if self
            .detected_agents
            .iter()
            .all(|agent| !agent.is_available())
        {
            self.rescan_agents();
        }
        let Some(kind) = self
            .detected_agents
            .iter()
            .find(|agent| agent.is_available())
            .map(|agent| agent.kind)
        else {
            self.block_notice = Some(tr("Nenhum agente encontrado no PATH").to_string());
            return;
        };
        // Writing right away would be echoed by the PTY before the agent switches to raw mode;
        // the prompt is pasted once the agent has drawn its UI (see flush_pending_agent_input).
        match self.start_agent_with_input(workspace_id, kind, &[]) {
            Ok(agent_session) => {
                self.pending_agent_input.insert(
                    agent_session,
                    (bracketed_paste_submit(&prompt), Instant::now()),
                );
                self.block_notice = Some(trf(
                    "Pedindo correção ao {name}",
                    &[("name", &kind.tab_title())],
                ));
            }
            Err(err) => self.block_notice = Some(err),
        }
        self.sync_terminal_focus();
    }

    fn rerun_block(&mut self, session_id: SessionId, block_id: BlockId) {
        let Some(cmd) = self
            .terminals
            .get(&session_id)
            .and_then(|t| t.block_command(block_id))
        else {
            return;
        };

        if let Some(term) = self.terminals.get_mut(&session_id) {
            term.scroll_to_bottom();
            term.clear_selection();
        }

        if let Some(pty) = self.ptys.get(&session_id) {
            if let Err(err) = pty.send_command(&cmd) {
                if let Some(term) = self.terminals.get_mut(&session_id) {
                    let _ = term.feed(format!("\r\n[pty write error] {err}\r\n").as_bytes());
                }
            } else {
                self.block_notice = Some(tr("Reexecutando o comando").to_string());
            }
        }
    }

    /// Run a detected project task in the focused shell, opening a new shell tab in
    /// the workspace cwd when the active session is not a shell.
    fn snippets_path(&self) -> PathBuf {
        self.storage
            .config_dir()
            .join(orbit_core::snippets::SNIPPETS_FILE_NAME)
    }

    /// Re-reads `snippets.toml` into the palette. Parse errors show as a notice when asked.
    fn reload_snippets(&mut self, show_errors: bool) {
        match orbit_core::snippets::load(&self.snippets_path()) {
            Ok(list) => {
                self.palette.set_snippets(&list);
                self.snippets = list;
            }
            Err(err) => {
                if show_errors {
                    self.block_notice = Some(err);
                }
            }
        }
        self.reload_launch_configs(show_errors);
    }

    fn start_snippet(&mut self, name: &str) -> Task<Message> {
        let Some(snippet) = self.snippets.iter().find(|s| s.name == name).cloned() else {
            self.block_notice = Some(trf("Snippet não encontrado: {name}", &[("name", &name)]));
            return Task::none();
        };
        let outcome = self.snippet_runner.start(snippet);
        self.apply_snippet_outcome(outcome)
    }

    fn apply_snippet_outcome(&mut self, outcome: snippet_runner::Outcome) -> Task<Message> {
        use snippet_runner::Outcome;
        match outcome {
            Outcome::None => Task::none(),
            Outcome::Focus(index) => text_input::focus(snippet_runner::input_id(index)),
            Outcome::Close => {
                self.sync_terminal_focus();
                Task::none()
            }
            Outcome::Run { name, command } => {
                self.send_to_active_shell(&command, true, &format!("Snippet: {name}"));
                self.sync_terminal_focus();
                Task::none()
            }
            Outcome::Insert { name, command } => {
                self.send_to_active_shell(&command, false, &format!("Snippet: {name}"));
                self.sync_terminal_focus();
                Task::none()
            }
        }
    }

    /// Sends `text` to the focused shell (a new shell tab when the focus is not a shell),
    /// followed by Enter when `run` is set.
    fn send_to_active_shell(&mut self, text: &str, run: bool, notice: &str) {
        let active = self.active_session_id();
        let kind = active.and_then(|sid| self.session_ref(sid).map(|s| s.kind));
        let has_pty = active.is_some_and(|sid| self.ptys.contains_key(&sid));
        if needs_new_shell_tab(kind, has_pty) {
            let cwd = self.active_workspace().map(|w| w.cwd.clone());
            match cwd {
                Some(cwd) => self.open_new_tab_in_dir(SessionKind::Shell, cwd),
                None => self.open_new_tab(SessionKind::Shell),
            }
        }
        let Some(sid) = self.active_session_id() else {
            return;
        };
        if let Some(term) = self.terminals.get_mut(&sid) {
            term.scroll_to_bottom();
            term.clear_selection();
        }
        let Some(pty) = self.ptys.get(&sid) else {
            return;
        };
        let result = if run {
            pty.send_command(text)
        } else {
            pty.write_bytes(text.as_bytes())
        };
        match result {
            Ok(()) => self.block_notice = Some(notice.to_string()),
            Err(err) => {
                if let Some(term) = self.terminals.get_mut(&sid) {
                    let _ = term.feed(format!("\r\n[pty write error] {err}\r\n").as_bytes());
                }
            }
        }
    }

    fn run_project_task(&mut self, name: &str, command: &str) {
        let active = self.active_session_id();
        let kind = active.and_then(|sid| self.session_ref(sid).map(|s| s.kind));
        let has_pty = active.is_some_and(|sid| self.ptys.contains_key(&sid));
        if needs_new_shell_tab(kind, has_pty) {
            let cwd = self.active_workspace().map(|w| w.cwd.clone());
            match cwd {
                Some(cwd) => self.open_new_tab_in_dir(SessionKind::Shell, cwd),
                None => self.open_new_tab(SessionKind::Shell),
            }
        }
        let Some(sid) = self.active_session_id() else {
            return;
        };
        if let Some(term) = self.terminals.get_mut(&sid) {
            term.scroll_to_bottom();
            term.clear_selection();
        }
        if let Some(pty) = self.ptys.get(&sid) {
            if let Err(err) = pty.send_command(command) {
                if let Some(term) = self.terminals.get_mut(&sid) {
                    let _ = term.feed(format!("\r\n[pty write error] {err}\r\n").as_bytes());
                }
            } else {
                self.block_notice = Some(trf("Tarefa: {name}", &[("name", &name)]));
            }
        }
    }

    fn open_new_workspace_form(&mut self) -> Task<Message> {
        self.settings_open = false;
        self.agent_picker_open = false;
        if self.palette.is_open() {
            self.palette.close();
        }
        let default_path = self
            .active_workspace()
            .map(|w| w.cwd.display().to_string())
            .or_else(|| {
                std::env::current_dir()
                    .ok()
                    .map(|p| p.display().to_string())
            })
            .unwrap_or_else(|| ".".to_string());
        self.new_workspace_name_input.clear();
        self.new_workspace_path_input = default_path;
        self.new_workspace_error = None;
        self.new_workspace_form_open = true;
        self.sync_terminal_focus();
        text_input::focus(self.new_workspace_name_input_id.clone())
    }

    /// Abre o formulario de novo workspace (para quem prefere digitar o caminho) e o
    /// seletor de pasta do sistema, comecando na pasta do campo ou do workspace ativo.
    fn browse_new_workspace_folder(&mut self, create: bool) -> Task<Message> {
        let mut tasks = Vec::new();
        if !self.new_workspace_form_open {
            self.active_activity = ActivityItem::Sessions;
            self.sidebar_visible = true;
            tasks.push(self.open_new_workspace_form());
        }
        let typed = expand_tilde_path(self.new_workspace_path_input.trim());
        let start_dir = typed
            .is_dir()
            .then_some(typed)
            .or_else(|| self.active_workspace_root());
        tasks.push(Task::perform(
            pick_folder(tr("Selecionar pasta do projeto"), start_dir),
            move |path| Message::NewWorkspaceFolderPicked(path, create),
        ));
        Task::batch(tasks)
    }

    fn close_new_workspace_form(&mut self) {
        self.new_workspace_form_open = false;
        self.new_workspace_error = None;
        self.sync_terminal_focus();
    }

    fn confirm_new_workspace(&mut self) {
        let raw_path = self.new_workspace_path_input.trim();
        let candidate = if raw_path.is_empty() {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
        } else {
            expand_tilde_path(raw_path)
        };

        if !candidate.is_dir() {
            self.new_workspace_error = Some(tr("Pasta não encontrada ou inacessível").to_string());
            return;
        }

        let name_trimmed = self.new_workspace_name_input.trim();
        let name = if !name_trimmed.is_empty() {
            name_trimmed.to_string()
        } else {
            candidate
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| format!("Workspace {}", self.workspace_counter + 1))
        };

        self.add_workspace_with(name, candidate);
        self.new_workspace_form_open = false;
        self.new_workspace_error = None;
        self.sync_terminal_focus();
    }

    fn add_workspace_with(&mut self, name: String, cwd: PathBuf) {
        self.workspace_counter += 1;
        self.session_counter += 1;
        let fallback_title = format!("Shell {}", self.session_counter);
        let mut ws = Workspace::new(name, cwd.clone());
        let session_id = ws.add_session(fallback_title.clone(), SessionKind::Shell);
        let ws_id = ws.id;
        self.workspaces.push(ws);

        let (tabs, _) = TabManager::with_initial_tab(session_id, fallback_title);
        self.workspace_tabs.insert(ws_id, tabs);
        self.session_display_modes
            .insert(session_id, self.default_display_mode);
        self.active_workspace = ws_id;
        self.palette.set_workspace_root(cwd.clone());
        self.explorer.set_root(cwd.clone());
        self.refresh_active_workspace_links_state();

        self.init_session_runtime(session_id, cwd);
        self.sync_terminal_focus();
        self.persist_state();
    }

    fn remove_workspace(&mut self, workspace_id: WorkspaceId) {
        if self.workspaces.len() <= 1 {
            return;
        }
        let Some(idx) = self.workspaces.iter().position(|w| w.id == workspace_id) else {
            return;
        };
        self.closed_tabs.forget_workspace(workspace_id);

        let session_ids: Vec<SessionId> =
            self.workspaces[idx].sessions.iter().map(|s| s.id).collect();
        if let Some(tabs) = self.workspace_tabs.remove(&workspace_id) {
            self.drop_closed_files(&tabs.file_ids());
        }
        self.cleanup_sessions(&session_ids);
        self.workspaces.remove(idx);
        self.workspace_remotes.remove(&workspace_id);
        command_history::remove(&command_history::history_path(
            self.storage.config_dir(),
            workspace_id,
        ));

        if self.active_workspace == workspace_id {
            let next_idx = idx.min(self.workspaces.len().saturating_sub(1));
            self.active_workspace = self.workspaces[next_idx].id;
            let next_cwd = self.workspaces[next_idx].cwd.clone();
            self.palette.set_workspace_root(next_cwd.clone());
            self.explorer.set_root(next_cwd);
            self.refresh_active_workspace_links_state();
        }
        self.acknowledge_focused_agent();
        self.sync_terminal_focus();
        self.persist_state();
    }

    fn create_session_in_active_workspace_with_cwd(
        &mut self,
        kind: SessionKind,
        cwd_override: Option<PathBuf>,
    ) -> Option<(SessionId, String)> {
        self.session_counter += 1;
        let index = self.session_counter;
        let title = match kind {
            SessionKind::Shell => format!("Shell {index}"),
            SessionKind::Agent => format!("Agent {index}"),
        };

        let (session_id, cwd) = {
            let ws = self.active_workspace_mut()?;
            let cwd = cwd_override.unwrap_or_else(|| ws.cwd.clone());
            let id = ws.add_session(title.clone(), kind);
            if let Some(session) = ws.session_mut(id) {
                session.cwd = cwd.clone();
            }
            (id, cwd)
        };

        let display_mode = match kind {
            SessionKind::Shell => self.default_display_mode,
            SessionKind::Agent => DisplayMode::Raw,
        };
        self.session_display_modes.insert(session_id, display_mode);

        self.init_session_runtime(session_id, cwd);
        Some((session_id, title))
    }

    /// Folder the next tab/split should start in: the live cwd of the active session when the
    /// matching option is on, `None` (= workspace folder) otherwise.
    fn inherited_cwd(&self, split: bool) -> Option<PathBuf> {
        let enabled = if split {
            self.config.inherit_cwd_split
        } else {
            self.config.inherit_cwd_new_tab
        };
        if !enabled {
            return None;
        }
        self.active_live_cwd()
    }

    /// Pasta viva da sessao ativa: OSC 7 e, enquanto o shell nao saiu da pasta do workspace,
    /// o cwd real do processo.
    fn active_live_cwd(&self) -> Option<PathBuf> {
        let session = self.session_ref(self.active_session_id()?)?;
        let workspace_cwd = self.active_workspace().map(|w| w.cwd.as_path());
        // OSC 7 is the primary source; only when the session never moved away from the
        // workspace folder do we peek at the real process cwd (one symlink read, Shell only).
        let live = if session.kind == SessionKind::Shell
            && workspace_cwd.is_none_or(|ws| session.cwd == ws)
        {
            self.ptys.get(&session.id).and_then(|pty| pty.child_cwd())
        } else {
            None
        };
        resolve_inherited_cwd(true, Some(&session.cwd), live.as_deref())
    }

    fn open_new_tab(&mut self, kind: SessionKind) {
        let cwd = self.inherited_cwd(false);
        let Some((session_id, fallback_title)) =
            self.create_session_in_active_workspace_with_cwd(kind, cwd)
        else {
            return;
        };

        let ws_id = self.active_workspace;
        let tabs = self.workspace_tabs.entry(ws_id).or_default();
        tabs.open_tab(session_id, fallback_title);
        self.sync_terminal_focus();
        self.persist_state();
    }

    /// Relê as conexões SSH salvas e o `~/.ssh/config` para a paleta.
    fn refresh_ssh_targets(&mut self) {
        let ssh_config = orbit_core::ssh::user_ssh_config_path()
            .and_then(|p| orbit_core::ssh::read_ssh_config(&p));
        let targets = orbit_core::ssh::targets(&self.config.ssh_hosts, ssh_config.as_deref());
        self.palette.set_ssh_targets(targets);
    }

    /// Abre uma aba de shell e digita nela o `ssh` da conexão escolhida. A senha, se pedida,
    /// é digitada pelo usuário no próprio terminal e não passa pelo Orbit.
    fn connect_ssh(&mut self, name: &str) {
        let Some(target) = self.palette.ssh_target(name).cloned() else {
            self.block_notice = Some(trf("Conexão SSH {name} não encontrada", &[("name", &name)]));
            return;
        };
        let cwd = self.inherited_cwd(false);
        let Some((session_id, fallback_title)) =
            self.create_session_in_active_workspace_with_cwd(SessionKind::Shell, cwd)
        else {
            return;
        };
        let ws_id = self.active_workspace;
        self.workspace_tabs
            .entry(ws_id)
            .or_default()
            .open_tab(session_id, fallback_title);
        self.session_titles
            .insert(session_id, format!("ssh: {}", target.name));
        let quoting = self
            .session_shells
            .get(&session_id)
            .map(|shell| orbit_core::ssh::Quoting::for_shell(shell))
            .unwrap_or(orbit_core::ssh::Quoting::Posix);
        let mut line = orbit_core::ssh::command_line(&target.args, quoting);
        line.push('\r');
        // Digitado quando o shell já desenhou o prompt (ver flush_pending_agent_input).
        self.pending_agent_input
            .insert(session_id, (line.into_bytes(), Instant::now()));
        self.sync_terminal_focus();
        self.persist_state();
    }

    /// Abre uma aba de shell e digita `docker exec -it <container> sh` quando o prompt aparece.
    fn open_docker_shell(&mut self, id: &str) {
        let Some(c) = self.docker.container(id) else {
            return;
        };
        let Some(target) = c.exec_target().map(str::to_string) else {
            return;
        };
        let Some(mut line) = docker_panel::exec_line(&target) else {
            return;
        };
        let title = format!("docker: {}", c.name);
        self.docker.close();
        let cwd = self.inherited_cwd(false);
        let Some((session_id, fallback_title)) =
            self.create_session_in_active_workspace_with_cwd(SessionKind::Shell, cwd)
        else {
            return;
        };
        let ws_id = self.active_workspace;
        self.workspace_tabs
            .entry(ws_id)
            .or_default()
            .open_tab(session_id, fallback_title);
        self.session_titles.insert(session_id, title);
        line.push('\r');
        // Digitado quando o shell ja desenhou o prompt (ver flush_pending_agent_input).
        self.pending_agent_input
            .insert(session_id, (line.into_bytes(), Instant::now()));
        self.sync_terminal_focus();
        self.persist_state();
    }

    fn open_new_tab_in_dir(&mut self, kind: SessionKind, cwd: PathBuf) {
        let Some((session_id, fallback_title)) =
            self.create_session_in_active_workspace_with_cwd(kind, Some(cwd))
        else {
            return;
        };

        let ws_id = self.active_workspace;
        let tabs = self.workspace_tabs.entry(ws_id).or_default();
        tabs.open_tab(session_id, fallback_title);
        self.sync_terminal_focus();
        self.persist_state();
    }

    /// Junta as sessoes de agente do workspace ativo numa aba em grade.
    fn open_agent_grid(&mut self) {
        let ws_id = self.active_workspace;
        let agents: Vec<SessionId> = self
            .workspace_tabs
            .get(&ws_id)
            .map(|tabs| {
                tabs.tabs()
                    .iter()
                    .flat_map(TerminalTab::session_ids)
                    .filter(|sid| self.is_agent_session(*sid))
                    .collect()
            })
            .unwrap_or_default();
        if agents.len() < 2 {
            self.block_notice = Some(
                tr("Abra pelo menos dois agentes neste workspace para vê-los lado a lado").into(),
            );
            return;
        }
        let grid = self
            .workspace_tabs
            .entry(ws_id)
            .or_default()
            .gather_into_grid(&agents, tr("Agentes"));
        if grid.is_some() {
            self.sync_terminal_focus();
            self.persist_state();
        }
    }

    /// Desfaz uma grade (ou qualquer divisao): cada painel da aba ativa vira uma aba.
    fn split_active_tab_into_tabs(&mut self) {
        let ws_id = self.active_workspace;
        let titles: HashMap<SessionId, String> = self
            .workspaces
            .iter()
            .flat_map(|w| w.sessions.iter())
            .map(|s| (s.id, s.title.clone()))
            .collect();
        let Some(tabs) = self.workspace_tabs.get_mut(&ws_id) else {
            return;
        };
        let count =
            tabs.split_active_into_tabs(|sid| titles.get(&sid).cloned().unwrap_or_default());
        if count > 0 {
            self.sync_terminal_focus();
            self.persist_state();
        } else {
            self.block_notice = Some(tr("A aba atual tem um painel só").into());
        }
    }

    fn split_active_pane(&mut self, axis: pane_grid::Axis) {
        let has_active_tab = self
            .active_tabs()
            .and_then(TabManager::active_tab)
            .is_some();

        if !has_active_tab {
            self.open_new_tab(SessionKind::Shell);
            return;
        }

        let cwd = self.inherited_cwd(true);
        let Some((session_id, _)) =
            self.create_session_in_active_workspace_with_cwd(SessionKind::Shell, cwd)
        else {
            return;
        };

        let split_ok = self
            .active_tabs_mut()
            .and_then(|tabs| tabs.split_focused(axis, session_id))
            .is_some();

        if !split_ok {
            self.cleanup_sessions(&[session_id]);
        }

        self.sync_terminal_focus();
        self.persist_state();
    }

    fn close_focused_pane(&mut self) {
        // File tabs go through the unsaved-changes confirmation.
        if self.active_file_id().is_some() {
            if let Some(tab_id) = self.active_tab().map(|t| t.id) {
                self.request_close_tab(tab_id);
            }
            return;
        }
        let Some(tab) = self.active_tab() else {
            return;
        };
        let candidate = tab.focused_session().map(|sid| close_guard::Candidate {
            title: self.session_display_title(sid, tab.fallback_title()),
            activity: self.session_activity(sid),
        });
        // Último painel fecha a aba: o diálogo fala em aba.
        let target = if tab.pane_count() <= 1 {
            close_guard::Target::Tab(tab.id)
        } else {
            close_guard::Target::Pane(None)
        };
        if self.guard_close(candidate, target) {
            return;
        }
        self.close_focused_pane_now();
    }

    fn close_focused_pane_now(&mut self) {
        self.remember_closed_pane(None);
        let outcome = self
            .active_tabs_mut()
            .and_then(TabManager::close_focused_pane);
        if let Some(outcome) = outcome {
            self.cleanup_sessions(&outcome.closed_sessions);
            self.sync_terminal_focus();
            self.persist_state();
        }
    }

    fn close_pane(&mut self, pane: pane_grid::Pane) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let candidate = tab.terminal_parts().and_then(|(panes, _, fallback)| {
            let sid = *panes.get(pane)?;
            Some(close_guard::Candidate {
                title: self.session_display_title(sid, fallback),
                activity: self.session_activity(sid),
            })
        });
        let target = if tab.pane_count() <= 1 {
            close_guard::Target::Tab(tab.id)
        } else {
            close_guard::Target::Pane(Some(pane))
        };
        if self.guard_close(candidate, target) {
            return;
        }
        self.close_pane_now(pane);
    }

    /// Fecha a sessão de qualquer aba do workspace: traz a aba dela para a frente e
    /// fecha o painel, passando pela confirmação de comando ou agente rodando.
    fn close_session_from_sidebar(&mut self, session_id: SessionId) {
        let pane = self.active_tabs_mut().and_then(|tabs| {
            if !tabs.focus_session(session_id) {
                return None;
            }
            tabs.active_tab()
                .and_then(|tab| tab.contains_session(session_id))
        });
        let Some(pane) = pane else {
            return;
        };
        self.sync_terminal_focus();
        self.close_pane(pane);
    }

    fn close_pane_now(&mut self, pane: pane_grid::Pane) {
        self.remember_closed_pane(Some(pane));
        let outcome = self
            .active_tabs_mut()
            .and_then(|tabs| tabs.close_pane_in_active_tab(pane));
        if let Some(outcome) = outcome {
            self.cleanup_sessions(&outcome.closed_sessions);
            self.sync_terminal_focus();
            self.persist_state();
        }
    }

    fn close_tab(&mut self, tab_id: TabId) {
        self.remember_closed_tab(tab_id);
        let outcome = self
            .active_tabs_mut()
            .and_then(|tabs| tabs.close_tab(tab_id));
        if let Some(outcome) = outcome {
            self.cleanup_sessions(&outcome.closed_sessions);
            self.drop_closed_files(&outcome.closed_files);
            self.sync_terminal_focus();
            self.persist_state();
        }
    }

    fn close_exited_session(&mut self, session_id: SessionId) {
        let mut closed = Vec::new();
        for tabs in self.workspace_tabs.values_mut() {
            if let Some(outcome) = tabs.close_session(session_id) {
                closed.extend(outcome.closed_sessions);
                break;
            }
        }
        if !closed.contains(&session_id) {
            closed.push(session_id);
        }
        self.cleanup_sessions(&closed);
        self.sync_terminal_focus();
        self.persist_state();
    }

    /// Guarda os comandos das sessões que vão fechar no histórico do workspace, para o
    /// Ctrl+R continuar achando os comandos depois que a aba some.
    fn save_closed_session_history(&self, session_ids: &[SessionId]) {
        for ws in &self.workspaces {
            let records: Vec<_> = session_ids
                .iter()
                .filter(|sid| ws.sessions.iter().any(|s| s.id == **sid))
                .filter_map(|sid| self.terminals.get(sid))
                .flat_map(|t| t.blocks().blocks())
                .filter_map(command_history::HistoryRecord::from_block)
                .collect();
            if records.is_empty() {
                continue;
            }
            let path = command_history::history_path(self.storage.config_dir(), ws.id);
            // Falha de disco aqui só deixa o Ctrl+R sem os comandos desta aba.
            let _ = command_history::append(&path, records);
        }
    }

    fn cleanup_sessions(&mut self, session_ids: &[SessionId]) {
        self.save_closed_session_history(session_ids);
        for &sid in session_ids {
            if let Some(pty) = self.ptys.remove(&sid) {
                pty.close();
            }
            self.terminals.remove(&sid);
            self.composer.forget(sid);
            self.session_status.remove(&sid);
            self.session_titles.remove(&sid);
            self.title_settle.forget(&sid);
            self.session_shells.remove(&sid);
            self.session_display_modes.remove(&sid);
            self.session_inner_bounds.remove(&sid);
            self.agent_trackers.remove(&sid);
            self.notifier.forget(sid);
            self.bell_marks.remove(&sid);
            for ws in &mut self.workspaces {
                if ws.remove_session(sid).is_some() {
                    break;
                }
            }
        }
    }

    fn send_interrupt_to_active(&mut self) {
        if let Some(session_id) = self.active_session_id() {
            if let Some(tracker) = self.agent_trackers.get_mut(&session_id) {
                tracker.on_user_input();
            }
            if let Some(pty) = self.ptys.get(&session_id) {
                let _ = pty.send_interrupt();
            }
        }
    }

    /// Liga/desliga o modo foco: esconde sidebar, rail de atividades,
    /// inspetor e abas (ver view/view_topbar), preservando o estado anterior
    /// da sidebar e do inspetor, e aplica o zoom de fonte no painel focado.
    /// Nao persistido: reabrir o app comeca desligado.
    fn toggle_focus_mode(&mut self) {
        self.focus_mode
            .toggle(&mut self.sidebar_visible, &mut self.inspector_visible);
        // O zoom muda as metricas do painel focado; sem limpar, o canvas
        // cacheado pode desenhar com a fonte antiga ate a proxima saida.
        for term in self.terminals.values_mut() {
            term.invalidate_cache();
        }
    }

    /// Liga/desliga a transmissao de entrada para os paineis da aba ativa.
    /// O escopo e a aba (como o synchronize-panes do tmux): trocar de aba nao
    /// transmite na outra, e voltar a aba retoma a transmissao.
    fn toggle_broadcast_input(&mut self) {
        let Some(tab) = self.active_tab() else {
            self.block_notice =
                Some(tr("Abra uma aba de terminal para transmitir entrada").to_string());
            return;
        };
        if !tab.is_terminal() {
            self.block_notice =
                Some(tr("Abra uma aba de terminal para transmitir entrada").to_string());
            return;
        }
        let tab_id = tab.id;
        self.broadcast_tab = if self.broadcast_tab == Some(tab_id) {
            None
        } else {
            Some(tab_id)
        };
        self.block_notice = None;
    }

    /// Alvos de uma entrada vinda de `origin` na aba ativa (ver broadcast_targets).
    /// Escreve o texto colado no PTY da sessão (e dos alvos do broadcast), cada um
    /// codificado conforme o modo do próprio terminal (bracketed paste ligado só em alguns).
    fn paste_into_terminal(&mut self, session_id: SessionId, text: &str) {
        for target in self.broadcast_targets_for(session_id) {
            let mode = self
                .terminals
                .get(&target)
                .map(|t| t.emulator().mode())
                .unwrap_or_default();
            let payload = encode_paste(text, mode);
            if let Some(term) = self.terminals.get_mut(&target) {
                term.scroll_to_bottom();
                term.clear_selection();
                term.acknowledge_credential_prompt();
            }
            if let Some(tracker) = self.agent_trackers.get_mut(&target) {
                tracker.on_user_input();
            }
            self.write_to_pty(target, &payload);
        }
    }

    fn broadcast_targets_for(&self, origin: SessionId) -> Vec<SessionId> {
        let (active_tab_id, pane_sessions) = match self.active_tab() {
            Some(tab) => (Some(tab.id), tab.session_ids()),
            None => (None, Vec::new()),
        };
        broadcast_targets(
            self.broadcast_tab,
            active_tab_id,
            origin,
            &pane_sessions,
            |sid| self.ptys.contains_key(&sid),
            |sid| self.is_agent_session(sid),
        )
    }

    fn clear_active_terminal(&mut self) {
        let Some(session_id) = self.active_session_id() else {
            return;
        };
        if let Some(term) = self.terminals.get_mut(&session_id) {
            term.clear();
        }
        if let Some(session) = self.session_mut(session_id) {
            session.clear_blocks();
        }
        self.write_to_pty(session_id, &[0x0c]);
    }

    fn handle_terminal_event(
        &mut self,
        session_id: SessionId,
        event: TerminalEvent,
    ) -> Task<Message> {
        match event {
            TerminalEvent::Input(bytes) => {
                if bytes.as_slice() == b"\r" && self.config.prompt_natural_language {
                    if let Some(request) = self
                        .terminals
                        .get(&session_id)
                        .and_then(|t| t.prompt_input_text())
                        .and_then(|line| block_ai::prompt_request(&line))
                    {
                        return self.ask_ai_from_prompt(session_id, request);
                    }
                }
                self.block_notice = None;
                // Digitar mantem o cursor visivel; o piscar recomeca dai.
                self.cursor_blink_visible = true;
                // Com a transmissao ligada na aba, a entrada vai para todos os
                // paineis dela; desligada, so para a sessao de origem.
                for target in self.broadcast_targets_for(session_id) {
                    if let Some(term) = self.terminals.get_mut(&target) {
                        term.scroll_to_bottom();
                        term.clear_selection();
                        term.clear_block_focus();
                        term.acknowledge_credential_prompt();
                    }
                    if let Some(tracker) = self.agent_trackers.get_mut(&target) {
                        tracker.on_user_input();
                    }
                    self.write_to_pty(target, &bytes);
                }
            }
            TerminalEvent::Copy => {
                if let Some(text) = self
                    .terminals
                    .get(&session_id)
                    .and_then(|t| t.selection_text())
                {
                    return iced::clipboard::write(text);
                }
                // Sem seleção de texto, Ctrl+Shift+C copia o bloco focado como Markdown.
                if let Some(block_id) = self
                    .terminals
                    .get(&session_id)
                    .and_then(|t| t.blocks().selected_block().map(|b| b.id))
                {
                    return self.copy_block_markdown(session_id, block_id, true);
                }
            }
            TerminalEvent::Paste => {
                return iced::clipboard::read()
                    .map(move |text| Message::ClipboardPaste(session_id, text));
            }
            TerminalEvent::HoverChanged => {
                if let Some(term) = self.terminals.get_mut(&session_id) {
                    term.invalidate_cache();
                }
            }
            TerminalEvent::BlockAction(block_id, action) => {
                return self.handle_block_action(session_id, block_id, action);
            }
            TerminalEvent::ToggleBlockExpanded(block_id) => {
                if let Some(term) = self.terminals.get_mut(&session_id) {
                    term.toggle_block_expanded(block_id);
                }
            }
            TerminalEvent::Resize {
                cols,
                rows,
                inner_width,
                inner_height,
            } => {
                if inner_width > 0.0 && inner_height > 0.0 {
                    self.session_inner_bounds
                        .insert(session_id, (inner_width, inner_height));
                }
                if Some(session_id) == self.active_session_id() {
                    self.last_grid_size = GridSize::new(cols, rows);
                }
                self.resize_session(session_id, cols, rows);
            }
            TerminalEvent::Scroll(scroll) => {
                if let Some(term) = self.terminals.get_mut(&session_id) {
                    term.scroll_display(scroll);
                }
            }
            TerminalEvent::SelectionStart { col, row, side, ty } => {
                if let Some(term) = self.terminals.get_mut(&session_id) {
                    term.start_selection(col, row, side, ty);
                }
            }
            TerminalEvent::SelectionUpdate { col, row, side } => {
                if let Some(term) = self.terminals.get_mut(&session_id) {
                    term.update_selection(col, row, side);
                }
            }
            TerminalEvent::SelectionClear => {
                if let Some(term) = self.terminals.get_mut(&session_id) {
                    term.clear_selection();
                }
            }
            TerminalEvent::PromptClick { col, row } => {
                // Clicar no prompt ativo move o cursor do shell para o ponto
                // clicado; nunca transmite para outros paineis.
                let bytes = self
                    .terminals
                    .get(&session_id)
                    .and_then(|term| term.prompt_click_bytes(col, row));
                if let Some(bytes) = bytes {
                    self.cursor_blink_visible = true;
                    self.write_to_pty(session_id, &bytes);
                }
            }
            TerminalEvent::ScrollToBlock(block_id) => {
                if let Some(term) = self.terminals.get_mut(&session_id) {
                    term.scroll_to_block_start(block_id);
                }
            }
            TerminalEvent::SelectBlockAtLine(abs_line) => {
                self.block_notice = None;
                if let Some(term) = self.terminals.get_mut(&session_id) {
                    term.select_block_at_abs_line(abs_line);
                }
            }
            TerminalEvent::CtrlClick { col, row, shift } => {
                return self.open_path_link_from_terminal(session_id, col, row, shift);
            }
            TerminalEvent::PeekClick { col, row } => {
                return self.peek_link_from_terminal(session_id, col, row);
            }
            TerminalEvent::DropHere => {
                if let Some(drag) = self.explorer_drag.take() {
                    self.type_dropped_paths(session_id, &[drag.path]);
                    self.focus_session_anywhere(session_id);
                }
            }
        }
        Task::none()
    }

    /// Digita os caminhos soltos no prompt da sessão, entre aspas conforme o shell da
    /// aba, sem Enter.
    fn type_dropped_paths(&mut self, session_id: SessionId, paths: &[PathBuf]) {
        if !self.terminals.contains_key(&session_id) {
            return;
        }
        let is_windows = cfg!(windows);
        let shell = match self.session_ref(session_id) {
            Some(session) if session.kind == SessionKind::Agent => {
                drop_paths::drop_shell_for_agent(is_windows)
            }
            _ => {
                let program = self
                    .session_shells
                    .get(&session_id)
                    .cloned()
                    .unwrap_or_else(|| {
                        orbit_pty::resolve_shell_program(self.config.normalized_default_shell()).0
                    });
                drop_paths::drop_shell_for_program(&program, is_windows)
            }
        };
        let text = drop_paths::format_dropped_paths(paths, shell);
        if !text.is_empty() {
            self.paste_into_terminal(session_id, &text);
        }
    }

    fn sync_terminal_focus(&mut self) {
        let focused_session = if let Some(sid) = self.detached_focused_session() {
            Some(sid)
        } else if self.window_focused
            && !self.input_overlay_active()
            && self.floating_focused_session().is_some()
        {
            self.floating_focused_session()
        } else if self.window_focused && !self.input_overlay_active() {
            self.active_session_id()
        } else {
            None
        };

        for (&sid, term) in &mut self.terminals {
            term.set_focused(Some(sid) == focused_session);
        }
        self.clear_seen_bells();
    }

    /// Depois de cada mensagem: a aba ativa vai para o topo da ordem de uso do workspace
    /// (menos durante o alternador, para a lista nao mudar enquanto se escolhe).
    pub fn track_tab_mru(&mut self) {
        if self.tab_switcher.is_active() {
            return;
        }
        if let Some(tab) = self.active_tab().map(|t| t.id) {
            self.tab_mru.touch(self.active_workspace, tab);
        }
    }

    /// Ctrl+Tab / Ctrl+Shift+Tab: abre (ou avanca) o alternador com as abas recentes.
    fn press_tab_switcher(&mut self, backwards: bool) -> Task<Message> {
        if !self.tab_switcher.is_active() {
            // Abas presas em outra janela continuam na barra; a lista usa as mesmas abas.
            let tabs: Vec<TabId> = self
                .active_tabs()
                .map(|m| m.tabs().iter().map(|t| t.id).collect())
                .unwrap_or_default();
            let items = self.tab_mru.ordered(self.active_workspace, &tabs);
            self.tab_switcher.press(items, backwards, Instant::now());
        } else {
            self.tab_switcher
                .press(Vec::new(), backwards, Instant::now());
        }
        self.sync_terminal_focus();
        Task::none()
    }

    /// Ctrl solto ou clique: ativa a aba escolhida.
    fn finish_tab_switcher(&mut self) -> Task<Message> {
        let picked = self.tab_switcher.release();
        self.sync_terminal_focus();
        match picked {
            Some(tab) if self.active_tab().is_none_or(|t| t.id != tab) => {
                self.update(Message::SelectTab(tab))
            }
            _ => Task::none(),
        }
    }

    /// Lista do alternador: icone do tipo, titulo e estado do agente.
    fn view_tab_switcher(&self) -> Option<Element<'_, Message>> {
        if !self.tab_switcher.is_visible() {
            return None;
        }
        let switcher = self.tab_switcher.current()?;
        let tabs = self.active_tabs()?;
        let tokens = self.active_tokens;
        let mut list = Column::new().spacing(2);
        for (index, id) in switcher.items.iter().enumerate() {
            let Some(tab) = tabs.tab_by_id(*id) else {
                continue;
            };
            let selected = index == switcher.selected;
            let icon = match (tab.tool_kind(), self.tab_active_agent(tab)) {
                (Some(ToolTabKind::Notes), _) => Icon::FileMarkdown,
                (Some(ToolTabKind::Browser), _) => Icon::Globe,
                (Some(ToolTabKind::Orchestrator), _) => Icon::Agent,
                (Some(ToolTabKind::Git), _) => Icon::GitBranch,
                (None, Some(agent)) => icons::agent_icon(agent),
                (None, None) if tab.file_id().is_some() => Icon::FileText,
                (None, None) => Icon::Terminal,
            };
            let mut line = row![
                icons::icon(
                    icon,
                    14.0,
                    if selected {
                        tokens.text_primary
                    } else {
                        tokens.text_secondary
                    }
                ),
                text(truncate_single_line(&self.tab_display_title(tab), 40))
                    .size(13)
                    .font(tokens.font_regular())
                    .color(tokens.text_primary)
                    .wrapping(Wrapping::None)
                    .width(Length::Fill),
            ]
            .spacing(10)
            .align_y(Alignment::Center);
            if let Some(status) = self.tab_agent_status(tab) {
                line = line.push(
                    text(tr(status.label()).to_lowercase())
                        .size(11)
                        .font(tokens.font_regular())
                        .color(if status.is_waiting_input() {
                            tokens.warning
                        } else {
                            tokens.text_muted
                        })
                        .wrapping(Wrapping::None),
                );
            }
            list = list.push(
                button(line)
                    .width(Length::Fill)
                    .padding([6, 10])
                    .style(theme::palette_row_button(selected))
                    .on_press(Message::TabSwitcherPick(*id)),
            );
        }
        Some(
            container(
                scrollable(list)
                    .style(theme::subtle_scrollbar)
                    .height(Length::Shrink),
            )
            .padding(6)
            .width(Length::Fixed(360.0))
            .max_height(420.0)
            .style(theme::palette_card)
            .into(),
        )
    }

    fn resize_session(&mut self, session_id: SessionId, cols: u16, rows: u16) {
        let changed = self
            .terminals
            .get_mut(&session_id)
            .map(|t| t.resize(cols, rows))
            .unwrap_or(false);
        if changed {
            if let Some(tracker) = self.agent_trackers.get_mut(&session_id) {
                tracker.on_resize(Utc::now());
            }
            if let Some(pty) = self.ptys.get(&session_id) {
                let _ = pty.resize(cols, rows);
            }
        }
    }

    fn init_session_runtime(&mut self, session_id: SessionId, cwd: PathBuf) {
        let size = self.last_grid_size;
        let term = TerminalSession::new(session_id, size.cols, size.rows, &self.appearance);
        self.terminals.insert(session_id, term);

        let config = ShellConfig::for_cwd_with_shell(cwd, self.config.normalized_default_shell())
            .with_size(size.cols, size.rows)
            .with_extra_env(orbit_core::env_profiles::session_env());
        let waker = self.make_pty_waker();

        match LocalPtySession::spawn_with_waker(config, Some(waker)) {
            Ok(pty) => {
                let shell = pty.shell_name().to_string();
                self.session_shells.insert(session_id, shell.clone());
                self.session_status
                    .insert(session_id, format!("Connected ({shell})"));
                self.ptys.insert(session_id, pty);
            }
            Err(err) => {
                self.session_status
                    .insert(session_id, "PTY error".to_string());
                if let Some(term) = self.terminals.get_mut(&session_id) {
                    let _ = term.feed(format!("[spawn error] {err}\r\n").as_bytes());
                }
                if let Some(session) = self.session_mut(session_id) {
                    session.append_output(&format!("[spawn error] {err}\n"));
                    session.finish_active_block(Some(1));
                }
            }
        }
    }

    fn make_pty_waker(&self) -> PtyWaker {
        let tx_slot = Arc::clone(&self.pty_wakeup_tx);
        Arc::new(move || {
            if let Ok(slot) = tx_slot.lock() {
                if let Some(ref tx) = *slot {
                    let _ = tx.unbounded_send(());
                }
            }
        })
    }

    /// Writes what the pacer allows now and schedules the Enter it held back.
    fn run_remote_input_plan(
        &mut self,
        session_id: SessionId,
        plan: crate::remote_input::Plan,
    ) -> Task<Message> {
        self.write_to_pty(session_id, &plan.write);
        match plan.enter_after {
            Some(delay) => {
                Task::perform(async move { tokio::time::sleep(delay).await }, move |()| {
                    Message::RemoteEnterDue(session_id)
                })
            }
            None => Task::none(),
        }
    }

    fn write_to_pty(&mut self, session_id: SessionId, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        if let Some(tracker) = self.agent_trackers.get_mut(&session_id) {
            tracker.on_pty_write(bytes, Utc::now());
        }
        if let Some(pty) = self.ptys.get(&session_id) {
            if let Err(err) = pty.write_bytes(bytes) {
                if let Some(term) = self.terminals.get_mut(&session_id) {
                    let _ = term.feed(format!("\r\n[pty write error] {err}\r\n").as_bytes());
                }
            }
        }
    }

    fn drain_all_ptys(&mut self) -> Task<Message> {
        let ids: Vec<SessionId> = self.ptys.keys().copied().collect();
        let mut exited_sessions = Vec::new();
        let mut finished_commands: Vec<(SessionId, String, StdDuration, Option<i32>)> = Vec::new();
        let mut terminal_notifications: Vec<(SessionId, Option<String>, String)> = Vec::new();
        let mut bells: Vec<SessionId> = Vec::new();
        // Sessoes em que um pedido de senha ou confirmacao acabou de aparecer.
        let mut credential_prompts: Vec<SessionId> = Vec::new();
        // Sessoes cujo prompt acabou de ficar pronto (OSC 133 B).
        let mut prompt_ready: Vec<SessionId> = Vec::new();
        let mut tasks: Vec<Task<Message>> = Vec::new();
        let mut state_dirty = false;

        for session_id in ids {
            let events = if let Some(pty) = self.ptys.get(&session_id) {
                pty.drain_events()
            } else {
                Vec::new()
            };

            if events.is_empty() {
                continue;
            }

            let mut raw_bytes = Vec::new();
            let mut raw_chunks: Vec<(DateTime<Utc>, Vec<u8>)> = Vec::new();
            let mut term_writebacks: Vec<Vec<u8>> = Vec::new();

            for ev in events {
                match ev {
                    PtyEvent::Output(chunk, at) => {
                        raw_bytes.extend_from_slice(&chunk);
                        raw_chunks.push((DateTime::<Utc>::from(at), chunk));
                    }
                    PtyEvent::Osc133(Osc133Event::Notify { title, body }) => {
                        terminal_notifications.push((session_id, title, body));
                    }
                    PtyEvent::Osc133(osc_event) => {
                        // Feed OSC 133 events in parallel to orbit-core blocks (used by M2).
                        // Agent sessions run in raw mode: only track CWD updates if emitted.
                        if self.is_agent_session(session_id) {
                            if let Osc133Event::CwdChanged(cwd) = osc_event {
                                if let Some(session) = self.session_mut(session_id) {
                                    let next = PathBuf::from(cwd);
                                    if session.cwd != next {
                                        session.cwd = next;
                                        state_dirty = true;
                                    }
                                }
                            }
                        } else if let Some(session) = self.session_mut(session_id) {
                            if matches!(osc_event, Osc133Event::CommandStart) {
                                prompt_ready.push(session_id);
                            }
                            let finished = matches!(osc_event, Osc133Event::CommandFinished { .. });
                            apply_osc133_to_session(session, osc_event);
                            if finished {
                                if let Some(block) = session.blocks.last() {
                                    let dur =
                                        block.duration_at(Utc::now()).to_std().unwrap_or_default();
                                    finished_commands.push((
                                        session_id,
                                        block.command.clone(),
                                        dur,
                                        block.exit_code,
                                    ));
                                }
                            }
                        }
                    }
                    PtyEvent::Error(msg) => {
                        let text = format!("\r\n[pty error] {msg}\r\n").into_bytes();
                        raw_bytes.extend_from_slice(&text);
                        raw_chunks.push((Utc::now(), text));
                        if let Some(session) = self.session_mut(session_id) {
                            session.append_output(&format!("\n[pty error] {msg}\n"));
                            session.finish_active_block(Some(1));
                        }
                    }
                    PtyEvent::Exited => {
                        if let Some(session) = self.session_mut(session_id) {
                            session.finish_active_block(None);
                        }
                        exited_sessions.push(session_id);
                    }
                }
            }

            if !raw_bytes.is_empty() {
                let session_key = session_id.to_string();
                let size = self
                    .terminals
                    .get(&session_id)
                    .map(|term| term.size())
                    .unwrap_or(GridSize::DEFAULT);
                for (device_id, message) in self.remote.publish_terminal_output(
                    &session_key,
                    &raw_bytes,
                    (size.cols, size.rows),
                ) {
                    tasks.push(
                        self.remote
                            .send_task(device_id, message)
                            .map(Message::Remote),
                    );
                }
                if let Some(tracker) = self.agent_trackers.get_mut(&session_id) {
                    tracker.on_output(&raw_bytes, Utc::now());
                }
                let mut updated_cwd: Option<String> = None;
                if let Some(term) = self.terminals.get_mut(&session_id) {
                    let feed_res = term.feed_chunks(&raw_chunks);
                    if term.observe_credential_prompt(Utc::now()) {
                        credential_prompts.push(session_id);
                    }
                    updated_cwd = feed_res.cwd_changed;
                    if feed_res.block_finished {
                        state_dirty = true;
                    }
                    for term_ev in feed_res.term_events {
                        match term_ev {
                            TermEvent::PtyWrite(reply) => term_writebacks.push(reply),
                            TermEvent::ClipboardStore(text) => {
                                tasks.push(iced::clipboard::write(text));
                            }
                            TermEvent::Title(title) => {
                                let shown = self.session_titles.get(&session_id);
                                self.title_settle.request(
                                    session_id,
                                    Some(title),
                                    shown.map(String::as_str),
                                    Instant::now(),
                                );
                            }
                            TermEvent::ResetTitle => {
                                let shown = self.session_titles.get(&session_id);
                                self.title_settle.request(
                                    session_id,
                                    None,
                                    shown.map(String::as_str),
                                    Instant::now(),
                                );
                            }
                            TermEvent::Bell => bells.push(session_id),
                        }
                    }
                }
                if let Some(new_cwd) = updated_cwd {
                    if let Some(session) = self.session_mut(session_id) {
                        let next = PathBuf::from(new_cwd);
                        if session.cwd != next {
                            session.cwd = next;
                            state_dirty = true;
                        }
                    }
                }
                self.refresh_prompt_chips(session_id);
            }

            for reply in term_writebacks {
                self.write_to_pty(session_id, &reply);
            }
            if !raw_bytes.is_empty() {
                self.refresh_suggestion(session_id);
            }
        }

        for sid in bells {
            self.ring_bell(sid);
        }

        for (sid, title, body) in terminal_notifications {
            let in_view = self.session_in_view(sid);
            let tab_title = self.session_tab_title(sid);
            if let Some(n) = self.notifier.terminal_message(
                sid,
                title.as_deref(),
                &body,
                &tab_title,
                in_view,
                Instant::now(),
            ) {
                crate::notify::deliver(n);
            }
        }

        for sid in prompt_ready.iter().copied() {
            self.type_deep_link_text(sid);
        }
        for sid in credential_prompts {
            self.notify_credential_prompt(sid);
        }

        for (sid, command, dur, code) in finished_commands {
            if let Some(n) = self.notifier.command_finished(
                self.config.notify_long_commands,
                sid,
                &command,
                dur,
                code,
                Instant::now(),
            ) {
                crate::notify::deliver(n);
            }
            if code == Some(command_correction::NOT_FOUND_EXIT_CODE) {
                self.prepare_command_correction(sid);
            }
        }
        for sid in prompt_ready {
            self.type_command_correction(sid);
        }

        // Shell panes close automatically on exit; agent sessions stay open with Exited status.
        for id in exited_sessions {
            if self.is_agent_session(id) {
                if let Some(pty) = self.ptys.remove(&id) {
                    pty.close();
                }
                if let Some(tracker) = self.agent_trackers.get_mut(&id) {
                    tracker.on_exit();
                }
                self.session_status
                    .insert(id, AgentStatus::Exited.description().to_string());
                self.notify_agent_transition(id);
            } else {
                self.close_exited_session(id);
                state_dirty = false; // close_exited_session already persisted
            }
        }

        if state_dirty {
            self.persist_state();
        }

        if tasks.is_empty() {
            Task::none()
        } else {
            Task::batch(tasks)
        }
    }

    /// Leva para a aba os títulos OSC que pararam de mudar.
    fn apply_settled_titles(&mut self) {
        for (sid, title) in self.title_settle.settled(Instant::now()) {
            match title {
                Some(title) => {
                    self.session_titles.insert(sid, title);
                }
                None => {
                    self.session_titles.remove(&sid);
                }
            }
        }
    }

    fn tab_display_title(&self, tab: &TerminalTab) -> String {
        if let Some(doc) = tab.file_id().and_then(|id| self.editors.get(&id)) {
            return doc.file_name();
        }
        if let Some(viewer) = tab.file_id().and_then(|id| self.pdf_viewers.get(&id)) {
            return viewer.file_name();
        }
        if let Some(viewer) = tab.file_id().and_then(|id| self.image_viewers.get(&id)) {
            return viewer.file_name();
        }
        crate::tabs::resolve_tab_label(tab.custom_title.as_deref(), || {
            match tab.focused_session() {
                Some(sid) => self.session_display_title(sid, tab.fallback_title()),
                None => tr(tab.fallback_title()).to_string(),
            }
        })
    }

    /// Título da aba em duas partes (nome e, apagado ao lado, o shell), para abas de
    /// terminal sem título próprio. Arquivos, agentes e abas renomeadas ficam numa parte só.
    fn tab_display_parts(&self, tab: &TerminalTab) -> (String, Option<String>) {
        if tab.custom_title.is_some() || tab.file_id().is_some() || !tab.is_terminal() {
            return (self.tab_display_title(tab), None);
        }
        match tab.focused_session() {
            Some(sid) => self.session_display_parts(sid, tr(tab.fallback_title())),
            None => (self.tab_display_title(tab), None),
        }
    }

    /// [`Self::session_display_title`] em duas partes: nome e shell (apagado ao lado).
    fn session_display_parts(
        &self,
        session_id: SessionId,
        fallback: &str,
    ) -> (String, Option<String>) {
        if let Some(session) = self.session_ref(session_id) {
            if session.kind == SessionKind::Agent {
                return (session.title.clone(), None);
            }
        }
        let osc = self.session_titles.get(&session_id).map(String::as_str);
        let shell = self.session_shells.get(&session_id).map(String::as_str);
        let cwd = self.session_ref(session_id).map(|s| s.cwd.as_path());
        crate::tabs::tab_title_parts(osc, shell, cwd, fallback)
    }

    fn session_display_title(&self, session_id: SessionId, fallback: &str) -> String {
        if let Some(session) = self.session_ref(session_id) {
            if session.kind == SessionKind::Agent {
                return session.title.clone();
            }
        }
        let osc = self.session_titles.get(&session_id).map(String::as_str);
        let shell = self.session_shells.get(&session_id).map(String::as_str);
        let cwd = self.session_ref(session_id).map(|s| s.cwd.as_path());
        resolve_tab_title(osc, shell, cwd, fallback)
    }

    fn open_agent_picker(&mut self) {
        if self.palette.is_open() {
            self.palette.close();
        }
        self.settings_open = false;
        self.rescan_agents();
        self.agent_picker_open = true;
        self.sync_terminal_focus();
    }

    /// Resolve no PATH os agentes cadastrados e atualiza a paleta.
    fn refresh_custom_agents(&mut self) {
        self.custom_agent_paths = self
            .config
            .custom_agents
            .iter()
            .map(|a| (a.clone(), a.resolve()))
            .collect();
        self.palette.set_custom_agents(
            self.custom_agent_paths
                .iter()
                .filter(|(_, path)| path.is_some())
                .map(|(a, _)| (a.id.clone(), a.name.clone()))
                .collect(),
        );
    }

    /// Abre numa aba nova um agente cadastrado em Configurações > Agentes.
    fn launch_custom_agent(&mut self, id: &str) {
        self.agent_picker_open = false;
        if self.palette.is_open() {
            self.palette.close();
        }
        let Some(agent) = self
            .config
            .custom_agents
            .iter()
            .find(|a| a.id == id)
            .cloned()
        else {
            return;
        };
        let Some((session_id, cwd)) = self.active_workspace_mut().map(|ws| {
            (
                ws.add_custom_agent_session(&agent.id, &agent.name),
                ws.cwd.clone(),
            )
        }) else {
            return;
        };
        self.session_display_modes
            .insert(session_id, DisplayMode::Raw);
        self.start_custom_agent_runtime(session_id, &agent.id, cwd);
        let ws_id = self.active_workspace;
        self.workspace_tabs
            .entry(ws_id)
            .or_default()
            .open_tab(session_id, agent.name.clone());
        self.sync_terminal_focus();
        self.persist_state();
    }

    /// Roda o comando do agente cadastrado `id` no terminal da sessao; sem ele, explica no
    /// proprio terminal. A conversa sempre comeca do zero (o Orbit nao conhece a CLI).
    fn start_custom_agent_runtime(&mut self, session_id: SessionId, id: &str, cwd: PathBuf) {
        let size = self.last_grid_size;
        let mut term = TerminalSession::new(session_id, size.cols, size.rows, &self.appearance);
        let agent = self
            .config
            .custom_agents
            .iter()
            .find(|a| a.id == id)
            .cloned();
        let launch = agent
            .as_ref()
            .and_then(|a| Some((a.resolve()?, a.program_and_args()?.1)));
        let failure = match (&agent, launch) {
            (Some(agent), Some((path, args))) => {
                let config = ShellConfig::for_agent_with_args(
                    path.to_string_lossy().into_owned(),
                    args,
                    cwd,
                )
                .with_size(size.cols, size.rows)
                .with_extra_env(orbit_core::env_profiles::session_env());
                match LocalPtySession::spawn_with_waker(config, Some(self.make_pty_waker())) {
                    Ok(pty) => {
                        self.session_shells.insert(session_id, agent.name.clone());
                        self.ptys.insert(session_id, pty);
                        None
                    }
                    Err(err) => Some(trf(
                        "[agente] Não foi possível iniciar '{name}': {err}",
                        &[("name", &agent.name), ("err", &err)],
                    )),
                }
            }
            (Some(agent), None) => Some(trf(
                "[agente] Programa de '{name}' não encontrado: {command}",
                &[("name", &agent.name), ("command", &agent.command)],
            )),
            (None, _) => Some(
                tr("[agente] Este agente foi removido de Configurações > Agentes.").to_string(),
            ),
        };
        if let Some(message) = failure {
            let _ = term.feed(format!("{message}\r\n").as_bytes());
            self.session_status
                .insert(session_id, AgentStatus::Exited.description().to_string());
        }
        self.terminals.insert(session_id, term);
    }

    fn rescan_agents(&mut self) {
        self.refresh_custom_agents();
        self.detected_agents = detect_agents();
        self.palette.set_detected_agents(&self.detected_agents);
        let builtin_count = self.detected_agents.len();
        let custom_ok = |i: usize| {
            i.checked_sub(builtin_count)
                .and_then(|j| self.custom_agent_paths.get(j))
                .is_some_and(|(_, p)| p.is_some())
        };
        let selected = self.agent_picker_selected;
        let builtin_ok = self
            .detected_agents
            .get(selected)
            .is_some_and(DetectedAgent::is_available);
        if !builtin_ok && !custom_ok(selected) {
            let first_builtin = self
                .detected_agents
                .iter()
                .position(DetectedAgent::is_available);
            let first_custom = (builtin_count..builtin_count + self.custom_agent_paths.len())
                .find(|&i| custom_ok(i));
            self.agent_picker_selected = first_builtin
                .or(first_custom)
                .unwrap_or_else(|| first_available_agent_index(&self.detected_agents));
        }
    }

    fn move_agent_picker_selection(&mut self, delta: isize) {
        let builtin_count = self.detected_agents.len();
        let available_indices: Vec<usize> = self
            .detected_agents
            .iter()
            .enumerate()
            .filter_map(|(i, a)| a.is_available().then_some(i))
            .chain(
                self.custom_agent_paths
                    .iter()
                    .enumerate()
                    .filter_map(|(i, (_, p))| p.is_some().then_some(builtin_count + i)),
            )
            .collect();
        if available_indices.is_empty() {
            return;
        }
        let current_pos = available_indices
            .iter()
            .position(|&i| i == self.agent_picker_selected)
            .unwrap_or(0) as isize;
        let next_pos = (current_pos + delta).rem_euclid(available_indices.len() as isize) as usize;
        self.agent_picker_selected = available_indices[next_pos];
    }

    /// Abre o agente escolhido no iniciador; com "isolar em worktree" ligado, cria antes a
    /// branch e a worktree dele numa thread separada.
    fn launch_from_picker(&mut self, kind: AgentKind) -> Task<Message> {
        if !self.agent_picker_isolate {
            self.launch_agent(kind);
            return Task::none();
        }
        let Some(cwd) = self.active_workspace().map(|w| w.cwd.clone()) else {
            return Task::none();
        };
        self.agent_picker_open = false;
        self.block_notice = Some(tr("Criando a worktree do agente").to_string());
        self.sync_terminal_focus();
        Task::perform(
            git_panel::run_blocking(move || {
                agent_worktree::prepare(&cwd, kind, &agent_worktree::random_suffix())
                    .map_err(|e| e.to_string())
            }),
            move |result| {
                Message::IsolatedAgentReady(
                    kind,
                    result.unwrap_or_else(|| Err(tr("o git não respondeu").to_string())),
                )
            },
        )
    }

    fn view_agent_isolation_toggle(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        row![
            icons::icon(Icon::GitBranch, 14.0, tokens.text_secondary),
            column![
                ui_text(tr("Isolar em worktree"), tokens)
                    .size(12)
                    .color(tokens.text_primary),
                ui_text(
                    tr("Cria uma branch orbit/<agente> e uma pasta própria ao lado do repositório."),
                    tokens,
                )
                .size(11)
                .color(tokens.text_muted),
            ]
            .spacing(2),
            horizontal_space(),
            toggler(self.agent_picker_isolate)
                .size(18)
                .on_toggle(|_| Message::AgentPickerToggleIsolation),
        ]
        .spacing(10)
        .padding([2, 4])
        .align_y(Alignment::Center)
        .into()
    }

    fn launch_agent(&mut self, kind: AgentKind) {
        self.launch_agent_at(kind, None);
    }

    /// Abre uma aba de agente; `cwd` substitui a pasta do workspace (worktree isolada).
    fn launch_agent_at(&mut self, kind: AgentKind, cwd: Option<PathBuf>) -> Option<SessionId> {
        self.agent_picker_open = false;
        if self.palette.is_open() {
            self.palette.close();
        }

        let resolved_path = self
            .detected_agents
            .iter()
            .find(|a| a.kind == kind)
            .and_then(|a| a.resolved_path.clone())
            .or_else(|| {
                self.rescan_agents();
                self.detected_agents
                    .iter()
                    .find(|a| a.kind == kind)
                    .and_then(|a| a.resolved_path.clone())
            });

        let Some(binary_path) = resolved_path else {
            self.block_notice = Some(trf(
                "Agente '{name}' não encontrado no PATH",
                &[("name", &kind.binary())],
            ));
            self.sync_terminal_focus();
            return None;
        };

        let (session_id, cwd) = {
            let ws = self.active_workspace_mut()?;
            let cwd = cwd.unwrap_or_else(|| ws.cwd.clone());
            let id = ws.add_agent_session(kind);
            if let Some(session) = ws.session_mut(id) {
                session.cwd = cwd.clone();
            }
            (id, cwd)
        };

        self.session_display_modes
            .insert(session_id, DisplayMode::Raw);
        self.init_agent_runtime(session_id, kind, binary_path, cwd, LaunchMode::New);

        let ws_id = self.active_workspace;
        let tabs = self.workspace_tabs.entry(ws_id).or_default();
        tabs.open_tab(session_id, kind.tab_title());
        self.sync_terminal_focus();
        self.persist_state();
        Some(session_id)
    }

    fn restore_agent_runtime(
        &mut self,
        session_id: SessionId,
        agent_kind: Option<AgentKind>,
        cwd: PathBuf,
    ) {
        if let Some(kind) = agent_kind {
            if let Some(binary_path) = self
                .detected_agents
                .iter()
                .find(|a| a.kind == kind)
                .and_then(|a| a.resolved_path.clone())
            {
                self.init_agent_runtime(session_id, kind, binary_path, cwd, LaunchMode::Restore);
                return;
            }
            let size = self.last_grid_size;
            let mut term = TerminalSession::new(session_id, size.cols, size.rows, &self.appearance);
            let _ = term.feed(
                format!(
                    "[restore] {}\r\n",
                    trf(
                        "Agente '{name}' não encontrado no PATH.",
                        &[("name", &kind.binary())]
                    )
                )
                .as_bytes(),
            );
            self.terminals.insert(session_id, term);
            let mut tracker = AgentStateMachine::new(kind, Utc::now());
            tracker.on_exit();
            self.agent_trackers.insert(session_id, tracker);
            self.session_status
                .insert(session_id, AgentStatus::Exited.description().to_string());
        } else {
            self.init_session_runtime(session_id, cwd);
        }
    }

    fn init_agent_runtime(
        &mut self,
        session_id: SessionId,
        kind: AgentKind,
        binary_path: PathBuf,
        cwd: PathBuf,
        mode: LaunchMode,
    ) {
        let size = self.last_grid_size;
        let term = TerminalSession::new(session_id, size.cols, size.rows, &self.appearance);
        self.terminals.insert(session_id, term);

        let now = Utc::now();
        self.agent_launched_at.insert(session_id, now);
        let mut tracker = AgentStateMachine::new(kind, now);

        let program_str = binary_path.to_string_lossy().into_owned();
        let mut args = agent_resume::launch_args(kind, session_id, mode);
        if let Some(session) = self.session_ref(session_id) {
            args.extend(orbit_core::agent_options::option_args(
                kind,
                &session.agent_options,
            ));
            if kind == AgentKind::Claude {
                args.extend(orbit_core::agent_options::claude_default_args(
                    &self.config.claude_defaults,
                    &session.agent_options,
                ));
            }
        }
        let vaults = self.active_linked_vaults();
        if !vaults.is_empty() {
            let context = self.active_vault_context(None, 2000);
            args.extend(agent_resume::vault_launch_args(
                kind,
                &vaults,
                context.as_deref(),
                mode,
            ));
        }
        // Agente achado fora do PATH (app aberto pelo menu do sistema no Linux): a pasta dele
        // entra no PATH da sessao, para o CLI achar o `node` instalado junto (npm, nvm).
        let agent_path = binary_path
            .parent()
            .filter(|_| !cfg!(windows))
            .and_then(|dir| {
                let current = std::env::var("PATH").ok();
                orbit_core::path_with_agent_dir(current.as_deref(), dir, false)
            });
        let config = ShellConfig::for_agent_with_args(program_str, args, cwd)
            .with_size(size.cols, size.rows)
            .with_extra_env(orbit_core::env_profiles::session_env())
            .with_extra_env(agent_resume::vault_env(&vaults))
            .with_extra_env(agent_path.map(|path| ("PATH".to_string(), path)));
        let waker = self.make_pty_waker();

        match LocalPtySession::spawn_with_waker(config, Some(waker)) {
            Ok(pty) => {
                self.session_shells
                    .insert(session_id, kind.tab_title().to_string());
                self.session_status
                    .insert(session_id, tracker.status().description().to_string());
                self.ptys.insert(session_id, pty);
            }
            Err(err) => {
                tracker.on_exit();
                self.session_status
                    .insert(session_id, AgentStatus::Exited.description().to_string());
                if let Some(term) = self.terminals.get_mut(&session_id) {
                    let _ = term.feed(
                        format!("[agent spawn error ({})] {err}\r\n", kind.binary()).as_bytes(),
                    );
                }
            }
        }

        self.agent_trackers.insert(session_id, tracker);
    }

    /// Abre "Modelo e esforço" para `session`, ou para o painel focado; sem agente, avisa.
    fn open_agent_options(&mut self, session: Option<SessionId>) -> Task<Message> {
        let target = session.or_else(|| self.active_session_id());
        let Some((sid, kind, options)) = target.and_then(|sid| {
            let s = self.session_ref(sid)?;
            Some((sid, s.agent_kind?, s.agent_options.clone()))
        }) else {
            self.block_notice =
                Some(tr("Abra uma aba de agente para escolher o modelo").to_string());
            return Task::none();
        };
        if self.palette.is_open() {
            self.palette.close();
        }
        let mut used: Vec<String> = Vec::new();
        for s in self.workspaces.iter().flat_map(|w| &w.sessions) {
            if let Some(m) = s.agent_options.model.as_ref() {
                if s.agent_kind == Some(kind) && !used.contains(m) {
                    used.push(m.clone());
                }
            }
        }
        let task = self.agent_options.open(sid, kind, &options, &used);
        self.sync_terminal_focus();
        task.map(Message::AgentOptions)
    }

    /// Guarda a escolha e reinicia o agente com os argumentos novos.
    fn apply_agent_options(
        &mut self,
        session_id: SessionId,
        options: orbit_core::agent_options::AgentRunOptions,
    ) {
        let Some((kind, cwd)) = self.session_mut(session_id).and_then(|s| {
            s.agent_options = options;
            Some((s.agent_kind?, s.cwd.clone()))
        }) else {
            return;
        };
        if let Some(pty) = self.ptys.remove(&session_id) {
            pty.close();
        }
        self.terminals.remove(&session_id);
        self.agent_trackers.remove(&session_id);
        self.restore_agent_runtime(session_id, Some(kind), cwd);
        self.block_notice = Some(tr("Agente reiniciado com o novo modelo").to_string());
        self.sync_terminal_focus();
        self.persist_state();
    }

    fn is_agent_session(&self, session_id: SessionId) -> bool {
        self.agent_trackers.contains_key(&session_id)
            || self
                .session_ref(session_id)
                .is_some_and(|s| s.kind == SessionKind::Agent)
    }

    /// Agent CLI running in the session: the agent of an agent session, or one
    /// started by hand in a shell (its block is still running).
    fn session_active_agent(&self, session_id: SessionId) -> Option<AgentKind> {
        let session = self.session_ref(session_id)?;
        if let Some(kind) = session.agent_kind {
            return Some(kind);
        }
        let block = self.terminals.get(&session_id)?.blocks().blocks().last()?;
        if block.status != orbit_core::BlockStatus::Running {
            return None;
        }
        AgentKind::from_command_line(&block.command)
    }

    /// Agent shown on a tab: the focused pane's, else any split pane's.
    fn tab_active_agent(&self, tab: &TerminalTab) -> Option<AgentKind> {
        tab.focused_session()
            .and_then(|sid| self.session_active_agent(sid))
            .or_else(|| {
                tab.session_ids()
                    .into_iter()
                    .find_map(|sid| self.session_active_agent(sid))
            })
    }

    fn agent_status(&self, session_id: SessionId) -> AgentStatus {
        self.agent_trackers
            .get(&session_id)
            .map(AgentStateMachine::status)
            .unwrap_or(AgentStatus::Idle)
    }

    /// `OSC 9;4` progress of the tab: the focused pane first, else any split pane reporting one.
    fn tab_progress(&self, tab: &TerminalTab) -> Option<orbit_term::CommandProgress> {
        let of = |sid: SessionId| self.terminals.get(&sid).and_then(TerminalSession::progress);
        tab.focused_session()
            .and_then(of)
            .or_else(|| tab.session_ids().into_iter().find_map(of))
    }

    /// Chip discreto da aba de agente: mostra o modelo e o esforço escolhidos (ou só uma
    /// seta na aba ativa/sob o mouse) e abre "Modelo e esforço".
    fn view_agent_options_chip<'a>(
        &self,
        tab: &TerminalTab,
        emphasized: bool,
    ) -> Option<Element<'a, Message>> {
        let tokens = self.active_tokens;
        let sid = tab.focused_session()?;
        let session = self.session_ref(sid)?;
        session.agent_kind?;
        let summary = orbit_core::agent_options::summary(&session.agent_options);
        if summary.is_none() && !emphasized {
            return None;
        }
        let mut content = row![].spacing(3).align_y(Alignment::Center);
        if let Some(summary) = summary {
            content = content.push(
                text(truncate_single_line(&summary, 18))
                    .size(11)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted)
                    .wrapping(Wrapping::None),
            );
        }
        content = content.push(icons::icon(Icon::ChevronDown, 9.0, tokens.text_muted));
        Some(
            button(content)
                .padding([1, 3])
                .style(theme::tab_close_button)
                .on_press(Message::OpenAgentOptions(sid))
                .into(),
        )
    }

    fn tab_agent_status(&self, tab: &TerminalTab) -> Option<AgentStatus> {
        let sids = tab.session_ids();
        // Prioritize WaitingInput across any split pane in this tab so alerts are never hidden.
        for &sid in &sids {
            if self.session_credential_prompt(sid).is_some()
                || (self.is_agent_session(sid) && self.agent_status(sid).is_waiting_input())
            {
                return Some(AgentStatus::WaitingInput);
            }
        }
        if let Some(focused) = tab.focused_session() {
            if self.is_agent_session(focused) {
                return Some(self.agent_status(focused));
            }
        }
        sids.into_iter()
            .find(|&sid| self.is_agent_session(sid))
            .map(|sid| self.agent_status(sid))
    }

    fn needs_agent_tick(&self) -> bool {
        !self.pending_agent_input.is_empty()
            || self.agent_trackers.values().any(|t| {
                matches!(t.status(), AgentStatus::Running | AgentStatus::WaitingInput)
                    || t.has_pending_notification()
            })
    }

    /// Delivers queued agent input once the agent has started and gone quiet (its prompt is
    /// up), or after a timeout so the input is never lost.
    fn flush_pending_agent_input(&mut self) {
        if self.pending_agent_input.is_empty() {
            return;
        }
        let ready = self
            .pending_agent_input
            .iter()
            .filter(|(session_id, (_, queued_at))| {
                let elapsed = queued_at.elapsed();
                let quiet = self.agent_status(**session_id) != AgentStatus::Running;
                (elapsed >= StdDuration::from_millis(2_000) && quiet)
                    || elapsed >= StdDuration::from_secs(10)
            })
            .map(|(session_id, _)| *session_id)
            .collect::<Vec<_>>();
        for session_id in ready {
            if let Some((bytes, _)) = self.pending_agent_input.remove(&session_id) {
                if self.ptys.contains_key(&session_id) {
                    self.write_to_pty(session_id, &bytes);
                }
            }
        }
    }

    /// A aba da sessao esta diante do usuario: na janela destacada em foco ou na aba ativa da
    /// janela principal em foco.
    fn session_in_view(&self, sid: SessionId) -> bool {
        if let Some((_, detached)) = self.detached.focused() {
            return self
                .workspace_tabs
                .get(&detached.workspace)
                .and_then(|tabs| tabs.tab_by_id(detached.tab))
                .is_some_and(|tab| tab.contains_session(sid).is_some());
        }
        self.window_focused
            && !self.window_hidden
            && self
                .active_tab()
                .is_some_and(|tab| tab.contains_session(sid).is_some())
    }

    /// Nome da aba que contem a sessao, para o aviso dizer de onde veio.
    fn session_tab_title(&self, sid: SessionId) -> String {
        self.workspace_tabs
            .values()
            .flat_map(TabManager::tabs)
            .find(|tab| tab.contains_session(sid).is_some())
            .map(|tab| self.tab_display_title(tab))
            .unwrap_or_else(|| self.session_display_title(sid, "Terminal"))
    }

    /// Pedido de senha/confirmacao que aguarda o usuario nesta sessao.
    fn session_credential_prompt(&self, sid: SessionId) -> Option<&ActiveCredentialPrompt> {
        self.terminals
            .get(&sid)
            .and_then(TerminalSession::credential_prompt)
    }

    /// Aviso discreto de pedido de senha/confirmacao, so quando a aba nao esta na frente.
    /// O Orbit nunca responde sozinho: so avisa.
    fn notify_credential_prompt(&mut self, sid: SessionId) {
        if !self.config.notify_agent_events {
            return;
        }
        let Some(kind) = self.session_credential_prompt(sid).map(|p| p.kind) else {
            return;
        };
        let in_view = self.session_in_view(sid);
        let tab_title = self.session_tab_title(sid);
        let body = trf("Pedido de {kind}", &[("kind", &tr(kind.label()))]);
        if let Some(n) = self.notifier.terminal_message(
            sid,
            Some(tr("Aguardando você")),
            &body,
            &tab_title,
            in_view,
            Instant::now(),
        ) {
            crate::notify::deliver(n);
        }
    }

    /// Notifica (uma vez) quando um agente passa a aguardar voce ou encerra.
    fn notify_agent_transition(&mut self, sid: SessionId) {
        let Some((status, new_wait)) = self
            .agent_trackers
            .get(&sid)
            .map(|t| (t.status(), t.wait_is_new()))
        else {
            return;
        };
        let title = self
            .session_titles
            .get(&sid)
            .cloned()
            .unwrap_or_else(|| tr("Agente").to_string());
        if let Some(n) = self.notifier.agent_status(
            self.config.notify_agent_events,
            sid,
            status,
            new_wait,
            &title,
            Instant::now(),
        ) {
            crate::notify::deliver(n);
        }
    }

    fn tick_agent_statuses(&mut self) {
        let now = Utc::now();
        let mut any_waiting = false;
        for (&sid, tracker) in &mut self.agent_trackers {
            tracker.tick(now);
            let status = tracker.status();
            self.session_status
                .insert(sid, status.description().to_string());
            if status.is_waiting_input() || tracker.has_pending_notification() {
                any_waiting = true;
            }
        }
        if any_waiting {
            self.pulse_phase = !self.pulse_phase;
        } else {
            self.pulse_phase = false;
        }
        let sids: Vec<SessionId> = self.agent_trackers.keys().copied().collect();
        for sid in sids {
            self.notify_agent_transition(sid);
        }
    }

    fn acknowledge_focused_agent(&mut self) {
        if let Some(sid) = self.active_session_id() {
            if let Some(tracker) = self.agent_trackers.get_mut(&sid) {
                tracker.on_focus();
                self.session_status
                    .insert(sid, tracker.status().description().to_string());
            }
        }
    }

    fn focus_session_anywhere(&mut self, session_id: SessionId) {
        let target_ws = self
            .workspaces
            .iter()
            .find(|ws| ws.session(session_id).is_some())
            .map(|ws| ws.id);

        if let Some(ws_id) = target_ws {
            self.active_workspace = ws_id;
            if let Some(tabs) = self.workspace_tabs.get_mut(&ws_id) {
                tabs.focus_session(session_id);
            }
        }

        if let Some(tracker) = self.agent_trackers.get_mut(&session_id) {
            tracker.on_focus();
            self.session_status
                .insert(session_id, tracker.status().description().to_string());
        }

        self.sync_terminal_focus();
    }

    // ---------------------------------------------------------------------
    // Built-in text editor helpers
    // ---------------------------------------------------------------------

    fn active_file_id(&self) -> Option<FileId> {
        self.active_tabs().and_then(TabManager::active_file)
    }

    fn active_terminal_mut(&mut self) -> Option<&mut TerminalSession> {
        let id = self.active_session_id()?;
        self.terminals.get_mut(&id)
    }

    /// `true` quando o terminal ativo mostra os rótulos da seleção rápida.
    fn quick_select_open(&self) -> bool {
        self.active_file_id().is_none()
            && self
                .active_session_id()
                .and_then(|id| self.terminals.get(&id))
                .is_some_and(|t| t.quick_select().is_some())
    }

    /// Ctrl+Shift+Space: mostra (ou esconde) os rótulos sobre os alvos do terminal ativo.
    fn toggle_quick_select(&mut self) {
        if self.active_file_id().is_some() {
            return;
        }
        let Some(session_id) = self.active_session_id() else {
            return;
        };
        let blocks_mode = self.session_blocks_enabled(session_id);
        let appearance = self.appearance;
        let Some(term) = self.terminals.get_mut(&session_id) else {
            return;
        };
        if term.quick_select().is_some() {
            term.close_quick_select();
        } else {
            term.close_search();
            let hidden =
                crate::terminal::widget::quick_select_hidden_rows(term, &appearance, blocks_mode);
            if !term.open_quick_select(&self.link_detector, &hidden) {
                self.block_notice = Some(tr("Nada para selecionar na tela").to_string());
            }
        }
        self.sync_terminal_focus();
    }

    /// Letra de um rótulo: ao completar, copia o texto (ou cola no prompt com Shift).
    fn quick_select_key(&mut self, c: char, paste: bool) -> Task<Message> {
        let Some(session_id) = self.active_session_id() else {
            return Task::none();
        };
        let Some(term) = self.terminals.get_mut(&session_id) else {
            return Task::none();
        };
        let QuickSelectStep::Picked(text) = term.quick_select_type(c) else {
            return Task::none();
        };
        self.sync_terminal_focus();
        if paste {
            self.paste_into_terminal(session_id, &text);
            Task::none()
        } else {
            self.block_notice = Some(tr("Copiado").to_string());
            iced::clipboard::write(text)
        }
    }

    /// `true` quando o terminal ativo tem a barra de busca no scrollback aberta.
    fn terminal_search_open(&self) -> bool {
        self.active_file_id().is_none()
            && self
                .active_session_id()
                .and_then(|id| self.terminals.get(&id))
                .is_some_and(|t| t.search().is_some())
    }

    /// Abre (ou refoca) a busca no scrollback do terminal ativo.
    fn open_terminal_search(&mut self) -> Task<Message> {
        let Some(term) = self.active_terminal_mut() else {
            return Task::none();
        };
        term.open_search();
        let id = term.search().map(|s| s.input_id.clone());
        match id {
            Some(id) => text_input::focus(id),
            None => Task::none(),
        }
    }

    fn active_editor(&self) -> Option<&EditorDocument> {
        self.active_file_id().and_then(|id| self.editors.get(&id))
    }

    fn active_editor_mut(&mut self) -> Option<&mut EditorDocument> {
        let id = self.active_file_id()?;
        self.editors.get_mut(&id)
    }

    /// Pede um novo `git blame` do arquivo ativo quando o cache dele está velho.
    fn refresh_git_blame(&mut self) -> Task<Message> {
        if !self.git_blame.enabled() {
            return Task::none();
        }
        let Some(path) = self
            .active_editor()
            .filter(|doc| !doc.is_virtual())
            .map(|doc| doc.path.clone())
        else {
            return Task::none();
        };
        let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let Some(request) = self.git_blame.request(&path, mtime) else {
            return Task::none();
        };
        let path = request.path.clone();
        Task::perform(
            git_panel::run_blocking(move || orbit_core::git::blame_file(&path).ok()),
            move |lines| Message::GitBlameLoaded(request.clone(), lines.flatten()),
        )
    }

    /// Absolute line height (px) shared by the editor widget and its line-number gutter.
    fn editor_line_height(&self) -> f32 {
        (self.appearance.font_size * 1.5).round().max(12.0)
    }

    /// Close a tab, asking for confirmation first when it hosts a file with unsaved changes.
    fn request_close_tab(&mut self, tab_id: TabId) {
        let candidate = self
            .active_tabs()
            .and_then(|tabs| tabs.tab_by_id(tab_id))
            .map(|tab| close_guard::Candidate {
                title: self.tab_display_title(tab),
                activity: self.tab_activity(tab),
            });
        if self.guard_close(candidate, close_guard::Target::Tab(tab_id)) {
            return;
        }
        self.close_tab_checking_dirty(tab_id);
    }

    /// Abre o diálogo quando o que vai fechar ainda tem agente ou comando rodando
    /// (conforme Configurações > Terminal). `true` = fechamento adiado até a resposta.
    fn guard_close(
        &mut self,
        candidate: Option<close_guard::Candidate>,
        target: close_guard::Target<TabId, pane_grid::Pane, window::Id>,
    ) -> bool {
        let Some(candidate) = candidate else {
            return false;
        };
        if self.pending_close.is_some() {
            return true;
        }
        let affected = close_guard::affected(self.config.close_confirm, &[candidate], false);
        if affected.is_empty() {
            return false;
        }
        self.pending_close = Some(close_guard::PendingClose { target, affected });
        self.sync_terminal_focus();
        true
    }

    /// O que ainda roda na sessão: agente vivo ou bloco de comando sem fim.
    fn session_activity(&self, session_id: SessionId) -> Option<close_guard::Activity> {
        if !self.ptys.contains_key(&session_id) {
            return None;
        }
        if self
            .session_ref(session_id)
            .is_some_and(|s| s.kind == SessionKind::Agent)
        {
            return (self.agent_status(session_id) != AgentStatus::Exited)
                .then_some(close_guard::Activity::Agent);
        }
        let block = self.terminals.get(&session_id)?.blocks().blocks().last()?;
        if block.status != orbit_core::BlockStatus::Running {
            return None;
        }
        Some(if AgentKind::from_command_line(&block.command).is_some() {
            close_guard::Activity::Agent
        } else {
            close_guard::Activity::Command
        })
    }

    fn tab_activity(&self, tab: &TerminalTab) -> Option<close_guard::Activity> {
        close_guard::combine(
            tab.session_ids()
                .into_iter()
                .map(|sid| self.session_activity(sid)),
        )
    }

    /// Todas as abas de todos os workspaces: fechar a janela encerra todos os PTYs.
    fn window_close_candidates(&self) -> Vec<close_guard::Candidate> {
        let mut out = Vec::new();
        for tabs in self.workspace_tabs.values() {
            for tab in tabs.tabs() {
                out.push(close_guard::Candidate {
                    title: self.tab_display_title(tab),
                    activity: self.tab_activity(tab),
                });
            }
        }
        out
    }

    fn close_window_checking_dirty(&mut self, window_id: window::Id) -> Task<Message> {
        let dirty_files: Vec<FileId> = self
            .editors
            .values()
            .filter(|doc| doc.is_dirty())
            .map(|doc| doc.id)
            .collect();
        if !dirty_files.is_empty() && self.pending_dirty_close.is_none() {
            self.pending_dirty_close = Some(DirtyCloseAction::CloseWindow {
                window_id,
                dirty_files,
            });
            self.sync_terminal_focus();
            return Task::none();
        }
        self.finalize_window_close(window_id)
    }

    fn close_tab_checking_dirty(&mut self, tab_id: TabId) {
        let file_id = self
            .active_tabs()
            .and_then(|tabs| tabs.tab_by_id(tab_id))
            .and_then(TerminalTab::file_id);
        if let Some(file_id) = file_id {
            if self
                .editors
                .get(&file_id)
                .is_some_and(EditorDocument::is_dirty)
            {
                self.pending_dirty_close = Some(DirtyCloseAction::CloseTab { tab_id, file_id });
                self.sync_terminal_focus();
                return;
            }
        }
        self.close_tab(tab_id);
    }

    fn toggle_editor_preview(&mut self) {
        let Some(file_id) = self.active_file_id() else {
            return;
        };
        if self.previews.remove(&file_id).is_some() {
            return;
        }
        let Some(doc) = self.editors.get(&file_id) else {
            return;
        };
        let Some(kind) = crate::file_preview::PreviewKind::for_path(&doc.path) else {
            return;
        };
        let preview = crate::file_preview::FilePreview::new(kind, &doc.content.text());
        self.previews.insert(file_id, preview);
    }

    fn drop_closed_files(&mut self, file_ids: &[FileId]) {
        for id in file_ids {
            self.lsp_close_file(*id);
            self.editors.remove(id);
            self.previews.remove(id);
            self.image_viewers.remove(id);
            self.pdf_viewers.remove(id);
        }
    }

    /// Abre `file_id` no LSP quando a linguagem tem servidor (sem servidor: nada muda).
    fn lsp_open_file(&mut self, file_id: FileId, root: PathBuf) {
        let Some(doc) = self.editors.get(&file_id) else {
            return;
        };
        if LspLanguage::from_path(&doc.path).is_none() {
            return;
        }
        let text = doc.serialize_text();
        let path = doc.path.clone();
        let manager = self
            .lsp
            .entry(root.clone())
            .or_insert_with(|| LspManager::new(root.clone()));
        if manager.open_document(&path, &text) {
            self.lsp_files.insert(file_id, root);
        } else if !manager.is_open(&path) && manager.running_servers().is_empty() {
            self.lsp.remove(&root);
        }
    }

    fn lsp_close_file(&mut self, file_id: FileId) {
        self.lsp_pending.remove(&file_id);
        self.lsp_diags.remove(&file_id);
        let Some(root) = self.lsp_files.remove(&file_id) else {
            return;
        };
        if let (Some(doc), Some(manager)) = (self.editors.get(&file_id), self.lsp.get_mut(&root)) {
            manager.close_document(&doc.path);
        }
        if !self.lsp_files.values().any(|r| *r == root) {
            // Ultimo arquivo do workspace: encerra os servidores.
            if let Some(mut manager) = self.lsp.remove(&root) {
                manager.shutdown();
            }
        }
        if self.lsp_files.is_empty() {
            self.lsp_list_open = false;
        }
    }

    fn lsp_tick(&mut self) {
        let pending: Vec<FileId> = self.lsp_pending.drain().collect();
        for id in pending {
            let (Some(doc), Some(root)) = (self.editors.get(&id), self.lsp_files.get(&id)) else {
                continue;
            };
            if let Some(manager) = self.lsp.get_mut(root) {
                manager.change_document(&doc.path, &doc.serialize_text());
            }
        }
        for (id, root) in &self.lsp_files {
            let (Some(doc), Some(manager)) = (self.editors.get(id), self.lsp.get(root)) else {
                continue;
            };
            let diags = manager.diagnostics(&doc.path);
            if diags.is_empty() {
                self.lsp_diags.remove(id);
            } else if self.lsp_diags.get(id) != Some(&diags) {
                self.lsp_diags.insert(*id, diags);
            }
        }
    }

    fn finalize_window_close(&mut self, window_id: window::Id) -> Task<Message> {
        self.pending_dirty_close = None;
        self.persist_config();
        self.persist_state();
        self.save_scrollbacks_now();
        for pty in self.ptys.values() {
            pty.close();
        }
        for (_, mut manager) in self.lsp.drain() {
            manager.shutdown();
        }
        self.native_browser.shutdown();
        // Com `iced::daemon` fechar a janela principal nao encerra o app sozinho, e as
        // janelas destacadas fecham junto.
        Task::batch([window::close(window_id), iced::exit()])
    }

    /// Resolve the pending "unsaved changes" confirmation (save or discard, then proceed).
    fn resolve_dirty_close(&mut self, save: bool) -> Task<Message> {
        let Some(action) = self.pending_dirty_close.take() else {
            return Task::none();
        };
        match action {
            DirtyCloseAction::CloseTab { tab_id, file_id } => {
                if save {
                    if let Some(doc) = self.editors.get_mut(&file_id) {
                        if let Err(err) = doc.save() {
                            self.block_notice = Some(err);
                            self.sync_terminal_focus();
                            return Task::none();
                        }
                    }
                }
                self.close_tab(tab_id);
                Task::none()
            }
            DirtyCloseAction::CloseWindow {
                window_id,
                dirty_files,
            } => {
                if save {
                    for id in &dirty_files {
                        if let Some(doc) = self.editors.get_mut(id) {
                            if let Err(err) = doc.save() {
                                self.block_notice = Some(err);
                                self.sync_terminal_focus();
                                return Task::none();
                            }
                        }
                    }
                }
                self.finalize_window_close(window_id)
            }
        }
    }

    /// Sessões paradas há mais de dez minutos e fora da aba visível têm as
    /// linhas antigas do histórico comprimidas, liberando a memória da grade.
    fn compact_idle_scrollback(&mut self) {
        let visible: HashSet<SessionId> = self
            .active_tab()
            .map(|t| t.session_ids().into_iter().collect())
            .unwrap_or_default();
        let now = std::time::Instant::now();
        for (id, term) in self.terminals.iter_mut() {
            if visible.contains(id) {
                continue;
            }
            term.compact_if_idle(now);
        }
    }

    fn open_full_scrollback(&mut self, session_id: SessionId) -> Task<Message> {
        let Some(term) = self.terminals.get(&session_id) else {
            return Task::none();
        };
        let text = term.emulator().full_scrollback_text();
        let title = self
            .session_ref(session_id)
            .map(|s| self.session_display_title(session_id, &s.title))
            .unwrap_or_else(|| "terminal".to_string());
        self.open_virtual_buffer(
            trf("{title} (histórico completo)", &[("title", &title)]),
            &text,
        )
    }

    fn save_scrollback(&mut self) -> Task<Message> {
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        let title = self.tab_display_title(tab);
        let Some(term) = self
            .active_session_id()
            .and_then(|id| self.terminals.get(&id))
        else {
            self.block_notice = Some(tr("Nenhum terminal ativo").to_string());
            return Task::none();
        };
        let text = term.emulator().full_scrollback_text();
        if text.trim().is_empty() {
            self.block_notice = Some(tr("Terminal sem saída").to_string());
            return Task::none();
        }
        self.block_notice = None;
        let name = suggested_scrollback_file_name(&title);
        let start_dir = self.active_workspace_root();
        Task::perform(pick_scrollback_save_file(start_dir, name), move |p| {
            Message::ScrollbackPicked(p, text.clone())
        })
    }

    fn save_active_editor(&mut self) -> Task<Message> {
        if let Some(doc) = self.active_editor().filter(|d| d.is_virtual()) {
            let id = doc.id;
            let name = suggested_virtual_file_name(&doc.file_name());
            let start_dir = self.active_workspace_root();
            return Task::perform(pick_virtual_save_file(start_dir, name), move |p| {
                Message::VirtualSavePicked(id, p)
            });
        }
        let result = match self.active_editor_mut() {
            Some(doc) => doc.save(),
            None => return Task::none(),
        };
        match result {
            Ok(()) => {
                self.block_notice = None;
                if let Some(id) = self.active_file_id() {
                    if self.lsp_files.contains_key(&id) {
                        self.lsp_pending.insert(id);
                    }
                }
                if self.explorer.is_open() {
                    self.explorer.refresh_git_status();
                }
            }
            Err(err) => self.block_notice = Some(err),
        }
        Task::none()
    }

    /// Roda uma substituicao (ou o desfazer dela) no editor ativo e rola ate o resultado.
    /// `step` devolve `None` quando nada mudou.
    fn editor_replace_step(
        &mut self,
        step: impl FnOnce(&mut EditorDocument, f32) -> Option<scrollable::AbsoluteOffset>,
    ) -> Task<Message> {
        let lh = self.editor_line_height();
        let Some(file_id) = self.active_file_id() else {
            return Task::none();
        };
        let Some(doc) = self.editors.get_mut(&file_id) else {
            return Task::none();
        };
        let Some(offset) = step(doc, lh) else {
            return Task::none();
        };
        let scroll_id = doc.scroll_id.clone();
        if self.lsp_files.contains_key(&file_id) {
            self.lsp_pending.insert(file_id);
        }
        scrollable::scroll_to(scroll_id, offset)
    }

    fn open_find_in_active_editor(&mut self) -> Task<Message> {
        let lh = self.editor_line_height();
        let Some(doc) = self.active_editor_mut() else {
            return Task::none();
        };
        // Seed the query with a single-line selection, like most editors do.
        if let Some(selection) = doc.content.selection() {
            if !selection.is_empty() && !selection.contains('\n') && selection.len() <= 200 {
                doc.set_find_query(selection);
            }
        }
        doc.open_find();
        let input_id = doc.find_input_id.clone();
        let scroll_id = doc.scroll_id.clone();
        let scroll = doc
            .focus_current_match(lh)
            .map(|offset| scrollable::scroll_to(scroll_id, offset))
            .unwrap_or_else(Task::none);
        Task::batch([text_input::focus(input_id), scroll])
    }

    /// Points the palette at the active workspace and indexes its files in the background
    /// when they aren't indexed yet (or the workspace changed).
    fn index_palette_files(&mut self) -> Task<Message> {
        let Some(root) = self.active_workspace_root() else {
            return Task::none();
        };
        self.palette.set_workspace_root(root.clone());
        if self.palette.files_root() == Some(root.as_path()) {
            return Task::none();
        }
        Task::perform(index_workspace_files(root), |(root, files)| {
            Message::PaletteFilesIndexed(root, files)
        })
    }

    /// Runs one action of the palette's file submenu.
    fn run_palette_file_action(
        &mut self,
        action: FileAction,
        target: FileActionTarget,
    ) -> Task<Message> {
        match action {
            FileAction::OpenInEditor => {
                self.open_file_in_active_workspace(target.path, target.line, None)
            }
            FileAction::OpenInVsCode | FileAction::OpenInCursor => {
                let editor = if action == FileAction::OpenInVsCode {
                    ExternalEditor::VsCode
                } else {
                    ExternalEditor::Cursor
                };
                self.open_in_external_editor(editor, &target.path, target.line);
                Task::none()
            }
            FileAction::CopyRelativePath => {
                self.block_notice = Some(tr("Caminho relativo copiado").to_string());
                iced::clipboard::write(target.relative)
            }
            FileAction::CopyAbsolutePath => {
                self.block_notice = Some(tr("Caminho absoluto copiado").to_string());
                iced::clipboard::write(target.path.display().to_string())
            }
            FileAction::RevealInExplorer => {
                if !self.explorer.is_open() {
                    self.explorer.toggle();
                }
                if self.explorer.reveal(&target.path) {
                    self.active_activity = ActivityItem::Files;
                    self.sidebar_visible = true;
                } else {
                    self.block_notice =
                        Some(tr("O arquivo está fora da pasta do explorador").to_string());
                }
                Task::none()
            }
            FileAction::InsertMention => {
                let Some(session) = self
                    .active_session_id()
                    .filter(|id| self.terminals.contains_key(id))
                else {
                    self.block_notice =
                        Some(tr("Abra uma aba de agente para inserir o caminho").to_string());
                    return Task::none();
                };
                if !self.composer.is_open_for(session) {
                    self.composer.open(session);
                    let root = self
                        .session_ref(session)
                        .map(|s| s.cwd.clone())
                        .filter(|p| p.is_dir())
                        .or_else(|| self.active_workspace_root());
                    if let Some(root) = root {
                        self.composer.load_files(&root);
                    }
                }
                self.composer
                    .insert_text(&mention_for_path(&target.relative));
                self.sync_terminal_focus();
                focus_code_editor()
            }
            FileAction::OpenDiff => {
                let cwd = self
                    .active_live_cwd()
                    .or_else(|| self.active_workspace_root());
                self.git.open_at(cwd, target.path).map(Message::Git)
            }
        }
    }

    /// Opens a folder or a file in VS Code / Cursor, inside the workspace folder's window.
    fn open_in_external_editor(
        &mut self,
        editor: ExternalEditor,
        target: &Path,
        line: Option<usize>,
    ) {
        let root = self.active_workspace_root();
        let folder = root.as_deref().filter(|root| target.starts_with(root));
        self.block_notice = Some(match editor.open(target, line, folder) {
            Ok(()) => trf("Abrindo no {editor}", &[("editor", &editor.label())]),
            Err(err) => err,
        });
    }

    fn active_workspace_root(&self) -> Option<PathBuf> {
        self.active_workspace().map(|w| w.cwd.clone())
    }

    fn trigger_open_file_dialog(&mut self) -> Task<Message> {
        self.file_finder.close();
        if self.palette.is_open() {
            self.palette.close();
        }
        self.sync_terminal_focus();
        let start_dir = self
            .active_session_id()
            .and_then(|sid| self.session_ref(sid).map(|s| s.cwd.clone()))
            .or_else(|| self.active_workspace_root());
        Task::perform(pick_open_file(start_dir), Message::FileDialogPicked)
    }

    fn toggle_file_finder(&mut self) -> Task<Message> {
        if self.file_finder.is_open() {
            self.file_finder.close();
            self.sync_terminal_focus();
            return Task::none();
        }
        let Some(root) = self.active_workspace_root() else {
            return Task::none();
        };
        self.agent_picker_open = false;
        self.settings_open = false;
        if self.palette.is_open() {
            self.palette.close();
        }
        self.clear_theme_preview();
        self.file_finder.open_for_root(root.clone());
        self.sync_terminal_focus();

        let focus = text_input::focus(self.file_finder.input_id());
        let index = Task::perform(index_workspace_files(root), |(root, files)| {
            Message::QuickOpenIndexed(root, files)
        });
        Task::batch([focus, index])
    }

    /// Open `path` in an editor tab of the active workspace (or focus it when already open),
    /// optionally jumping to a 1-based `line`/`col`.
    fn open_file_in_active_workspace(
        &mut self,
        path: PathBuf,
        line: Option<usize>,
        col: Option<usize>,
    ) -> Task<Message> {
        let path = dunce::canonicalize(&path).unwrap_or(path);
        let existing = self.active_tabs().and_then(|tabs| {
            tabs.file_ids().into_iter().find(|id| {
                self.editors.get(id).is_some_and(|doc| doc.path == path)
                    || self.image_viewers.get(id).is_some_and(|v| v.path == path)
                    || self.pdf_viewers.get(id).is_some_and(|v| v.path == path)
            })
        });
        if existing.is_none() && crate::image_viewer::is_image_path(&path) {
            return self.open_image_tab(path);
        }
        if existing.is_none() && pdf_viewer::is_pdf_path(&path) {
            return self.open_pdf_tab(path);
        }

        let file_id = match existing {
            Some(id) => {
                if let Some(tabs) = self.active_tabs_mut() {
                    tabs.focus_file(id);
                }
                id
            }
            None => match EditorDocument::from_file(path) {
                Ok(doc) => {
                    let id = doc.id;
                    self.editors.insert(id, doc);
                    if let Some(root) = self.active_workspace_root() {
                        self.lsp_open_file(id, root);
                    }
                    self.workspace_tabs
                        .entry(self.active_workspace)
                        .or_default()
                        .open_file_tab(id);
                    id
                }
                Err(err) => {
                    self.block_notice = Some(err);
                    return Task::none();
                }
            },
        };

        self.block_notice = None;
        self.sync_terminal_focus();
        self.persist_state();

        let lh = self.editor_line_height();
        if let (Some(line), Some(doc)) = (line, self.editors.get_mut(&file_id)) {
            let offset = doc.goto_line_and_col(line, col, 0, lh);
            return Task::batch([
                scrollable::scroll_to(doc.scroll_id.clone(), offset),
                focus_code_editor(),
            ]);
        }
        focus_code_editor()
    }

    /// Abre um PDF numa aba de previa (somente leitura) do workspace ativo.
    fn open_pdf_tab(&mut self, path: PathBuf) -> Task<Message> {
        match PdfViewer::open(uuid::Uuid::new_v4(), path) {
            Ok(mut viewer) => {
                let id = viewer.id;
                let start = viewer.start().map(move |msg| Message::Pdf(id, msg));
                self.pdf_viewers.insert(id, viewer);
                self.workspace_tabs
                    .entry(self.active_workspace)
                    .or_default()
                    .open_file_tab(id);
                self.block_notice = None;
                self.sync_terminal_focus();
                self.persist_state();
                start
            }
            Err(err) => {
                self.block_notice = Some(err);
                Task::none()
            }
        }
    }

    /// Abre uma imagem numa aba de visualização (somente leitura) do workspace ativo.
    fn open_image_tab(&mut self, path: PathBuf) -> Task<Message> {
        match crate::image_viewer::ImageViewer::open(uuid::Uuid::new_v4(), path) {
            Ok(viewer) => {
                let id = viewer.id;
                self.image_viewers.insert(id, viewer);
                self.workspace_tabs
                    .entry(self.active_workspace)
                    .or_default()
                    .open_file_tab(id);
                self.block_notice = None;
                self.sync_terminal_focus();
                self.persist_state();
            }
            Err(err) => self.block_notice = Some(err),
        }
        Task::none()
    }

    /// Ctrl+click in a terminal: open any detected smart link (URL, AB#1234, #123,
    /// owner/repo#123, `path:line[:col]`, `[[note]]`, or custom `links.toml` rule) under the mouse.
    /// Holding Shift (`Ctrl+Shift+click`) forces opening web URLs in the system browser.
    fn open_path_link_from_terminal(
        &mut self,
        session_id: SessionId,
        col: usize,
        row: usize,
        external: bool,
    ) -> Task<Message> {
        // Hyperlink explícito (OSC 8) vence o texto detectado na linha.
        if let Some(link) = self
            .terminals
            .get(&session_id)
            .and_then(|t| t.emulator().hyperlink_at(col, row))
        {
            return self.open_terminal_hyperlink(&link, external);
        }
        let Some((line_text, char_col)) = self
            .terminals
            .get(&session_id)
            .and_then(|t| t.emulator().viewport_logical_line_with_col(row, col))
        else {
            return Task::none();
        };
        let base = self
            .session_ref(session_id)
            .map(|s| s.cwd.clone())
            .or_else(|| self.active_workspace_root())
            .unwrap_or_else(|| PathBuf::from("."));

        if let Some(detected) =
            self.link_detector
                .detect_at_char_col(&line_text, char_col, &self.active_link_context)
        {
            return self.open_detected_link(detected.target, &base, external);
        }

        // Fallback: allow opening arbitrary existing filenames under the cursor even without
        // a known file extension or `:line` suffix.
        if let Some(link) = extract_path_link_at_col(&line_text, char_col) {
            let ws_root = self.active_workspace_root();
            if let Some(path) = resolve_path_link(&link, &base, ws_root.as_deref()) {
                return self.open_file_in_active_workspace(path, link.line, link.col);
            }
            self.block_notice = Some(trf(
                "Arquivo não encontrado: {path}",
                &[("path", &link.raw_path)],
            ));
            return Task::none();
        }

        self.block_notice = Some(tr("Nenhum link ou arquivo sob o cursor").to_string());
        Task::none()
    }

    /// Ctrl+clique num hyperlink OSC 8. `file://` só abre arquivo existente
    /// dentro do workspace, no editor; o resto passa pela checagem de link
    /// suspeito (incluindo texto que mostra outro site) antes de abrir.
    fn open_terminal_hyperlink(
        &mut self,
        link: &orbit_term::TerminalHyperlink,
        external: bool,
    ) -> Task<Message> {
        let uri = link.uri.trim();
        if let Some(path) = file_uri_path(uri) {
            let inside = self
                .active_workspace_root()
                .and_then(|root| file_in_workspace(&path, &root));
            return match inside {
                Some(file) => self.open_file_in_active_workspace(file, None, None),
                None => {
                    self.block_notice = Some(trf(
                        "Link de arquivo fora do workspace não é aberto: {path}",
                        &[("path", &path.display())],
                    ));
                    Task::none()
                }
            };
        }
        if is_blocked_link_scheme(uri) {
            self.open_web_url(uri, external);
            return Task::none();
        }
        if let Some(suspicious) = suspicious_hyperlink(&link.text, uri) {
            self.pending_link_open = Some(PendingLinkOpen {
                url: uri.to_string(),
                external,
                suspicious,
            });
            self.sync_terminal_focus();
            return Task::none();
        }
        self.open_web_url_confirmed(uri, external);
        Task::none()
    }

    /// Shift+clique num link web do terminal: abre a prévia rápida (Peek).
    /// Sem link web sob o cursor, o clique segue como seleção normal.
    fn peek_link_from_terminal(
        &mut self,
        session_id: SessionId,
        col: usize,
        row: usize,
    ) -> Task<Message> {
        if let Some(link) = self
            .terminals
            .get(&session_id)
            .and_then(|t| t.emulator().hyperlink_at(col, row))
        {
            let uri = link.uri.trim().to_string();
            if !peek_supports_url(&uri) {
                self.block_notice =
                    Some(tr("A prévia rápida funciona só com links http e https").to_string());
                return Task::none();
            }
            if let Some(term) = self.terminals.get_mut(&session_id) {
                term.clear_selection();
            }
            let suspicious = suspicious_hyperlink(&link.text, &uri).map(|s| s.reason().to_string());
            let task = self.peek.open(&uri, suspicious).map(Message::Peek);
            self.sync_terminal_focus();
            return task;
        }
        let Some((line_text, char_col)) = self
            .terminals
            .get(&session_id)
            .and_then(|t| t.emulator().viewport_logical_line_with_col(row, col))
        else {
            return Task::none();
        };
        let Some(LinkTarget::Url(url)) = self
            .link_detector
            .detect_at_char_col(&line_text, char_col, &self.active_link_context)
            .map(|d| d.target)
        else {
            return Task::none();
        };
        if !peek_supports_url(&url) {
            self.block_notice =
                Some(tr("A prévia rápida funciona só com links http e https").to_string());
            return Task::none();
        }
        if let Some(term) = self.terminals.get_mut(&session_id) {
            term.clear_selection();
        }
        let suspicious = suspicious_link(&url).map(|s| s.reason().to_string());
        let task = self.peek.open(&url, suspicious).map(Message::Peek);
        self.sync_terminal_focus();
        task
    }

    /// Ctrl+click inside the text editor: open any smart link under the cursor on the clicked line.
    /// Holding Shift (`Ctrl+Shift+click`) forces opening web URLs in the system browser.
    fn open_link_from_editor(&mut self, file_id: FileId, external: bool) -> Task<Message> {
        let Some((line_text, col_idx, file_dir)) = self.editors.get(&file_id).map(|doc| {
            let (line_idx, col_idx) = doc.cursor_position();
            let text = doc
                .content
                .line(line_idx)
                .map(|l| l.to_string())
                .unwrap_or_default();
            let dir = if doc.is_virtual() {
                None
            } else {
                doc.path.parent().map(std::path::Path::to_path_buf)
            }
            .or_else(|| self.active_workspace_root())
            .unwrap_or_else(|| PathBuf::from("."));
            (text, col_idx, dir)
        }) else {
            return Task::none();
        };

        let detected = self
            .link_detector
            .detect_at_char_col(&line_text, col_idx, &self.active_link_context)
            .or_else(|| {
                col_idx.checked_sub(1).and_then(|prev| {
                    self.link_detector.detect_at_char_col(
                        &line_text,
                        prev,
                        &self.active_link_context,
                    )
                })
            });

        if let Some(link) = detected {
            return self.open_detected_link(link.target, &file_dir, external);
        }
        Task::none()
    }

    fn open_detected_link(
        &mut self,
        target: LinkTarget,
        base_dir: &std::path::Path,
        external: bool,
    ) -> Task<Message> {
        match target {
            LinkTarget::Url(url) => {
                self.open_web_url(&url, external);
                Task::none()
            }
            LinkTarget::File {
                raw_path,
                line,
                col,
            } => {
                let parsed = ParsedPathLink {
                    raw_path: raw_path.clone(),
                    line,
                    col,
                };
                let ws_root = self.active_workspace_root();
                match resolve_path_link(&parsed, base_dir, ws_root.as_deref()) {
                    Some(path) => self.open_file_in_active_workspace(path, line, col),
                    None => {
                        self.block_notice = Some(trf(
                            "Arquivo não encontrado: {raw_path}",
                            &[("raw_path", &raw_path)],
                        ));
                        Task::none()
                    }
                }
            }
            LinkTarget::Note(note) => {
                if self.notes.index().notes().is_empty() && !self.config.vaults.is_empty() {
                    self.notes.rescan(&self.config.vaults);
                }
                match self.notes.open_wikilink(&note) {
                    Ok(_) => {
                        self.active_activity = ActivityItem::Notes;
                        self.open_tool_tab(ToolTabKind::Notes);
                        self.notes.set_open(true);
                        self.sync_terminal_focus();
                        self.persist_state();
                        self.block_notice =
                            Some(trf("Abrindo nota [[{note}]]", &[("note", &note)]));
                    }
                    Err(err) => {
                        self.block_notice = Some(err);
                    }
                }
                Task::none()
            }
        }
    }

    /// Ponto unico de abertura de links: link suspeito ou nao-http pede
    /// confirmacao discreta antes; esquema de script nunca abre.
    fn open_web_url(&mut self, url: &str, external: bool) {
        if is_blocked_link_scheme(url) {
            let err = tr("Esquema de link bloqueado por segurança").to_string();
            self.browser.error = Some(err.clone());
            self.block_notice = Some(err);
            return;
        }
        if let Some(suspicious) = suspicious_link(url) {
            self.pending_link_open = Some(PendingLinkOpen {
                url: url.trim().to_string(),
                external,
                suspicious,
            });
            return;
        }
        self.open_web_url_confirmed(url, external);
    }

    fn open_web_url_confirmed(&mut self, url: &str, external: bool) {
        let normalized = match BrowserState::normalize_url(url) {
            Ok(u) => u,
            Err(err) => {
                // Nao-http confirmado pelo usuario: entrega ao aplicativo
                // padrao do sistema (ex.: mailto:, vscode://).
                match open_url_after_confirmation(url) {
                    Ok(()) => {
                        let msg = trf("Abrindo link externo: {url}", &[("url", &url.trim())]);
                        self.browser.notice = Some(msg.clone());
                        self.browser.error = None;
                        self.block_notice = Some(msg);
                    }
                    Err(_) => {
                        self.browser.error = Some(err.clone());
                        self.block_notice = Some(err);
                    }
                }
                return;
            }
        };

        if !external {
            self.active_activity = ActivityItem::Browser;
            self.open_tool_tab(ToolTabKind::Browser);
            self.sync_terminal_focus();
        }

        if !external && BrowserState::has_native_backend() {
            if let Err(err) = self.browser.navigate(&normalized) {
                self.browser.error = Some(err.clone());
                self.block_notice = Some(err);
                return;
            }
            self.dispatch_browser_url(&normalized);
            return;
        }

        if !external {
            let _ = self.browser.navigate(&normalized);
        }

        match open_url(&normalized, true) {
            Ok(()) => {
                let msg = trf(
                    "Abrindo no navegador do sistema: {normalized}",
                    &[("normalized", &normalized)],
                );
                self.browser.notice = Some(msg.clone());
                self.browser.error = None;
                self.block_notice = Some(msg);
            }
            Err(err) => {
                self.browser.error = Some(err.clone());
                self.block_notice = Some(err);
            }
        }
    }

    fn dispatch_browser_url(&mut self, normalized_url: &str) {
        match self.native_browser.route() {
            BrowserRoute::Integrated => {
                match self.native_browser.open_or_navigate(normalized_url) {
                    Ok(()) => {
                        self.browser.set_native_window_visible(true);
                        self.browser.error = None;
                        let msg = trf(
                            "Abrindo no navegador integrado: {normalized_url}",
                            &[("normalized_url", &normalized_url)],
                        );
                        self.browser.notice = Some(msg.clone());
                        self.block_notice = Some(msg);
                    }
                    Err(err) => {
                        // WebView2 falhou ao iniciar: o resto da sessao vai direto para o
                        // navegador do sistema, sem esperar o WebView2 de novo.
                        self.native_browser.mark_integrated_failed();
                        self.browser.set_native_window_visible(false);
                        let lead = trf("O navegador integrado não abriu ({err}). Abrindo no navegador do sistema.", &[("err", &err)]);
                        self.open_in_system_browser(normalized_url, Some(lead));
                    }
                }
            }
            BrowserRoute::SystemFallback { notify } => {
                let lead = notify.then(|| tr(WEBVIEW2_MISSING_NOTICE).to_string());
                self.open_in_system_browser(normalized_url, lead);
            }
            BrowserRoute::System => self.open_in_system_browser(normalized_url, None),
        }
    }

    fn open_in_system_browser(&mut self, normalized_url: &str, lead: Option<String>) {
        match open_url(normalized_url, true) {
            Ok(()) => {
                let msg = lead.unwrap_or_else(|| {
                    trf(
                        "Abrindo no navegador do sistema: {normalized_url}",
                        &[("normalized_url", &normalized_url)],
                    )
                });
                self.browser.notice = Some(msg.clone());
                self.browser.error = None;
                self.block_notice = Some(msg);
            }
            Err(err) => {
                self.browser.error = Some(err.clone());
                self.block_notice = Some(err);
            }
        }
    }

    fn refresh_active_workspace_links_state(&mut self) {
        let Some((ws_id, ws_cwd, azure_cfg, project_links)) = self.active_workspace().map(|w| {
            (
                w.id,
                w.cwd.clone(),
                w.azure_devops.clone(),
                w.project_links.clone(),
            )
        }) else {
            self.active_link_context = WorkspaceLinkContext::default();
            self.palette.set_project_links(&[]);
            self.palette.set_project_tasks(&[]);
            return;
        };

        let remote = self
            .workspace_remotes
            .entry(ws_id)
            .or_insert_with(|| detect_git_remote_in_dir(&ws_cwd))
            .clone();

        self.workspace_git_branches
            .insert(ws_id, detect_git_branch_in_dir(&ws_cwd));
        self.palette
            .set_project_tasks(&orbit_core::detect_tasks(&ws_cwd));

        self.active_link_context =
            WorkspaceLinkContext::from_workspace(&azure_cfg, remote.as_ref());

        // Populate Command Palette with saved workspace links, or automatic GitHub suggestions
        // when the workspace has no saved links yet.
        if project_links.is_empty() {
            if let Some(ref info) = remote {
                self.palette
                    .set_project_links(&suggested_github_links(info));
            } else {
                self.palette.set_project_links(&[]);
            }
        } else {
            self.palette.set_project_links(&project_links);
        }
    }

    fn mark_all_terminals_dirty(&mut self) {
        for term in self.terminals.values_mut() {
            term.invalidate_cache();
        }
    }

    fn open_project_links_modal(&mut self) {
        if self.palette.is_open() {
            self.palette.close();
        }
        self.clear_theme_preview();
        self.settings_open = false;
        self.agent_picker_open = false;
        self.new_workspace_form_open = false;
        self.file_finder.close();

        self.project_links_open = true;
        self.project_link_editing_id = None;
        self.project_link_name_input.clear();
        self.project_link_url_input.clear();
        self.project_link_error = None;

        let (azure_org, azure_project) = self
            .active_workspace()
            .map(|ws| (ws.azure_devops.org.clone(), ws.azure_devops.project.clone()))
            .unwrap_or_default();
        self.azure_org_input = azure_org;
        self.azure_project_input = azure_project;
        self.refresh_active_workspace_links_state();
        self.sync_terminal_focus();
    }

    fn save_project_link_form(&mut self) {
        let name = self.project_link_name_input.trim().to_string();
        if name.is_empty() {
            self.project_link_error = Some(tr("Informe um nome para o link").to_string());
            return;
        }
        let url = match normalize_web_url(&self.project_link_url_input) {
            Ok(u) => u,
            Err(err) => {
                self.project_link_error = Some(err);
                return;
            }
        };

        let editing_id = self.project_link_editing_id.take();
        if let Some(ws) = self.active_workspace_mut() {
            if let Some(id) = editing_id {
                if let Some(existing) = ws.project_links.iter_mut().find(|l| l.id == id) {
                    existing.name = name;
                    existing.url = url;
                } else {
                    ws.project_links.push(ProjectLink::new(name, url));
                }
            } else {
                ws.project_links.push(ProjectLink::new(name, url));
            }
        }

        self.project_link_name_input.clear();
        self.project_link_url_input.clear();
        self.project_link_error = None;
        self.refresh_active_workspace_links_state();
        self.persist_state();
    }

    fn apply_github_suggested_links(&mut self) {
        let Some(remote) = self
            .workspace_remotes
            .get(&self.active_workspace)
            .and_then(|r| r.clone())
        else {
            self.block_notice =
                Some(tr("Nenhum remote git 'origin' detectado neste workspace").to_string());
            return;
        };

        let suggestions = suggested_github_links(&remote);
        let mut added = 0usize;
        if let Some(ws) = self.active_workspace_mut() {
            for sug in suggestions {
                let exists = ws
                    .project_links
                    .iter()
                    .any(|existing| existing.url.eq_ignore_ascii_case(&sug.url));
                if !exists {
                    ws.project_links.push(sug);
                    added += 1;
                }
            }
        }
        if added > 0 {
            self.refresh_active_workspace_links_state();
            self.persist_state();
            self.block_notice = Some(trf(
                "{added} link(s) sugeridos adicionados ao workspace",
                &[("added", &added)],
            ));
        } else {
            self.block_notice =
                Some(tr("Os links sugeridos já estão salvos neste workspace").to_string());
        }
    }

    fn reload_link_rules_from_disk(&mut self) {
        let path = self.storage.links_path();
        let (detector, warnings) = LinkDetector::load_or_seed(&path);
        let custom_count = detector.custom_rules().len();
        self.link_detector = detector;
        self.mark_all_terminals_dirty();
        if let Some(first_warn) = warnings.first() {
            self.block_notice = Some(first_warn.clone());
        } else {
            self.block_notice = Some(trf(
                "links.toml recarregado ({custom_count} regra(s) customizada(s))",
                &[("custom_count", &custom_count)],
            ));
        }
    }

    fn view_project_links_modal(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let ws_name = self
            .active_workspace()
            .map(|w| w.name.as_str())
            .unwrap_or("Workspace");
        let saved_links: &[ProjectLink] = self
            .active_workspace()
            .map(|w| w.project_links.as_slice())
            .unwrap_or(&[]);
        let remote = self
            .workspace_remotes
            .get(&self.active_workspace)
            .and_then(|r| r.as_ref());

        let header =
            row![
                icons::icon(Icon::Link, 16.0, tokens.accent),
                column![
                text(trf("Links do projeto — {ws_name}", &[("ws_name", &ws_name)]))
                    .size(15)
                    .font(tokens.font_semibold())
                    .color(tokens.text_primary),
                ui_text(
                    tr("Repositório, pipeline, board DevOps, docs e regras de links inteligentes"),
                    tokens
                )
                .size(11)
                .color(tokens.text_muted),
            ]
                .spacing(2),
                horizontal_space(),
                button(icons::icon(Icon::Close, 14.0, tokens.text_muted))
                    .padding([6, 6])
                    .style(theme::icon_ghost_button)
                    .on_press(Message::CloseProjectLinksModal),
            ]
            .spacing(10)
            .align_y(Alignment::Center);

        let mut links_list = column![].spacing(6);
        if saved_links.is_empty() {
            links_list = links_list.push(
                ui_text(
                    tr("Nenhum link salvo neste workspace. Adicione abaixo ou importe as sugestões do remote git."),
                    tokens,
                )
                .size(12)
                .color(tokens.text_muted),
            );
        } else {
            for link in saved_links {
                let is_editing = self.project_link_editing_id == Some(link.id);
                let row_content = row![
                    button(
                        column![
                            row![
                                icons::icon(Icon::Link, 12.0, tokens.accent),
                                text(&link.name)
                                    .size(12)
                                    .font(tokens.font_medium())
                                    .color(tokens.text_primary),
                            ]
                            .spacing(6)
                            .align_y(Alignment::Center),
                            ui_text(&link.url, tokens).size(11).color(tokens.text_muted),
                        ]
                        .spacing(2),
                    )
                    .width(Length::Fill)
                    .padding([6, 8])
                    .style(theme::nav_item_button(is_editing))
                    .on_press(Message::OpenProjectLinkUrl(link.url.clone())),
                    button(icons::icon(Icon::Edit, 13.0, tokens.text_secondary))
                        .padding([6, 6])
                        .style(theme::icon_ghost_button)
                        .on_press(Message::ProjectLinkStartEdit(link.id)),
                    button(icons::icon(Icon::Trash, 13.0, tokens.text_muted))
                        .padding([6, 6])
                        .style(theme::danger_ghost_button)
                        .on_press(Message::ProjectLinkRemove(link.id)),
                ]
                .spacing(4)
                .align_y(Alignment::Center);
                links_list = links_list.push(row_content);
            }
        }

        let form_title = if self.project_link_editing_id.is_some() {
            tr("Editar link")
        } else {
            tr("Adicionar link")
        };
        let save_label = if self.project_link_editing_id.is_some() {
            tr("Atualizar")
        } else {
            tr("Adicionar")
        };

        let name_input = text_input(
            tr("Nome (ex.: Pipeline, Board DevOps, Docs)"),
            &self.project_link_name_input,
        )
        .id(text_input::Id::new("orbit-project-link-name"))
        .on_input(Message::ProjectLinkNameChanged)
        .on_submit(Message::ProjectLinkSave)
        .font(tokens.font_regular())
        .padding([7, 10])
        .size(12)
        .style(theme::command_input_style);

        let url_input = text_input(
            tr("URL (ex.: https://github.com/owner/repo)"),
            &self.project_link_url_input,
        )
        .id(text_input::Id::new("orbit-project-link-url"))
        .on_input(Message::ProjectLinkUrlChanged)
        .on_submit(Message::ProjectLinkSave)
        .font(tokens.font_regular())
        .padding([7, 10])
        .size(12)
        .style(theme::command_input_style);

        let mut form_actions = row![button(text(save_label).size(12).font(tokens.font_medium()))
            .padding([6, 12])
            .style(theme::primary_button)
            .on_press(Message::ProjectLinkSave),]
        .spacing(8)
        .align_y(Alignment::Center);

        if self.project_link_editing_id.is_some() {
            form_actions = form_actions.push(
                button(ui_text(tr("Cancelar"), tokens).size(12))
                    .padding([6, 10])
                    .style(theme::secondary_button)
                    .on_press(Message::ProjectLinkCancelEdit),
            );
        }

        if let Some(info) = remote {
            let sug_label = if info.is_github() {
                trf(
                    "Sugerir do GitHub ({owner}/{repo})",
                    &[("owner", &info.owner), ("repo", &info.repo)],
                )
            } else {
                trf("Importar remote ({repo})", &[("repo", &info.repo)])
            };
            form_actions = form_actions.push(horizontal_space()).push(
                button(
                    row![
                        icons::icon(Icon::Plus, 12.0, tokens.accent),
                        ui_text(sug_label, tokens)
                            .size(11)
                            .color(tokens.text_secondary),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([6, 10])
                .style(theme::secondary_button)
                .on_press(Message::ProjectLinkApplyGitHubSuggestions),
            );
        }

        let mut form_section = column![
            text(form_title)
                .size(12)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
            name_input,
            url_input,
        ]
        .spacing(6);

        if let Some(ref err) = self.project_link_error {
            form_section =
                form_section.push(ui_text(err.as_str(), tokens).size(11).color(tokens.danger));
        }
        form_section = form_section.push(form_actions);

        let org_input = text_input(tr("Organização ({org})"), &self.azure_org_input)
            .id(text_input::Id::new("orbit-azure-org"))
            .on_input(Message::ProjectLinkAzureOrgChanged)
            .on_submit(Message::ProjectLinkSaveAzureConfig)
            .font(tokens.font_regular())
            .padding([7, 10])
            .size(12)
            .style(theme::command_input_style);

        let project_input = text_input(tr("Projeto ({project})"), &self.azure_project_input)
            .id(text_input::Id::new("orbit-azure-project"))
            .on_input(Message::ProjectLinkAzureProjectChanged)
            .on_submit(Message::ProjectLinkSaveAzureConfig)
            .font(tokens.font_regular())
            .padding([7, 10])
            .size(12)
            .style(theme::command_input_style);

        let azure_section = container(
            column![
                text("Azure DevOps (AB#1234)")
                    .size(12)
                    .font(tokens.font_semibold())
                    .color(tokens.text_primary),
                ui_text(
                    tr("Usado para expandir AB#1234 e placeholders {org}/{project} nas regras do links.toml."),
                    tokens,
                )
                .size(11)
                .color(tokens.text_muted),
                row![org_input, project_input].spacing(8),
                row![
                    button(text(tr("Salvar Azure DevOps")).size(11).font(tokens.font_medium()))
                        .padding([6, 12])
                        .style(theme::secondary_button)
                        .on_press(Message::ProjectLinkSaveAzureConfig),
                    horizontal_space(),
                    button(
                        row![
                            icons::icon(Icon::Refresh, 12.0, tokens.text_secondary),
                            ui_text(tr("Recarregar links.toml"), tokens).size(11),
                        ]
                        .spacing(5)
                        .align_y(Alignment::Center),
                    )
                    .padding([6, 10])
                    .style(theme::secondary_button)
                    .on_press(Message::ReloadLinkRules),
                ]
                .align_y(Alignment::Center),
            ]
            .spacing(8),
        )
        .padding(12)
        .width(Length::Fill)
        .style(theme::settings_section_card);

        let links_toml_path = self.storage.links_path().display().to_string();
        let footer = ui_text(
            trf(
                "Regras customizadas: {links_toml_path}",
                &[("links_toml_path", &links_toml_path)],
            ),
            tokens,
        )
        .size(10)
        .color(tokens.text_muted);

        let body = column![
            header,
            horizontal_rule(1).style(theme::subtle_rule),
            scrollable(links_list)
                .height(Length::Fixed(165.0))
                .style(theme::subtle_scrollbar),
            container(form_section)
                .padding(12)
                .width(Length::Fill)
                .style(theme::settings_section_card),
            azure_section,
            footer,
        ]
        .spacing(12);

        container(body)
            .width(Length::Fixed(580.0))
            .padding(18)
            .style(theme::palette_card)
            .into()
    }

    fn add_vault_path(&mut self, path: PathBuf) {
        let canonical = dunce::canonicalize(&path).unwrap_or(path);
        if !canonical.is_dir() {
            let msg = trf(
                "Pasta não encontrada: {canonical}",
                &[("canonical", &canonical.display())],
            );
            self.notes.error = Some(msg.clone());
            self.settings_vault_error = Some(msg);
            return;
        }
        let exists = self.config.vaults.iter().any(|existing| {
            #[cfg(windows)]
            {
                existing
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&canonical.to_string_lossy())
            }
            #[cfg(not(windows))]
            {
                existing == &canonical
            }
        });
        if exists {
            self.notes.error = Some(tr("Este vault já está configurado").to_string());
            self.settings_vault_error = Some(tr("Este vault já está configurado").to_string());
            return;
        }
        self.config.vaults.push(canonical);
        self.settings_vault_input.clear();
        self.settings_vault_error = None;
        self.notes.error = None;
        self.persist_config();
        self.notes.rescan(&self.config.vaults);
    }

    /// Texto do template de novas notas configurado, se ele ainda existir.
    fn note_template_text(&self) -> Option<String> {
        self.config
            .notes_template
            .as_deref()
            .and_then(orbit_core::read_note_template)
    }

    /// Um `.md` vazio criado pelo explorador dentro de um vault nasce do template de notas.
    fn apply_note_template_to_new_file(&mut self, path: &Path) {
        let is_md = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("md"));
        if !is_md
            || !self.config.vaults.iter().any(|v| path.starts_with(v))
            || std::fs::metadata(path).map_or(true, |m| m.len() > 0)
        {
            return;
        }
        let Some(template) = self.note_template_text() else {
            return;
        };
        let title = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let body = orbit_core::initial_note_content(
            Some(&template),
            &title,
            chrono::Local::now().naive_local(),
        );
        if let Err(err) = orbit_core::atomic_write(path, body.as_bytes()) {
            self.explorer
                .set_error(trf("Nota criada sem o template: {err}", &[("err", &err)]));
        }
    }

    /// Vault where new notes go (sidebar filter, project mapping, then primary vault).
    fn notes_target_vault(&self) -> Option<PathBuf> {
        let linked = self
            .active_workspace()
            .map(|w| w.linked_vaults.as_slice())
            .unwrap_or(&[]);
        self.notes.target_vault(&self.config.vaults, linked)
    }

    /// Map (or unmap) configured vault `idx` as AI reference of the active project.
    /// Opens the notes panel with the rename form for the tag filter in use (or empty).
    fn begin_tag_rename(&mut self) -> Task<Message> {
        self.active_activity = ActivityItem::Notes;
        self.open_tool_tab(ToolTabKind::Notes);
        self.notes.set_open(true);
        self.notes.begin_tag_rename(None);
        let field = if self.notes.selected_tag.is_some() {
            "orbit-notes-tag-rename-to"
        } else {
            "orbit-notes-tag-rename-from"
        };
        text_input::focus(text_input::Id::new(field))
    }

    fn toggle_link_vault(&mut self, idx: usize) {
        let Some(vault) = self.config.vaults.get(idx).cloned() else {
            return;
        };
        let Some(ws) = self.active_workspace_mut() else {
            self.notes.error = Some(tr("Abra um projeto para mapear o vault").to_string());
            return;
        };
        if !ws.unlink_vault(&vault) {
            ws.link_vault(&vault);
        }
        self.persist_state();
    }

    fn open_project_note_in_panel(&mut self) {
        self.active_activity = ActivityItem::Notes;
        self.open_tool_tab(ToolTabKind::Notes);
        let ws_name = self
            .active_workspace()
            .map(|w| w.name.clone())
            .unwrap_or_else(|| tr("Projeto").to_string());
        self.notes.set_open(true);
        let target = self.notes_target_vault();
        match self
            .notes
            .open_project_note(&ws_name, &self.config.vaults, target.as_deref())
        {
            Ok(_) => {
                self.persist_state();
            }
            Err(err) => {
                self.notes.error = Some(err.clone());
                self.block_notice = Some(err);
            }
        }
        self.sync_terminal_focus();
    }

    fn open_daily_note_in_panel(&mut self) {
        self.active_activity = ActivityItem::Notes;
        self.open_tool_tab(ToolTabKind::Notes);
        self.notes.set_open(true);
        let target = self.notes_target_vault();
        match self
            .notes
            .open_daily_note(&self.config.vaults, target.as_deref())
        {
            Ok(_) => {
                self.persist_state();
            }
            Err(err) => {
                self.notes.error = Some(err.clone());
                self.block_notice = Some(err);
            }
        }
        self.sync_terminal_focus();
    }

    fn view_notes_sidebar(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;

        let header = row![
            icons::icon(Icon::FileMarkdown, 14.0, tokens.accent),
            text(tr("Notas"))
                .size(12)
                .font(tokens.font_medium())
                .color(tokens.text_secondary),
            horizontal_space(),
            button(ui_text(tr("Projeto"), tokens).size(10))
                .padding([3, 7])
                .style(theme::secondary_button)
                .on_press(Message::NotesOpenProjectNote),
            button(ui_text(tr("Hoje"), tokens).size(10))
                .padding([3, 7])
                .style(theme::secondary_button)
                .on_press(Message::NotesOpenDailyNote),
            button(icons::icon(Icon::FolderPlus, 12.0, tokens.text_secondary))
                .padding([4, 5])
                .style(theme::icon_ghost_button)
                .on_press(Message::SettingsPickVaultFolder),
            button(icons::icon(Icon::Plus, 12.0, tokens.text_secondary))
                .padding([4, 5])
                .style(theme::icon_ghost_button)
                .on_press(Message::NotesBeginCreate),
            button(icons::icon(Icon::Refresh, 12.0, tokens.text_muted))
                .padding([4, 5])
                .style(theme::icon_ghost_button)
                .on_press(Message::NotesRescan),
        ]
        .spacing(5)
        .align_y(Alignment::Center);

        if self.config.vaults.is_empty() {
            let empty_state = column![
                header,
                horizontal_rule(1).style(theme::subtle_rule),
                container(
                    column![
                        icons::icon(Icon::FileMarkdown, 22.0, tokens.text_muted),
                        text(tr("Nenhum vault configurado"))
                            .size(13)
                            .font(tokens.font_medium())
                            .color(tokens.text_secondary),
                        ui_text(
                            tr("Adicione uma ou mais pastas de vault Obsidian nas Configurações para navegar notas, [[wikilinks]], tags e backlinks."),
                            tokens,
                        )
                        .size(11)
                        .color(tokens.text_muted),
                        button(
                            row![
                                icons::icon(Icon::Settings, 12.0, tokens.text_primary),
                                text(tr("Configurar vault"))
                                    .size(11)
                                    .font(tokens.font_medium()),
                            ]
                            .spacing(6)
                            .align_y(Alignment::Center),
                        )
                        .padding([6, 12])
                        .style(theme::primary_button)
                        .on_press(Message::OpenSettingsNotes),
                    ]
                    .spacing(10)
                    .align_x(Alignment::Center),
                )
                .padding(20)
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill),
            ]
            .spacing(8)
            .padding(12)
            .height(Length::Fill);

            return container(empty_state)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(theme::sidebar_container)
                .into();
        }

        let mut panel_col =
            column![header, horizontal_rule(1).style(theme::subtle_rule)].spacing(8);

        if self.notes.creating_note {
            let create_row = row![
                text_input(
                    tr("Nome da nota (ex: Ideias/Roadmap)..."),
                    &self.notes.new_note_input,
                )
                .id(text_input::Id::new("orbit-notes-new-input"))
                .on_input(Message::NotesNewInputChanged)
                .on_submit(Message::NotesSubmitCreate)
                .font(tokens.font_regular())
                .padding([6, 8])
                .size(12)
                .width(Length::Fill)
                .style(theme::command_input_style),
                button(ui_text(tr("Criar"), tokens).size(11))
                    .padding([5, 9])
                    .style(theme::primary_button)
                    .on_press(Message::NotesSubmitCreate),
                button(icons::icon(Icon::Close, 11.0, tokens.text_muted))
                    .padding([5, 6])
                    .style(theme::icon_ghost_button)
                    .on_press(Message::NotesCancelCreate),
            ]
            .spacing(5)
            .align_y(Alignment::Center);
            panel_col = panel_col.push(create_row);
        }

        if let Some(bar) = self.view_notes_vault_bar() {
            panel_col = panel_col.push(bar);
        }

        let search_input = text_input(
            tr("Buscar notas (nome ou conteúdo)..."),
            &self.notes.search_query,
        )
        .id(text_input::Id::new("orbit-notes-search"))
        .on_input(Message::NotesSearchChanged)
        .font(tokens.font_regular())
        .padding([6, 8])
        .size(12)
        .width(Length::Fill)
        .style(theme::command_input_style);
        panel_col = panel_col.push(search_input);

        // Tags filter bar
        let all_tags = self.notes.visible_tags();
        if !all_tags.is_empty() {
            let mut tags_row = row![].spacing(4).align_y(Alignment::Center);
            if let Some(ref active_tag) = self.notes.selected_tag {
                tags_row = tags_row.push(
                    button(
                        row![
                            ui_text(format!("#{active_tag}"), tokens).size(10),
                            icons::icon(Icon::Close, 9.0, tokens.text_primary),
                        ]
                        .spacing(4)
                        .align_y(Alignment::Center),
                    )
                    .padding([2, 6])
                    .style(theme::choice_button(true))
                    .on_press(Message::NotesClearTagFilter),
                );
                if self.notes.tag_rename.is_none() {
                    tags_row = tags_row.push(
                        tooltip(
                            button(icons::icon(Icon::Edit, 10.0, tokens.text_muted))
                                .padding([3, 5])
                                .style(theme::icon_ghost_button)
                                .on_press(Message::NotesBeginTagRename),
                            container(ui_text(tr("Renomear tag"), tokens).size(11))
                                .padding([4, 8])
                                .style(theme::tooltip_box),
                            tooltip::Position::Bottom,
                        )
                        .gap(4),
                    );
                }
            }
            for (tag, count) in all_tags.iter().take(18) {
                if self.notes.selected_tag.as_deref() == Some(tag.as_str()) {
                    continue;
                }
                tags_row = tags_row.push(
                    button(ui_text(format!("#{tag} ({count})"), tokens).size(10))
                        .padding([2, 6])
                        .style(theme::choice_button(false))
                        .on_press(Message::NotesToggleTag(tag.clone())),
                );
            }
            panel_col = panel_col.push(
                scrollable(tags_row)
                    .direction(scrollable::Direction::Horizontal(
                        scrollable::Scrollbar::new().width(3).scroller_width(3),
                    ))
                    .width(Length::Fill)
                    .style(theme::subtle_scrollbar),
            );
        }

        if let Some(form) = self.view_notes_tag_rename() {
            panel_col = panel_col.push(form);
        }

        if let Some(ref err) = self.notes.error {
            panel_col = panel_col.push(
                container(ui_text(err.as_str(), tokens).size(11).color(tokens.warning))
                    .padding([5, 8])
                    .width(Length::Fill)
                    .style(theme::status_badge(tokens.warning)),
            );
        } else if let Some(ref notice) = self.notes.notice {
            panel_col = panel_col.push(
                ui_text(notice.as_str(), tokens)
                    .size(11)
                    .color(tokens.text_muted),
            );
        }

        let browsing =
            self.notes.search_query.trim().is_empty() && self.notes.selected_tag.is_none();
        let notes_list_col = if browsing {
            self.view_notes_tree()
        } else {
            self.view_notes_flat_list()
        };

        let list_height = Length::Fill;
        panel_col = panel_col.push(
            scrollable(notes_list_col)
                .height(list_height)
                .width(Length::Fill)
                .style(theme::subtle_scrollbar),
        );

        container(panel_col.padding(12).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::sidebar_container)
            .into()
    }

    /// Inline form of "Renomear tag": current tag, new name, how many notes change, confirm.
    fn view_notes_tag_rename(&self) -> Option<Element<'_, Message>> {
        let tokens = self.active_tokens;
        let form = self.notes.tag_rename.as_ref()?;
        let preview = self.notes.tag_rename_preview()?;
        let field = |placeholder: &'static str, value: &str, id: &'static str| {
            text_input(placeholder, value)
                .id(text_input::Id::new(id))
                .font(tokens.font_regular())
                .padding([5, 8])
                .size(12)
                .width(Length::Fill)
                .style(theme::command_input_style)
        };
        let (hint, hint_color, confirm) = match &preview {
            crate::notes_panel::TagRenamePreview::Ready { count, .. } => (
                if *count == 1 {
                    tr("1 nota vai ser alterada").to_string()
                } else {
                    trf("{count} notas vão ser alteradas", &[("count", count)])
                },
                tokens.text_secondary,
                Some(Message::NotesConfirmTagRename),
            ),
            crate::notes_panel::TagRenamePreview::Blocked(reason) => {
                (reason.clone(), tokens.text_muted, None)
            }
        };
        let mut to_field = field(tr("Novo nome"), &form.to, "orbit-notes-tag-rename-to")
            .on_input(Message::NotesTagRenameToChanged);
        if let Some(msg) = confirm.clone() {
            to_field = to_field.on_submit(msg);
        }
        let content = column![
            row![
                icons::icon(Icon::Edit, 11.0, tokens.text_muted),
                ui_text(tr("Renomear tag"), tokens)
                    .size(11)
                    .font(tokens.font_medium())
                    .color(tokens.text_primary),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            field(tr("Tag atual"), &form.from, "orbit-notes-tag-rename-from")
                .on_input(Message::NotesTagRenameFromChanged),
            to_field,
            ui_text(hint, tokens).size(11).color(hint_color),
            row![
                horizontal_space(),
                button(ui_text(tr("Cancelar"), tokens).size(11))
                    .padding([4, 9])
                    .style(theme::secondary_button)
                    .on_press(Message::NotesCancelTagRename),
                button(ui_text(tr("Renomear"), tokens).size(11))
                    .padding([4, 9])
                    .style(theme::primary_button)
                    .on_press_maybe(confirm),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(6);
        Some(
            container(content)
                .padding(8)
                .width(Length::Fill)
                .style(theme::settings_section_card)
                .into(),
        )
    }

    /// Vault chips (2+ vaults) and the toggle that maps the vault in scope to the project's AI.
    fn view_notes_vault_bar(&self) -> Option<Element<'_, Message>> {
        let tokens = self.active_tokens;
        let vaults = &self.config.vaults;
        if vaults.is_empty() {
            return None;
        }
        let ws = self.active_workspace();
        let mut bar = column![].spacing(6);

        if vaults.len() > 1 {
            let mut chips = row![button(ui_text(tr("Todos"), tokens).size(10))
                .padding([2, 6])
                .style(theme::choice_button(self.notes.selected_vault.is_none()))
                .on_press(Message::NotesSelectVault(None))]
            .spacing(4)
            .align_y(Alignment::Center);
            for (idx, vault) in vaults.iter().enumerate() {
                let linked = ws.is_some_and(|w| w.has_linked_vault(vault));
                let mut label = row![ui_text(vault_label(vault), tokens).size(10)]
                    .spacing(4)
                    .align_y(Alignment::Center);
                if linked {
                    let dot = tokens.accent;
                    label = label.push(
                        container(Space::new(Length::Fixed(5.0), Length::Fixed(5.0))).style(
                            move |_: &Theme| container::Style {
                                background: Some(iced::Background::Color(dot)),
                                border: iced::Border {
                                    radius: 2.5.into(),
                                    ..iced::Border::default()
                                },
                                ..Default::default()
                            },
                        ),
                    );
                }
                chips = chips.push(
                    button(label)
                        .padding([2, 6])
                        .style(theme::choice_button(self.notes.selected_vault == Some(idx)))
                        .on_press(Message::NotesSelectVault(Some(idx))),
                );
            }
            bar = bar.push(
                scrollable(chips)
                    .direction(scrollable::Direction::Horizontal(
                        scrollable::Scrollbar::new().width(3).scroller_width(3),
                    ))
                    .width(Length::Fill)
                    .style(theme::subtle_scrollbar),
            );
        }

        let in_scope = self
            .notes
            .selected_vault
            .or((vaults.len() == 1).then_some(0))
            .filter(|&i| i < vaults.len());
        if let (Some(idx), Some(ws)) = (in_scope, ws) {
            let linked = ws.has_linked_vault(&vaults[idx]);
            let btn = button(
                row![
                    icons::icon(
                        Icon::Link,
                        11.0,
                        if linked {
                            tokens.accent
                        } else {
                            tokens.text_secondary
                        },
                    ),
                    ui_text(
                        if linked {
                            tr("Na IA do projeto")
                        } else {
                            tr("Usar na IA do projeto")
                        },
                        tokens,
                    )
                    .size(10),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([3, 7])
            .style(theme::choice_button(linked))
            .on_press(Message::NotesToggleLinkVault(idx));
            bar = bar.push(tooltip(
                btn,
                container(
                    ui_text(
                        trf(
                            "Referência de notas para a IA em {name}",
                            &[("name", &ws.name)],
                        ),
                        tokens,
                    )
                    .size(11),
                )
                .padding([4, 8])
                .style(theme::tooltip_box),
                tooltip::Position::Bottom,
            ));
        }
        Some(bar.into())
    }

    /// Folder tree of the vaults (same look as the file explorer).
    fn view_notes_tree(&self) -> Column<'_, Message> {
        let tokens = self.active_tokens;
        let rows = self.notes.tree_rows();
        let active_path = self.notes.active_note_path();
        let row_height = DensityMetrics::for_density(self.config.block_density).tree_row_height;
        let mut col = column![].spacing(2);
        if rows.is_empty() {
            return col.push(
                ui_text(tr("Nenhuma nota neste vault."), tokens)
                    .size(11)
                    .color(tokens.text_muted),
            );
        }
        for item in rows {
            let is_note = item.kind == VaultTreeKind::Note;
            let is_active = is_note && active_path.is_some_and(|p| p == item.path.as_path());
            let indent = (item.depth as f32) * 14.0;
            let chevron: Element<'_, Message> = if is_note {
                Space::with_width(Length::Fixed(12.0)).into()
            } else {
                icons::icon(
                    if item.is_expanded {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    },
                    12.0,
                    tokens.text_muted,
                )
            };
            let icon_kind = if is_note {
                Icon::FileMarkdown
            } else if item.is_expanded {
                Icon::FolderOpen
            } else {
                Icon::Folder
            };
            let icon_color = if is_active {
                tokens.text_primary
            } else {
                tokens.text_muted
            };
            let label = if is_note {
                if item.title.is_empty() {
                    item.name.clone()
                } else {
                    item.title.clone()
                }
            } else {
                item.name.clone()
            };
            let mut content = row![
                Space::with_width(Length::Fixed(indent)),
                chevron,
                icons::icon(icon_kind, 14.0, icon_color),
                text(label)
                    .size(12)
                    .font(if is_active || item.kind == VaultTreeKind::VaultRoot {
                        tokens.font_medium()
                    } else {
                        tokens.font_regular()
                    })
                    .color(if is_active {
                        tokens.text_primary
                    } else {
                        tokens.text_secondary
                    })
                    .wrapping(Wrapping::None),
                horizontal_space(),
            ]
            .spacing(6)
            .height(Length::Fill)
            .align_y(Alignment::Center);
            if !is_note {
                content = content.push(
                    text(item.note_count.to_string())
                        .size(10)
                        .font(tokens.font_regular())
                        .color(tokens.text_muted),
                );
            }
            let on_click = if is_note {
                Message::NotesSelectNote(item.path.clone())
            } else {
                Message::NotesToggleFolder(item.path.clone())
            };
            col = col.push(
                button(content)
                    .width(Length::Fill)
                    .height(Length::Fixed(row_height))
                    .padding([0, 6])
                    .style(theme::explorer_row_button(is_active))
                    .on_press(on_click),
            );
        }
        col
    }

    /// Flat list ranked by relevance (search or tag filter active).
    fn view_notes_flat_list(&self) -> Column<'_, Message> {
        let tokens = self.active_tokens;
        let filtered = self.notes.filtered_notes();
        let active_path = self.notes.active_note_path();
        let multi_vault = self.config.vaults.len() > 1;
        let mut col = column![].spacing(2);
        if filtered.is_empty() {
            return col.push(
                ui_text(tr("Nenhuma nota encontrada."), tokens)
                    .size(11)
                    .color(tokens.text_muted),
            );
        }
        for note in filtered.iter().take(120) {
            let is_active = active_path.is_some_and(|p| p == note.path.as_path());
            let mut sub_label = if multi_vault {
                format!("{} / {}", vault_label(&note.vault_root), note.relative_path)
            } else {
                note.relative_path.clone()
            };
            if !note.tags.is_empty() {
                let tags_preview: Vec<String> =
                    note.tags.iter().take(3).map(|t| format!("#{t}")).collect();
                sub_label = format!("{sub_label}  {}", tags_preview.join(" "));
            }
            col = col.push(
                button(
                    column![
                        text(note.title.clone())
                            .size(12)
                            .font(if is_active {
                                tokens.font_semibold()
                            } else {
                                tokens.font_medium()
                            })
                            .color(tokens.text_primary),
                        ui_text(sub_label, tokens).size(10).color(tokens.text_muted),
                    ]
                    .spacing(1),
                )
                .width(Length::Fill)
                .padding([5, 8])
                .style(theme::nav_item_button(is_active))
                .on_press(Message::NotesSelectNote(note.path.clone())),
            );
        }
        col
    }

    fn view_notes_stage(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let active_path = self.notes.active_note_path();
        let mut panel_col = column![].spacing(8);

        let Some(note_path) = active_path.filter(|_| !self.config.vaults.is_empty()) else {
            let (message, label, msg) = if self.config.vaults.is_empty() {
                (
                    tr("Configure um vault Obsidian para abrir notas."),
                    tr("Configurar vault"),
                    Message::OpenSettingsNotes,
                )
            } else {
                (
                    tr("Selecione uma nota na lista ao lado."),
                    tr("Nota de hoje"),
                    Message::NotesOpenDailyNote,
                )
            };
            return container(
                column![
                    icons::icon(Icon::FileMarkdown, 22.0, tokens.text_muted),
                    ui_text(message, tokens).size(12).color(tokens.text_muted),
                    button(ui_text(label, tokens).size(11))
                        .padding([6, 12])
                        .style(theme::secondary_button)
                        .on_press(msg),
                ]
                .spacing(10)
                .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .style(theme::editor_root_container)
            .into();
        };
        {
            let note_meta = self.notes.active_note_meta();
            let note_title = note_meta
                .map(|m| m.title.clone())
                .or_else(|| {
                    note_path
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_string())
                })
                .unwrap_or_else(|| tr("Nota").to_string());
            let note_rel = note_meta
                .map(|m| m.relative_path.clone())
                .unwrap_or_else(|| note_path.display().to_string());

            let dirty_marker = if self.notes.is_editor_dirty() {
                " *"
            } else {
                ""
            };
            let mut note_header = row![column![
                text(format!("{note_title}{dirty_marker}"))
                    .size(13)
                    .font(tokens.font_semibold())
                    .color(tokens.text_primary),
                ui_text(note_rel, tokens).size(10).color(tokens.text_muted),
            ]
            .spacing(1)
            .width(Length::Fill),]
            .spacing(4)
            .align_y(Alignment::Center);

            if self.notes.is_editing() {
                note_header = note_header
                    .push(
                        button(
                            row![
                                icons::icon(Icon::Save, 11.0, tokens.text_primary),
                                ui_text(tr("Salvar"), tokens).size(10),
                            ]
                            .spacing(4)
                            .align_y(Alignment::Center),
                        )
                        .padding([4, 8])
                        .style(theme::primary_button)
                        .on_press(Message::NotesSaveActive),
                    )
                    .push(
                        button(ui_text(tr("Ver"), tokens).size(10))
                            .padding([4, 8])
                            .style(theme::secondary_button)
                            .on_press(Message::NotesToggleEdit(false)),
                    );
            } else {
                note_header = note_header.push(
                    button(
                        row![
                            icons::icon(Icon::Edit, 11.0, tokens.text_secondary),
                            ui_text(tr("Editar"), tokens).size(10),
                        ]
                        .spacing(4)
                        .align_y(Alignment::Center),
                    )
                    .padding([4, 8])
                    .style(theme::secondary_button)
                    .on_press(Message::NotesToggleEdit(true)),
                );
            }

            if note_meta.is_some_and(|m| m.obsidian_url().is_some()) {
                note_header = note_header.push(
                    tooltip(
                        button(ui_text("Obsidian", tokens).size(10))
                            .padding([4, 8])
                            .style(theme::secondary_button)
                            .on_press(Message::NotesOpenInObsidian),
                        container(
                            text(tr("Abrir no Obsidian"))
                                .size(11)
                                .font(tokens.font_medium())
                                .color(tokens.text_primary),
                        )
                        .padding([4, 8])
                        .style(theme::tooltip_box),
                        tooltip::Position::Bottom,
                    )
                    .gap(6),
                );
            }

            note_header = note_header
                .push(
                    button(icons::icon(Icon::ExternalLink, 11.0, tokens.text_muted))
                        .padding([4, 5])
                        .style(theme::icon_ghost_button)
                        .on_press(Message::NotesOpenInEditorTab(note_path.to_path_buf())),
                )
                .push(
                    button(icons::icon(Icon::Close, 11.0, tokens.text_muted))
                        .padding([4, 5])
                        .style(theme::icon_ghost_button)
                        .on_press(Message::NotesCloseActiveNote),
                );

            panel_col = panel_col.push(note_header);

            if let Some(heading) = self.notes.active_heading() {
                panel_col = panel_col.push(
                    container(
                        ui_text(trf("Seção: #{heading}", &[("heading", &heading)]), tokens)
                            .size(10)
                            .color(tokens.accent),
                    )
                    .padding([2, 7])
                    .style(theme::status_badge(tokens.accent)),
                );
            }

            if self.notes.is_editing() {
                let syntax_theme = syntax_theme_for_tokens(&tokens);
                let note_editor = text_editor(&self.notes.editor_content)
                    .placeholder(tr("Escreva sua nota em Markdown..."))
                    .font(FONT_REGULAR)
                    .size(Pixels(13.0))
                    .padding(10)
                    .height(Length::Fill)
                    .highlight("md", syntax_theme)
                    .on_action(Message::NotesEditorAction)
                    .key_binding(notes_editor_key_binding)
                    .style(theme::code_editor_style);

                panel_col = panel_col.push(note_editor);
            } else {
                let mut reader_col = column![].spacing(10);

                if let Some(meta) = note_meta {
                    if !meta.tags.is_empty() {
                        let mut note_tags_row = row![].spacing(4);
                        for tag in &meta.tags {
                            note_tags_row = note_tags_row.push(
                                button(ui_text(format!("#{tag}"), tokens).size(10))
                                    .padding([2, 6])
                                    .style(theme::choice_button(
                                        self.notes.selected_tag.as_deref() == Some(tag.as_str()),
                                    ))
                                    .on_press(Message::NotesToggleTag(tag.clone())),
                            );
                        }
                        reader_col = reader_col.push(note_tags_row);
                    }
                }

                let md_style = markdown::Style {
                    inline_code_highlight: markdown::Highlight {
                        background: tokens.bg_surface_alt.into(),
                        border: iced::border::rounded(3),
                    },
                    inline_code_padding: Padding::from([1, 4]),
                    inline_code_color: tokens.text_primary,
                    link_color: tokens.accent,
                };
                let md_settings = markdown::Settings {
                    h1_size: Pixels(22.0),
                    h2_size: Pixels(19.0),
                    h3_size: Pixels(16.0),
                    h4_size: Pixels(14.0),
                    code_size: Pixels(12.0),
                    ..markdown::Settings::with_text_size(13)
                };
                for segment in self.notes.segments() {
                    let piece: Element<'_, Message> = match segment {
                        note_cells::NoteSegment::Markdown(items) => {
                            markdown::view(items, md_settings, md_style)
                                .map(Message::NotesMarkdownLinkClicked)
                        }
                        note_cells::NoteSegment::Command { lang, code } => {
                            self.view_note_command_cell(lang, code)
                        }
                    };
                    reader_col = reader_col.push(container(piece).width(Length::Fill));
                }

                let backlinks = self.notes.active_backlinks();
                reader_col = reader_col.push(horizontal_rule(1).style(theme::subtle_rule));
                let mut bl_col = column![text(format!("BACKLINKS ({})", backlinks.len()))
                    .size(10)
                    .font(tokens.font_semibold())
                    .color(tokens.text_muted)]
                .spacing(4);

                if backlinks.is_empty() {
                    bl_col = bl_col.push(
                        ui_text(tr("Nenhuma outra nota aponta para esta."), tokens)
                            .size(11)
                            .color(tokens.text_muted),
                    );
                } else {
                    for bl in backlinks {
                        let target_label = match bl.heading.as_deref() {
                            Some(h) => format!("{} (#{h})", bl.source_title),
                            None => bl.source_title.clone(),
                        };
                        bl_col = bl_col.push(
                            button(
                                column![
                                    row![
                                        icons::icon(Icon::Link, 10.0, tokens.accent),
                                        text(target_label)
                                            .size(11)
                                            .font(tokens.font_medium())
                                            .color(tokens.text_primary),
                                    ]
                                    .spacing(5)
                                    .align_y(Alignment::Center),
                                    ui_text(bl.context.clone(), tokens)
                                        .size(10)
                                        .color(tokens.text_muted),
                                ]
                                .spacing(2),
                            )
                            .width(Length::Fill)
                            .padding([5, 7])
                            .style(theme::nav_item_button(false))
                            .on_press(Message::NotesSelectNote(bl.source_path.clone())),
                        );
                    }
                }
                reader_col = reader_col.push(bl_col);

                panel_col = panel_col.push(
                    scrollable(container(reader_col).padding([4, 6]).width(Length::Fill))
                        .height(Length::Fill)
                        .width(Length::Fill)
                        .style(theme::subtle_scrollbar),
                );
            }
        }

        container(panel_col.padding([12, 16]).height(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::editor_root_container)
            .into()
    }

    fn view_browser_panel(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let has_native = self.native_browser.integrated_enabled();

        let mode_badge = container(
            ui_text(
                if has_native {
                    "WebView2"
                } else {
                    tr("Externo")
                },
                tokens,
            )
            .size(10)
            .color(if has_native {
                tokens.accent
            } else {
                tokens.text_muted
            }),
        )
        .padding([1, 6])
        .style(theme::shortcut_badge);

        let header = row![
            icons::icon(Icon::Globe, 14.0, tokens.accent),
            text(tr("Navegador"))
                .size(12)
                .font(tokens.font_medium())
                .color(tokens.text_secondary),
            mode_badge,
            horizontal_space(),
            button(icons::icon(Icon::Close, 12.0, tokens.text_muted))
                .padding([4, 5])
                .style(theme::icon_ghost_button)
                .on_press(Message::Shortcut(AppShortcut::ClosePane)),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        let back_btn = {
            let b = button(icons::icon(
                Icon::ChevronLeft,
                13.0,
                if self.browser.can_go_back() {
                    tokens.text_primary
                } else {
                    tokens.text_muted
                },
            ))
            .padding([5, 6])
            .style(theme::icon_ghost_button);
            if self.browser.can_go_back() {
                b.on_press(Message::BrowserBack)
            } else {
                b
            }
        };

        let forward_btn = {
            let b = button(icons::icon(
                Icon::ChevronRight,
                13.0,
                if self.browser.can_go_forward() {
                    tokens.text_primary
                } else {
                    tokens.text_muted
                },
            ))
            .padding([5, 6])
            .style(theme::icon_ghost_button);
            if self.browser.can_go_forward() {
                b.on_press(Message::BrowserForward)
            } else {
                b
            }
        };

        let reload_btn = {
            let enabled = self.browser.current_url().is_some();
            let b = button(icons::icon(
                Icon::Refresh,
                12.0,
                if enabled {
                    tokens.text_primary
                } else {
                    tokens.text_muted
                },
            ))
            .padding([5, 6])
            .style(theme::icon_ghost_button);
            if enabled {
                b.on_press(Message::BrowserReload)
            } else {
                b
            }
        };

        let address_input = text_input("https://...", &self.browser.address_input)
            .id(text_input::Id::new("orbit-browser-address-input"))
            .on_input(Message::BrowserAddressChanged)
            .on_submit(Message::BrowserNavigateSubmit)
            .padding([5, 8])
            .size(12)
            .width(Length::Fill)
            .style(theme::command_input_style);

        let external_btn = button(icons::icon(Icon::ExternalLink, 12.0, tokens.text_secondary))
            .padding([5, 6])
            .style(theme::icon_ghost_button)
            .on_press(Message::BrowserOpenExternalCurrent);

        let nav_bar = row![
            back_btn,
            forward_btn,
            reload_btn,
            address_input,
            external_btn
        ]
        .spacing(4)
        .align_y(Alignment::Center);

        // Com uma pagina aberta no WebView embutido, ela ocupa a area abaixo da barra de
        // endereco, dentro da propria aba.
        if self.native_browser.is_embedded() && self.browser.current_url().is_some() {
            let mut content = column![
                header,
                nav_bar,
                horizontal_rule(1).style(theme::subtle_rule)
            ]
            .spacing(8)
            .padding(12)
            .height(Length::Fill);
            if let Some(ref err) = self.browser.error {
                content = content.push(ui_text(err, tokens).size(11).color(tokens.danger));
            }
            content = content.push(crate::webview_slot::WebViewSlot::new(
                tokens.bg_root,
                Message::BrowserViewport,
            ));
            return container(content)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(theme::sidebar_container)
                .into();
        }

        let mut body = column![].spacing(10);

        if let Some(ref err) = self.browser.error {
            body = body.push(
                container(ui_text(err, tokens).size(11).color(tokens.danger))
                    .width(Length::Fill)
                    .padding([6, 8])
                    .style(theme::settings_section_card),
            );
        } else if let Some(ref notice) = self.browser.notice {
            body = body.push(
                container(
                    ui_text(notice, tokens)
                        .size(11)
                        .color(tokens.text_secondary),
                )
                .width(Length::Fill)
                .padding([6, 8])
                .style(theme::settings_section_card),
            );
        }

        if has_native {
            let status_title = self
                .browser
                .page_title()
                .or_else(|| self.browser.current_url())
                .unwrap_or(tr("Nenhuma página aberta"));
            let status_sub = if self.browser.is_native_window_visible() {
                tr("Janela nativa WebView2 ativa. Shift+clique abre no navegador do sistema.")
            } else if self.native_browser.is_running() {
                tr("Janela WebView2 oculta em segundo plano.")
            } else {
                tr("Digite uma URL ou clique em um link para abrir no WebView2.")
            };

            let mut actions = row![].spacing(6);
            if self.browser.current_url().is_some() {
                actions = actions.push(
                    button(ui_text(tr("Focar janela"), tokens).size(11))
                        .padding([4, 9])
                        .style(theme::primary_button)
                        .on_press(Message::BrowserShowNativeWindow),
                );
                if self.browser.is_native_window_visible() {
                    actions = actions.push(
                        button(ui_text(tr("Ocultar"), tokens).size(11))
                            .padding([4, 9])
                            .style(theme::secondary_button)
                            .on_press(Message::BrowserHideNativeWindow),
                    );
                }
            }

            body = body.push(
                container(
                    column![
                        text(status_title)
                            .size(12)
                            .font(tokens.font_semibold())
                            .color(tokens.text_primary),
                        ui_text(status_sub, tokens)
                            .size(11)
                            .color(tokens.text_muted),
                        actions,
                    ]
                    .spacing(6),
                )
                .width(Length::Fill)
                .padding(10)
                .style(theme::settings_section_card),
            );
        } else {
            body = body.push(
                container(
                    column![
                        text(tr("Modo navegador do sistema"))
                            .size(12)
                            .font(tokens.font_semibold())
                            .color(tokens.text_primary),
                        ui_text(
                            tr("WebView2 integrado está ativo no build Windows (--features browser). Neste ambiente, URLs abrem no navegador padrão do sistema e ficam registradas no histórico abaixo."),
                            tokens,
                        )
                        .size(11)
                        .color(tokens.text_muted),
                    ]
                    .spacing(5),
                )
                .width(Length::Fill)
                .padding(10)
                .style(theme::settings_section_card),
            );
        }

        // Workspace quick links
        let ws_links: Vec<(String, String)> = self
            .active_workspace()
            .map(|w| {
                w.project_links
                    .iter()
                    .map(|l| (l.name.clone(), l.url.clone()))
                    .collect()
            })
            .unwrap_or_default();

        if !ws_links.is_empty() {
            let mut links_col = column![text(tr("Links do projeto"))
                .size(12)
                .font(tokens.font_medium())
                .color(tokens.text_muted)]
            .spacing(4);

            for (name, url) in ws_links {
                links_col = links_col.push(
                    button(
                        row![
                            icons::icon(Icon::Link, 12.0, tokens.accent),
                            column![
                                text(name)
                                    .size(11)
                                    .font(tokens.font_medium())
                                    .color(tokens.text_primary),
                                ui_text(url.clone(), tokens)
                                    .size(10)
                                    .color(tokens.text_muted),
                            ]
                            .spacing(1),
                        ]
                        .spacing(7)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([5, 8])
                    .style(theme::nav_item_button(false))
                    .on_press(Message::BrowserNavigateUrl(url)),
                );
            }
            body = body.push(links_col);
        }

        // Session navigation history
        let recent = self.browser.recent_history();
        let mut hist_col = column![text(tr("Histórico da sessão"))
            .size(12)
            .font(tokens.font_medium())
            .color(tokens.text_muted)]
        .spacing(4);

        if recent.is_empty() {
            hist_col = hist_col.push(
                ui_text(tr("Nenhuma página visitada nesta sessão."), tokens)
                    .size(11)
                    .color(tokens.text_muted),
            );
        } else {
            for (idx, url, is_current) in recent {
                hist_col = hist_col.push(
                    button(
                        row![
                            icons::icon(
                                Icon::Globe,
                                11.0,
                                if is_current {
                                    tokens.accent
                                } else {
                                    tokens.text_muted
                                },
                            ),
                            ui_text(url, tokens).size(11).color(if is_current {
                                tokens.text_primary
                            } else {
                                tokens.text_secondary
                            }),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([5, 8])
                    .style(theme::nav_item_button(is_current))
                    .on_press(Message::BrowserSelectHistory(idx)),
                );
            }
        }
        body = body.push(hist_col);

        let content = column![
            header,
            nav_bar,
            horizontal_rule(1).style(theme::subtle_rule),
            scrollable(body)
                .height(Length::Fill)
                .style(theme::subtle_scrollbar),
        ]
        .spacing(8)
        .padding(12)
        .height(Length::Fill);

        container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::sidebar_container)
            .into()
    }

    fn active_workspace(&self) -> Option<&Workspace> {
        self.workspaces
            .iter()
            .find(|w| w.id == self.active_workspace)
    }

    /// Vaults mapped to the active project that still exist on disk.
    fn active_linked_vaults(&self) -> Vec<PathBuf> {
        self.active_workspace()
            .map(|w| {
                w.linked_vaults
                    .iter()
                    .filter(|v| v.is_dir())
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Reference-notes block for AI prompts of the active project (`None` when no vault is
    /// mapped or nothing was found).
    fn active_vault_context(&self, query: Option<&str>, max_chars: usize) -> Option<String> {
        let vaults = self.active_linked_vaults();
        if vaults.is_empty() {
            return None;
        }
        let name = self.active_workspace().map(|w| w.name.clone())?;
        build_ai_vault_context(&vaults, &name, query, max_chars)
    }

    fn active_workspace_mut(&mut self) -> Option<&mut Workspace> {
        self.workspaces
            .iter_mut()
            .find(|w| w.id == self.active_workspace)
    }

    fn active_tabs(&self) -> Option<&TabManager> {
        self.workspace_tabs.get(&self.active_workspace)
    }

    fn active_tabs_mut(&mut self) -> Option<&mut TabManager> {
        self.workspace_tabs.get_mut(&self.active_workspace)
    }

    fn active_tab(&self) -> Option<&TerminalTab> {
        self.active_tabs().and_then(TabManager::active_tab)
    }

    fn active_session_id(&self) -> Option<SessionId> {
        self.active_tabs().and_then(TabManager::active_session)
    }

    /// Guarda a correção de um comando que o shell não achou, para escrever no próximo prompt.
    fn prepare_command_correction(&mut self, sid: SessionId) {
        if !self.config.command_corrections || self.is_agent_session(sid) {
            return;
        }
        // O texto digitado fica nos blocos do terminal (o bloco da sessão só tem o resumo).
        let Some(command) = self
            .terminals
            .get(&sid)
            .and_then(|t| t.blocks().blocks().last())
            .filter(|b| b.exit_code == Some(command_correction::NOT_FOUND_EXIT_CODE))
            .map(|b| b.command.clone())
        else {
            return;
        };
        let now = Instant::now();
        let stale = self
            .path_commands
            .as_ref()
            .is_none_or(|(at, _)| now.duration_since(*at) > StdDuration::from_secs(300));
        if stale {
            self.path_commands = Some((now, command_correction::path_executables()));
        }
        let known = self
            .path_commands
            .as_ref()
            .map(|(_, names)| names.as_slice())
            .unwrap_or_default();
        let history: Vec<String> = self
            .terminals
            .values()
            .flat_map(|t| t.blocks().blocks())
            .filter(|b| b.exit_code == Some(0))
            .map(|b| b.command.clone())
            .collect();
        if let Some(fixed) = command_correction::suggest(&command, known, &history) {
            let fixed: String = fixed.chars().filter(|c| !c.is_control()).collect();
            self.pending_corrections.insert(sid, (fixed, now));
        }
    }

    /// Escreve a correção pendente no prompt recém-aberto, sem Enter.
    fn type_command_correction(&mut self, sid: SessionId) {
        let Some((fixed, at)) = self.pending_corrections.remove(&sid) else {
            return;
        };
        if at.elapsed() > StdDuration::from_secs(3) || !self.ptys.contains_key(&sid) {
            return;
        }
        self.write_to_pty(sid, fixed.as_bytes());
        self.block_notice = Some(trf(
            "Comando não encontrado. Deixei \"{command}\" no prompt: Enter roda, Ctrl+U apaga.",
            &[("command", &fixed)],
        ));
    }

    fn session_ref(&self, id: SessionId) -> Option<&Session> {
        self.workspaces.iter().find_map(|w| w.session(id))
    }

    fn session_mut(&mut self, id: SessionId) -> Option<&mut Session> {
        self.workspaces.iter_mut().find_map(|w| w.session_mut(id))
    }
}

async fn pick_vault_folder(start_dir: Option<PathBuf>) -> Option<PathBuf> {
    pick_folder(tr("Selecionar pasta do vault Obsidian"), start_dir).await
}

/// Seletor de pasta nativo do sistema (`None` quando o usuario cancela).
async fn pick_folder(title: &str, start_dir: Option<PathBuf>) -> Option<PathBuf> {
    let mut dialog = rfd::AsyncFileDialog::new().set_title(title);
    if let Some(dir) = start_dir {
        if dir.is_dir() {
            dialog = dialog.set_directory(dir);
        }
    }
    dialog
        .pick_folder()
        .await
        .map(|handle| handle.path().to_path_buf())
}

fn suggested_virtual_file_name(title: &str) -> String {
    let base: String = title
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let base = base.trim_matches('_');
    format!("{}.txt", if base.is_empty() { "saida" } else { base })
}

fn suggested_scrollback_file_name(title: &str) -> String {
    let stem = suggested_virtual_file_name(title);
    let stem = stem.trim_end_matches(".txt");
    let stem = if stem == "saida" { "terminal" } else { stem };
    format!("{stem}-scrollback.txt")
}

async fn pick_scrollback_save_file(start_dir: Option<PathBuf>, name: String) -> Option<PathBuf> {
    // Override para automacao/testes em ambientes sem portal XDG (ex.: Xvfb): pula o dialogo.
    if let Some(dir) = std::env::var_os("ORBIT_SAVE_OUTPUT_DIR").map(PathBuf::from) {
        return Some(dir.join(&name));
    }
    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title(tr("Salvar saída em arquivo"))
        .set_file_name(&name)
        .add_filter(tr("Texto"), &["txt"]);
    if let Some(dir) = start_dir {
        if dir.is_dir() {
            dialog = dialog.set_directory(dir);
        }
    }
    dialog
        .save_file()
        .await
        .map(|handle| handle.path().to_path_buf())
}

async fn pick_virtual_save_file(start_dir: Option<PathBuf>, name: String) -> Option<PathBuf> {
    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title(tr("Salvar como"))
        .set_file_name(&name);
    if let Some(dir) = start_dir {
        if dir.is_dir() {
            dialog = dialog.set_directory(dir);
        }
    }
    dialog
        .save_file()
        .await
        .map(|handle| handle.path().to_path_buf())
}

async fn pick_theme_import_file(start_dir: Option<PathBuf>) -> Option<PathBuf> {
    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title(tr("Importar esquema de cores"))
        .add_filter(
            tr("Esquemas de cores"),
            &["json", "itermcolors", "toml", "jsonc"],
        );
    if let Some(dir) = start_dir {
        if dir.is_dir() {
            dialog = dialog.set_directory(dir);
        }
    }
    dialog
        .pick_file()
        .await
        .map(|handle| handle.path().to_path_buf())
}

async fn pick_theme_export_file(
    start_dir: Option<PathBuf>,
    suggested_name: String,
    format: ThemeExportFormat,
) -> Option<PathBuf> {
    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title(trf(
            "Exportar tema ({format})",
            &[("format", &format.label())],
        ))
        .set_file_name(&suggested_name)
        .add_filter(format.label(), &[format.extension()]);
    if let Some(dir) = start_dir {
        if dir.is_dir() {
            dialog = dialog.set_directory(dir);
        }
    }
    dialog
        .save_file()
        .await
        .map(|handle| handle.path().to_path_buf())
}

async fn pick_theme_image_file(start_dir: Option<PathBuf>) -> Option<PathBuf> {
    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title(tr("Escolher imagem para o tema"))
        .add_filter(tr("Imagens"), SUPPORTED_BACKGROUND_EXTENSIONS);
    if let Some(dir) = start_dir {
        if dir.is_dir() {
            dialog = dialog.set_directory(dir);
        }
    }
    dialog
        .pick_file()
        .await
        .map(|handle| handle.path().to_path_buf())
}

async fn pick_background_image_file(start_dir: Option<PathBuf>) -> Option<PathBuf> {
    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title(tr("Escolher imagem de fundo"))
        .add_filter(tr("Imagens"), SUPPORTED_BACKGROUND_EXTENSIONS);
    if let Some(dir) = start_dir {
        if dir.is_dir() {
            dialog = dialog.set_directory(dir);
        }
    }
    dialog
        .pick_file()
        .await
        .map(|handle| handle.path().to_path_buf())
}

impl Drop for OrbitApp {
    fn drop(&mut self) {
        self.persist_state();
        for pty in self.ptys.values() {
            pty.close();
        }
        self.native_browser.shutdown();
    }
}

fn listen_welcome_events(
    event: Event,
    status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
            Some(Message::ModifiersChanged(modifiers))
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modified_key,
            modifiers,
            ..
        }) => {
            if let Some(shortcut) = match_shortcut(&key, &modified_key, modifiers) {
                return Some(Message::Shortcut(shortcut));
            }
            match key {
                Key::Named(Named::ArrowDown) => Some(Message::WelcomeMoveFocus(1)),
                Key::Named(Named::ArrowUp) => Some(Message::WelcomeMoveFocus(-1)),
                Key::Named(Named::Enter) if status == event::Status::Ignored => {
                    Some(Message::WelcomeActivate)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn listen_app_events(event: Event, status: event::Status, window: window::Id) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
            Some(Message::ModifiersChanged(modifiers))
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modified_key,
            modifiers,
            ..
        }) => match_shortcut(&key, &modified_key, modifiers)
            .filter(|sc| app_shortcut_applies(*sc, status))
            .map(Message::Shortcut),
        _ => None,
    }
}

/// Atalhos que tambem sao teclas de edicao (Ctrl+Shift+setas, F2) ficam com o campo de
/// texto que os consumiu; os demais valem sempre.
fn app_shortcut_applies(shortcut: AppShortcut, status: event::Status) -> bool {
    !shortcut.is_text_editing_conflict() || status == event::Status::Ignored
}

/// Edicao do titulo da aba: Esc cancela; Enter fica com o campo (on_submit).
fn listen_tab_rename_events(
    event: Event,
    _status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
            Some(Message::ModifiersChanged(modifiers))
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modified_key,
            modifiers,
            ..
        }) => {
            if matches!(key, Key::Named(Named::Escape)) {
                return Some(Message::TabRenameCancel);
            }
            match_shortcut(&key, &modified_key, modifiers)
                .filter(|sc| !sc.is_text_editing_conflict())
                .map(Message::Shortcut)
        }
        _ => None,
    }
}

/// Detalhe de um passo do grafo da execucao: o que rodou e o inicio do resultado.
/// Vírgula decimal nas durações quando a interface está em português.
fn decimal_comma() -> bool {
    crate::i18n::language() == crate::i18n::Language::Portuguese
}

/// Selo do estado de um pedido: Rodando, Concluído, Erro, Interrompido.
fn run_badge<'a>(state: trace_flow::RunState, tokens: ThemeTokens) -> Element<'a, Message> {
    let color = state.color(&tokens);
    container(
        row![
            status_dot(color, 6.0),
            ui_text(state.label(), tokens)
                .size(type_scale::LABEL)
                .font(tokens.font_medium())
                .color(color),
        ]
        .spacing(5)
        .align_y(Alignment::Center),
    )
    .padding([2, 7])
    .style(theme::status_badge(color))
    .into()
}

/// `12 s · 8 passos · 6 ferramentas`.
fn run_meta(tree: &trace_flow::FlowTree, now: DateTime<Utc>, comma: bool) -> String {
    let root = &tree.nodes[0];
    let mut parts = Vec::new();
    let total = tree
        .nodes
        .iter()
        .filter_map(|n| n.started)
        .min()
        .map(|start| {
            let end = root.ended.unwrap_or(now);
            (end - start).num_milliseconds().max(0)
        });
    if let Some(ms) = total {
        parts.push(agent_flow::duration_label(ms, comma));
    }
    parts.push(match root.steps {
        1 => tr("1 passo").to_string(),
        n => trf("{count} passos", &[("count", &n)]),
    });
    parts.push(match tree.tool_count() {
        1 => tr("1 ferramenta").to_string(),
        n => trf("{count} ferramentas", &[("count", &n)]),
    });
    parts.join(" · ")
}

/// Botão só de ícone, com a dica ao passar o mouse.
fn flow_icon_button<'a>(
    icon: Icon,
    tip: &'static str,
    msg: Message,
    tokens: ThemeTokens,
) -> Element<'a, Message> {
    tooltip(
        button(icons::icon(icon, 13.0, tokens.text_muted))
            .padding(5)
            .style(theme::icon_ghost_button)
            .on_press(msg),
        container(
            ui_text(tip, tokens)
                .size(type_scale::LABEL)
                .color(tokens.text_secondary),
        )
        .padding([4, 8])
        .style(theme::tooltip_box),
        tooltip::Position::Bottom,
    )
    .into()
}

/// Detalhe de um passo: tipo, título, estado, horários e as seções de entrada e resultado.
fn view_flow_details<'a>(
    step: &'a TraceStep,
    tree: &trace_flow::FlowTree,
    id: &str,
    tokens: ThemeTokens,
    now: DateTime<Utc>,
    on_select: fn(String) -> Message,
    on_toggle_group: fn(String) -> Message,
) -> Element<'a, Message> {
    let mono = crate::terminal::FONT_REGULAR;
    let node = tree.find(id).map(|i| &tree.nodes[i]);
    let kind = node.map_or(trace_flow::NodeKind::Tool, |n| n.kind);
    let color = node.map_or(tokens.text_muted, |n| trace_flow::node_color(n, &tokens));
    let label = match step.kind {
        StepKind::Prompt => tr("Pedido").to_string(),
        StepKind::Reply => tr("Resposta").to_string(),
        StepKind::Subagent => trf("Subagente · {kind}", &[("kind", &step.tool)]),
        StepKind::Tool => step.tool.clone(),
    };
    let state = match step.state {
        SubtaskState::Running | SubtaskState::Pending => trace_flow::RunState::Running,
        SubtaskState::Failed => trace_flow::RunState::Error,
        SubtaskState::Skipped => trace_flow::RunState::Stopped,
        SubtaskState::Done => trace_flow::RunState::Done,
    };
    let head = row![
        container(Space::new(Length::Fixed(4.0), Length::Fixed(14.0)))
            .style(theme::flow_kind_bar(color)),
        ui_text(label.to_uppercase(), tokens)
            .size(type_scale::CAPTION)
            .font(tokens.font_semibold())
            .color(color),
        horizontal_space(),
        flow_icon_button(Icon::Close, tr("Fechar"), on_select(id.to_string()), tokens),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let title = agent_flow::step_title(step);
    let mut col = column![head].spacing(12);
    if !title.is_empty() {
        col = col.push(
            ui_text(truncate_single_line(&title, 240), tokens)
                .size(type_scale::BODY)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
        );
    }
    let comma = decimal_comma();
    let duration = agent_flow::duration_ms(step, now)
        .map(|ms| agent_flow::duration_label(ms, comma))
        .unwrap_or_else(|| "–".to_string());
    let started = step
        .started
        .map(trace_flow::clock_time)
        .unwrap_or_else(|| "–".to_string());
    let fact = |label: &'static str, value: String| {
        column![
            ui_text(label, tokens)
                .size(type_scale::LABEL)
                .color(tokens.text_muted),
            text(value)
                .size(type_scale::META)
                .font(mono)
                .color(tokens.text_primary),
        ]
        .spacing(2)
        .width(Length::Fill)
    };
    col = col.push(
        row![
            column![
                ui_text(tr("Estado"), tokens)
                    .size(type_scale::LABEL)
                    .color(tokens.text_muted),
                run_badge(state, tokens),
            ]
            .spacing(4)
            .width(Length::Fill),
            fact(tr("Início"), started),
            fact(tr("Duração"), duration),
        ]
        .spacing(10),
    );
    if kind == trace_flow::NodeKind::Subagent {
        let inner = step
            .inner
            .iter()
            .filter(|s| s.kind != StepKind::Prompt)
            .count();
        let note = if inner == 0 {
            tr("Os passos deste subagente não aparecem no registro local do Claude Code.")
                .to_string()
        } else {
            trf(
                "{count} passos dentro deste subagente, à direita dele no grafo.",
                &[("count", &inner)],
            )
        };
        col = col.push(
            ui_text(note, tokens)
                .size(type_scale::META)
                .color(tokens.text_muted),
        );
    }
    let section = |label: &'static str, value: &'a str| {
        column![
            ui_text(label, tokens)
                .size(type_scale::LABEL)
                .font(tokens.font_semibold())
                .color(tokens.text_muted),
            container(
                text(value)
                    .size(type_scale::META)
                    .font(mono)
                    .color(tokens.text_secondary),
            )
            .width(Length::Fill)
            .padding([8, 10])
            .style(theme::sidebar_empty_card),
        ]
        .spacing(6)
    };
    if !step.input.trim().is_empty() {
        let label = if matches!(step.kind, StepKind::Prompt | StepKind::Reply) {
            tr("Texto")
        } else {
            tr("Entrada")
        };
        col = col.push(section(label, step.input.as_str()));
    }
    if !step.output.trim().is_empty() {
        col = col.push(section(tr("Resultado"), step.output.as_str()));
    }
    // Ferramenta de um grupo aberto: oferece juntar de novo.
    let parent_group = node
        .and_then(|n| n.parent)
        .map(|p| format!("{}{}", trace_flow::GROUP_PREFIX, tree.nodes[p].id))
        .filter(|_| step.kind == StepKind::Tool);
    if let Some(group) = parent_group {
        let siblings = tree.nodes[node.and_then(|n| n.parent).unwrap_or(0)]
            .children
            .iter()
            .filter(|&&c| tree.nodes[c].kind == trace_flow::NodeKind::Tool)
            .count();
        if siblings >= 2 {
            col = col.push(
                button(ui_text(tr("Agrupar as ferramentas"), tokens).size(type_scale::META))
                    .padding([4, 10])
                    .style(theme::secondary_button)
                    .on_press(on_toggle_group(group)),
            );
        }
    }
    scrollable(container(col).padding(Padding {
        top: 14.0,
        right: 16.0,
        bottom: 16.0,
        left: 14.0,
    }))
    .height(Length::Fill)
    .style(theme::subtle_scrollbar)
    .into()
}

fn listen_agent_run_events(
    event: Event,
    _status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
            Some(Message::ModifiersChanged(modifiers))
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Escape),
            ..
        }) => Some(Message::AgentRunClose),
        _ => None,
    }
}

fn listen_processes_events(
    event: Event,
    _status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
            Some(Message::ModifiersChanged(modifiers))
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Escape),
            ..
        }) => Some(Message::ProcessesClose),
        _ => None,
    }
}

fn listen_block_ai_events(
    event: Event,
    status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    block_ai::key_msg(&event, status).map(Message::BlockAi)
}

fn listen_agent_options_events(
    event: Event,
    status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    agent_options::key_msg(&event, status).map(Message::AgentOptions)
}

fn listen_block_filter_events(
    event: Event,
    status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    block_filter::key_msg(&event, status).map(Message::BlockFilter)
}

fn listen_history_events(
    event: Event,
    status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    let toggle = matches!(
        &event,
        Event::Keyboard(keyboard::Event::KeyPressed { key, modified_key, modifiers, .. })
            if match_shortcut(key, modified_key, *modifiers) == Some(AppShortcut::HistorySearch)
    );
    history_search::key_msg(&event, status, toggle).map(Message::History)
}

fn listen_global_events(
    event: Event,
    status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    let toggle = matches!(
        &event,
        Event::Keyboard(keyboard::Event::KeyPressed { key, modified_key, modifiers, .. })
            if match_shortcut(key, modified_key, *modifiers) == Some(AppShortcut::FindInTerminal)
    );
    global_search::key_msg(&event, status, toggle).map(Message::Global)
}

fn listen_snippet_events(
    event: Event,
    status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    if let Some(direction) = crate::keyboard_focus::focus_move_for_event(&event, status) {
        return Some(Message::FocusMove(direction));
    }
    match event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Escape),
            ..
        }) => Some(Message::SnippetRunner(snippet_runner::Msg::Close)),
        _ => None,
    }
}

fn listen_azure_events(event: Event, status: event::Status, window: window::Id) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    crate::azure_panel::key_msg(&event, status).map(Message::Azure)
}

/// Janela aberta na area de Git: Esc fecha.
fn listen_git_view_dialog_events(
    event: Event,
    _status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
            Some(Message::ModifiersChanged(modifiers))
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Escape),
            ..
        }) => Some(Message::GitView(git_view::Msg::CloseDialog)),
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Enter),
            ..
        }) => Some(Message::GitView(git_view::Msg::DialogEnter)),
        _ => None,
    }
}

fn listen_git_events(event: Event, _status: event::Status, window: window::Id) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
            Some(Message::ModifiersChanged(modifiers))
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Escape),
            ..
        }) => Some(Message::Git(git_panel::Msg::Close)),
        Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modified_key,
            modifiers,
            ..
        }) => match match_shortcut(&key, &modified_key, modifiers) {
            Some(AppShortcut::ToggleGit) => Some(Message::Git(git_panel::Msg::Close)),
            _ => None,
        },
        _ => None,
    }
}

fn listen_docker_events(
    event: Event,
    _status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
            Some(Message::ModifiersChanged(modifiers))
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Escape),
            ..
        }) => Some(Message::Docker(docker_panel::Msg::Close)),
        _ => None,
    }
}

fn listen_agent_inbox_events(
    event: Event,
    _status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
            Some(Message::ModifiersChanged(modifiers))
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Escape),
            ..
        }) => Some(Message::AgentInbox(agent_inbox::Msg::Close)),
        _ => None,
    }
}

fn listen_project_links_events(
    event: Event,
    status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    if let Some(direction) = crate::keyboard_focus::focus_move_for_event(&event, status) {
        return Some(Message::FocusMove(direction));
    }
    match event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
            Some(Message::ModifiersChanged(modifiers))
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Escape),
            ..
        }) => Some(Message::CloseProjectLinksModal),
        _ => None,
    }
}

/// Focus the visible code editor.
///
/// Iced 0.13's `text_editor` has no widget `Id`, so this operation focuses the first
/// focusable widget without an id (only the editor qualifies: every `text_input` in Orbit
/// carries an explicit id) and unfocuses everything else.
/// Campo de edicao inline do titulo da aba.
const TAB_RENAME_INPUT_ID: &str = "orbit-tab-rename";

fn focus_code_editor() -> Task<Message> {
    struct FocusAnonymous {
        done: bool,
    }

    impl<T> iced::advanced::widget::Operation<T> for FocusAnonymous {
        fn container(
            &mut self,
            _id: Option<&iced::advanced::widget::Id>,
            _bounds: iced::Rectangle,
            operate_on_children: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation<T>),
        ) {
            operate_on_children(self);
        }

        fn focusable(
            &mut self,
            state: &mut dyn iced::advanced::widget::operation::Focusable,
            id: Option<&iced::advanced::widget::Id>,
        ) {
            if id.is_none() && !self.done {
                state.focus();
                self.done = true;
            } else {
                state.unfocus();
            }
        }
    }

    iced::advanced::widget::operate(FocusAnonymous { done: false })
}

/// Index workspace files on a background thread so the UI stays responsive.
async fn index_workspace_files(root: PathBuf) -> (PathBuf, Vec<WorkspaceFileEntry>) {
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    let scan_root = root.clone();
    std::thread::spawn(move || {
        let _ = tx.send(scan_workspace_files(&scan_root));
    });
    let files = rx.await.unwrap_or_default();
    (root, files)
}

/// Key bindings for the code editor: app shortcuts (Ctrl+S, Ctrl+F, Ctrl+W, Ctrl+P, ...)
/// are left to the global listener, and Tab inserts four spaces.
/// `Ctrl+Z` (`Cmd+Z` no macOS) sem Shift nem Alt.
fn is_undo_press(key: &Key, modifiers: keyboard::Modifiers) -> bool {
    (modifiers.control() || modifiers.command())
        && !modifiers.shift()
        && !modifiers.alt()
        && matches!(key.as_ref(), Key::Character(c) if c.eq_ignore_ascii_case("z"))
}

/// Com a busca aberta, o `Ctrl+Z` fica com o listener da barra (que tambem cobre os campos
/// de busca e substituicao), para nao desfazer duas vezes. `markdown` traz o arquivo quando
/// ele e Markdown: la o `Ctrl+V` passa pelo app (URL sobre selecao vira link).
fn editor_key_binding(
    press: text_editor::KeyPress,
    find_open: bool,
    markdown: Option<FileId>,
) -> Option<text_editor::Binding<Message>> {
    if press.status != text_editor::Status::Focused {
        return None;
    }
    if let Some(file_id) = markdown {
        if crate::markdown_paste::is_link_paste_press(&press) {
            return Some(text_editor::Binding::Custom(Message::EditorPaste(file_id)));
        }
    }
    if match_shortcut(&press.key, &press.key, press.modifiers)
        .is_some_and(|sc| !sc.is_text_editing_conflict())
    {
        return None;
    }
    if is_undo_press(&press.key, press.modifiers) {
        return (!find_open).then_some(text_editor::Binding::Custom(Message::EditorUndoReplace));
    }
    if let Key::Named(Named::Tab) = press.key.as_ref() {
        if press.modifiers.is_empty() {
            return Some(text_editor::Binding::Sequence(vec![
                text_editor::Binding::Insert(' ');
                4
            ]));
        }
        return None;
    }
    text_editor::Binding::from_key_press(press)
}

/// Teclas do editor de notas: `Ctrl+V` passa pelo app (URL sobre seleção vira link) e
/// `Ctrl+Z` desfaz essa colagem; o resto segue o padrão do iced.
fn notes_editor_key_binding(press: text_editor::KeyPress) -> Option<text_editor::Binding<Message>> {
    if press.status != text_editor::Status::Focused {
        return None;
    }
    if crate::markdown_paste::is_link_paste_press(&press) {
        return Some(text_editor::Binding::Custom(Message::NotesPaste));
    }
    if crate::markdown_paste::is_undo_press(&press) {
        return Some(text_editor::Binding::Custom(Message::NotesUndoLinkPaste));
    }
    text_editor::Binding::from_key_press(press)
}

/// Teclas do compositor: Ctrl+Enter envia, Esc fecha, Enter quebra linha; atalhos globais
/// ficam com o listener do app.
fn composer_key_binding(
    press: text_editor::KeyPress,
    list_open: bool,
    vim: Option<composer_vim::VimState>,
) -> Option<text_editor::Binding<Message>> {
    if press.status != text_editor::Status::Focused {
        return None;
    }
    let custom = |m| Some(text_editor::Binding::Custom(m));
    let vim_mode = vim.map(|v| v.mode);
    match press.key.as_ref() {
        Key::Named(Named::Escape) if list_open => {
            return custom(Message::ComposerSuggestionDismiss)
        }
        Key::Named(Named::Escape) if vim_mode == Some(VimMode::Insert) => {
            return custom(Message::ComposerVim(composer_vim::VimCommand::Normal));
        }
        Key::Named(Named::Escape) => return custom(Message::ComposerClose),
        Key::Named(Named::Enter) if press.modifiers.control() => {
            return custom(Message::ComposerSend);
        }
        Key::Character("v") if press.modifiers.command() && !press.modifiers.alt() => {
            return custom(Message::ComposerPaste);
        }
        Key::Named(Named::Insert) if press.modifiers.shift() => {
            return custom(Message::ComposerPaste);
        }
        Key::Named(Named::ArrowDown) if list_open => {
            return custom(Message::ComposerSuggestionNext)
        }
        Key::Named(Named::ArrowUp) if list_open => return custom(Message::ComposerSuggestionPrev),
        Key::Named(Named::Enter | Named::Tab) if list_open => {
            return custom(Message::ComposerSuggestionAccept);
        }
        _ => {}
    }
    if let Some(state) = vim.filter(|v| v.mode == VimMode::Normal) {
        if !press.modifiers.control() && !press.modifiers.alt() && !press.modifiers.logo() {
            let key = match press.key.as_ref() {
                Key::Named(named) => Some(composer_vim::NormalKey::Named(named)),
                _ => press
                    .text
                    .as_deref()
                    .and_then(|t| t.chars().find(|c| !c.is_control()))
                    .map(composer_vim::NormalKey::Char),
            };
            return key.and_then(|key| {
                composer_vim::normal_binding(key, state.pending, Message::ComposerVim)
            });
        }
    }
    if match_shortcut(&press.key, &press.key, press.modifiers)
        .is_some_and(|sc| !sc.is_text_editing_conflict())
    {
        return None;
    }
    text_editor::Binding::from_key_press(press)
}

fn window_event_message(event: &Event, window: window::Id) -> Option<Message> {
    match event {
        Event::Window(window::Event::Focused) => Some(Message::WindowFocusChanged(window, true)),
        Event::Window(window::Event::Unfocused) => Some(Message::WindowFocusChanged(window, false)),
        Event::Window(window::Event::Resized(size)) => Some(Message::WindowResized(window, *size)),
        Event::Window(window::Event::CloseRequested) => Some(Message::WindowCloseRequested(window)),
        Event::Window(window::Event::FileDropped(path)) => {
            Some(Message::FileDropped(window, path.clone()))
        }
        _ => None,
    }
}

fn listen_explorer_press_events(
    event: Event,
    _status: event::Status,
    _window: window::Id,
) -> Option<Message> {
    match event {
        Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)) => {
            Some(Message::ExplorerPointerPressed(Instant::now()))
        }
        _ => None,
    }
}

fn listen_explorer_drag_events(
    event: Event,
    _status: event::Status,
    _window: window::Id,
) -> Option<Message> {
    match event {
        Event::Mouse(iced::mouse::Event::ButtonPressed(_)) => {
            Some(Message::ExplorerDragPressed(Instant::now()))
        }
        Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)) => {
            Some(Message::ExplorerDragReleased)
        }
        _ => None,
    }
}

fn listen_close_guard_events(
    event: Event,
    _status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) => match key {
            Key::Named(Named::Escape) => Some(Message::CloseGuard(CloseChoice::Cancel)),
            Key::Named(Named::Enter) => Some(Message::CloseGuard(CloseChoice::Proceed)),
            _ => None,
        },
        _ => None,
    }
}

fn listen_dirty_close_events(
    event: Event,
    _status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) => match key {
            Key::Named(Named::Escape) => Some(Message::DirtyCloseCancel),
            Key::Named(Named::Enter) => Some(Message::DirtyCloseSaveAndProceed),
            _ => None,
        },
        _ => None,
    }
}

/// `12345` -> `12.345`, como se lê em português.
fn format_thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(ch);
    }
    out
}

fn listen_peek_events(event: Event, status: event::Status, window: window::Id) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    link_peek::key_msg(&event, status).map(Message::Peek)
}

/// A prévia só baixa páginas http/https; outros esquemas seguem pelo Ctrl+clique.
fn peek_supports_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn listen_link_confirm_events(
    event: Event,
    _status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) => match key {
            Key::Named(Named::Escape) => Some(Message::LinkOpenCancel),
            Key::Named(Named::Enter) => Some(Message::LinkOpenConfirm),
            _ => None,
        },
        _ => None,
    }
}

fn listen_paste_guard_events(
    event: Event,
    _status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) => match key {
            Key::Named(Named::Escape) => Some(Message::PasteGuard(PasteChoice::Cancel)),
            Key::Named(Named::Enter) => Some(Message::PasteGuard(PasteChoice::Paste)),
            _ => None,
        },
        _ => None,
    }
}

fn listen_file_finder_events(
    event: Event,
    status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modified_key,
            modifiers,
            ..
        }) => {
            if match_shortcut(&key, &modified_key, modifiers) == Some(AppShortcut::QuickOpenFile) {
                return Some(Message::QuickOpenClose);
            }
            match key {
                Key::Named(Named::Escape) => Some(Message::QuickOpenClose),
                Key::Named(Named::ArrowUp) => Some(Message::QuickOpenMoveSelection(-1)),
                Key::Named(Named::ArrowDown) => Some(Message::QuickOpenMoveSelection(1)),
                Key::Named(Named::Enter) if status == event::Status::Ignored => {
                    Some(Message::QuickOpenConfirm)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn listen_explorer_inline_events(
    event: Event,
    _status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
            Some(Message::ModifiersChanged(modifiers))
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modified_key,
            modifiers,
            ..
        }) => {
            if let Some(sc) = match_shortcut(&key, &modified_key, modifiers) {
                return Some(Message::Shortcut(sc));
            }
            if matches!(key, Key::Named(Named::Escape)) {
                return Some(Message::ExplorerInlineCancel);
            }
            None
        }
        _ => None,
    }
}

/// Alternador Ctrl+Tab aberto: Tab/Shift+Tab escolhem, Esc cancela, soltar Ctrl ativa.
fn listen_tab_switcher_events(
    event: Event,
    _status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) if !modifiers.control() => {
            Some(Message::TabSwitcherRelease)
        }
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
            Some(Message::ModifiersChanged(modifiers))
        }
        Event::Keyboard(keyboard::Event::KeyReleased {
            key: Key::Named(Named::Control),
            ..
        }) => Some(Message::TabSwitcherRelease),
        Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => match key {
            Key::Named(Named::Tab) => Some(Message::TabSwitcherStep(modifiers.shift())),
            Key::Named(Named::ArrowDown) => Some(Message::TabSwitcherStep(false)),
            Key::Named(Named::ArrowUp) => Some(Message::TabSwitcherStep(true)),
            Key::Named(Named::Escape) => Some(Message::TabSwitcherCancel),
            Key::Named(Named::Enter) => Some(Message::TabSwitcherRelease),
            _ => None,
        },
        _ => None,
    }
}

fn listen_editor_find_events(
    event: Event,
    _status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
            Some(Message::ModifiersChanged(modifiers))
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modified_key,
            modifiers,
            ..
        }) => {
            if let Some(sc) = match_shortcut(&key, &modified_key, modifiers) {
                return Some(Message::Shortcut(sc));
            }
            match key {
                Key::Named(Named::Escape) => Some(Message::EditorCloseFind),
                // Com a busca aberta, o editor deixa o `Ctrl+Z` para ca (ver `editor_key_binding`).
                _ if is_undo_press(&key, modifiers) => Some(Message::EditorUndoReplace),
                Key::Named(Named::F3) if modifiers.shift() => Some(Message::EditorFindPrev),
                Key::Named(Named::F3) => Some(Message::EditorFindNext),
                _ => None,
            }
        }
        _ => None,
    }
}

fn listen_quick_select_events(
    event: Event,
    _status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modified_key,
            modifiers,
            ..
        }) => {
            if let Some(sc) = match_shortcut(&key, &modified_key, modifiers) {
                return Some(match sc {
                    AppShortcut::QuickSelect => Message::QuickSelectClose,
                    other => Message::Shortcut(other),
                });
            }
            quick_select_key_message(&key, modifiers)
        }
        Event::Mouse(iced::mouse::Event::ButtonPressed(_)) => Some(Message::QuickSelectClose),
        _ => None,
    }
}

/// Tecla durante a seleção rápida: letra do rótulo, apagar ou sair.
fn quick_select_key_message(key: &Key, modifiers: keyboard::Modifiers) -> Option<Message> {
    match key {
        Key::Named(Named::Escape) => Some(Message::QuickSelectClose),
        Key::Named(Named::Backspace) => Some(Message::QuickSelectBackspace),
        Key::Character(s) if !modifiers.control() && !modifiers.alt() && !modifiers.logo() => {
            let mut chars = s.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if c.is_ascii_alphabetic() => Some(Message::QuickSelectKey(
                    c.to_ascii_lowercase(),
                    modifiers.shift() || c.is_ascii_uppercase(),
                )),
                _ => None,
            }
        }
        _ => None,
    }
}

fn listen_terminal_search_events(
    event: Event,
    _status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
            Some(Message::ModifiersChanged(modifiers))
        }
        Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modified_key,
            modifiers,
            ..
        }) => {
            if let Some(sc) = match_shortcut(&key, &modified_key, modifiers) {
                return Some(Message::Shortcut(sc));
            }
            match key {
                Key::Named(Named::Escape) => Some(Message::TermSearchClose),
                Key::Named(Named::F3) if modifiers.shift() => Some(Message::TermSearchPrev),
                Key::Named(Named::F3) => Some(Message::TermSearchNext),
                _ => None,
            }
        }
        _ => None,
    }
}

fn listen_palette_events(
    event: Event,
    status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modified_key,
            modifiers,
            ..
        }) => {
            if match_shortcut(&key, &modified_key, modifiers)
                == Some(AppShortcut::ToggleCommandPalette)
            {
                return Some(Message::PaletteClose);
            }
            match key {
                Key::Named(Named::Escape) => Some(Message::PaletteEscape),
                Key::Named(Named::Tab) if modifiers.shift() => {
                    Some(Message::PaletteFileActionsLeave)
                }
                Key::Named(Named::Tab) => Some(Message::PaletteFileActionsEnter),
                Key::Named(Named::ArrowUp) => Some(Message::PaletteMoveSelection(-1)),
                Key::Named(Named::ArrowDown) => Some(Message::PaletteMoveSelection(1)),
                Key::Named(Named::Enter) if status == event::Status::Ignored => {
                    Some(Message::PaletteExecuteSelected)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn listen_agent_picker_events(
    event: Event,
    _status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modified_key,
            modifiers,
            ..
        }) => {
            if match_shortcut(&key, &modified_key, modifiers) == Some(AppShortcut::OpenAgentPicker)
            {
                return Some(Message::CloseAgentPicker);
            }
            match key {
                Key::Named(Named::Escape) => Some(Message::CloseAgentPicker),
                Key::Named(Named::ArrowUp) => Some(Message::AgentPickerMoveSelection(-1)),
                Key::Named(Named::ArrowDown) => Some(Message::AgentPickerMoveSelection(1)),
                Key::Named(Named::Enter) => Some(Message::AgentPickerLaunchSelected),
                Key::Character(ref s)
                    if !modifiers.control()
                        && !modifiers.alt()
                        && !modifiers.logo()
                        && s.eq_ignore_ascii_case("r") =>
                {
                    Some(Message::RescanAgents)
                }
                Key::Character(ref s)
                    if !modifiers.control()
                        && !modifiers.alt()
                        && !modifiers.logo()
                        && s.eq_ignore_ascii_case("w") =>
                {
                    Some(Message::AgentPickerToggleIsolation)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn listen_shortcut_recording_events(
    event: Event,
    _status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    crate::shortcut_settings::capture(&event).map(Message::ShortcutSettings)
}

fn listen_settings_events(
    event: Event,
    status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    if let Some(direction) = crate::keyboard_focus::focus_move_for_event(&event, status) {
        return Some(Message::FocusMove(direction));
    }
    match event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modified_key,
            modifiers,
            ..
        }) => {
            if match_shortcut(&key, &modified_key, modifiers) == Some(AppShortcut::ToggleSettings) {
                return Some(Message::CloseSettings);
            }
            match key {
                Key::Named(Named::Escape) => Some(Message::SettingsEscape),
                _ => None,
            }
        }
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
            Some(Message::ThemeCompareModifiers(modifiers))
        }
        _ => None,
    }
}

fn os_shell_presets() -> Vec<(&'static str, String)> {
    #[cfg(windows)]
    {
        // PowerShell 7 from the Store or Program Files may be missing from PATH:
        // point the preset at the binary that discovery found in that case.
        let pwsh = orbit_pty::preferred_pwsh()
            .filter(|c| c.edition == orbit_pty::PowerShellEdition::Core)
            .map(|c| c.program())
            .unwrap_or_else(|| "pwsh.exe".to_string());
        vec![
            ("pwsh.exe", pwsh),
            ("powershell.exe", "powershell.exe".to_string()),
            ("cmd.exe", "cmd.exe".to_string()),
            ("wsl.exe", "wsl.exe".to_string()),
        ]
    }
    #[cfg(not(windows))]
    {
        [
            ("bash", "/bin/bash"),
            ("zsh", "/bin/zsh"),
            ("sh", "/bin/sh"),
            ("fish", "fish"),
        ]
        .into_iter()
        .map(|(label, value)| (label, value.to_string()))
        .collect()
    }
}

fn expand_tilde_path(raw: &str) -> PathBuf {
    if raw == "~" || raw.starts_with("~/") || raw.starts_with("~\\") {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        if let Some(home_dir) = home {
            if raw == "~" {
                return home_dir;
            }
            let rest = &raw[2..];
            return home_dir.join(rest);
        }
    }
    PathBuf::from(raw)
}

fn first_available_agent_index(agents: &[DetectedAgent]) -> usize {
    agents
        .iter()
        .position(DetectedAgent::is_available)
        .unwrap_or(0)
}

/// Apply the configured accent (preset or hex) on top of a resolved theme.
fn apply_accent(resolved: &ResolvedTheme, accent: Option<&str>) -> ResolvedTheme {
    match accent.and_then(|raw| orbit_core::resolve_accent(raw, resolved.is_light)) {
        Some(base) if base != resolved.accent => resolved.with_accent(base),
        _ => resolved.clone(),
    }
}

/// Optional 5px state dot shown before a tab title.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabDot {
    /// Agent running: accent.
    Running,
    /// Modified file or agent waiting for input: `warn`.
    Attention,
}

fn tab_state_dot(is_dirty: bool, agent: Option<AgentStatus>) -> Option<TabDot> {
    match agent {
        Some(AgentStatus::Running) => Some(TabDot::Running),
        Some(AgentStatus::WaitingInput) => Some(TabDot::Attention),
        _ if is_dirty => Some(TabDot::Attention),
        _ => None,
    }
}

/// The tab close button is always shown on the active tab and on hover otherwise.
fn tab_close_visible(is_active: bool, hovered: bool) -> bool {
    is_active || hovered
}

fn listen_title_drag_events(
    event: Event,
    _status: event::Status,
    _window: window::Id,
) -> Option<Message> {
    match event {
        Event::Mouse(iced::mouse::Event::CursorMoved { .. }) => Some(Message::TitleBarPointerMoved),
        Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)) => {
            Some(Message::TitleBarReleased)
        }
        _ => None,
    }
}

fn listen_manual_resize_events(
    event: Event,
    _status: event::Status,
    _window: window::Id,
) -> Option<Message> {
    match event {
        Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
            Some(Message::ManualResizeMove(position))
        }
        Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)) => {
            Some(Message::ManualResizeEnd)
        }
        _ => None,
    }
}

fn agent_status_color(status: AgentStatus, tokens: &theme::ThemeTokens) -> Color {
    match status {
        AgentStatus::Running => tokens.accent,
        AgentStatus::Idle => tokens.success,
        AgentStatus::WaitingInput => tokens.warning,
        AgentStatus::Exited => tokens.text_muted,
    }
}

/// Tokens and cost of a node or role, or "sem dados" when the CLI reported none.
fn usage_label(u: Usage) -> String {
    if u.is_empty() {
        tr("sem dados").to_string()
    } else {
        u.to_string()
    }
}

fn ui_text<'a>(content: impl text::IntoFragment<'a>, tokens: ThemeTokens) -> text::Text<'a> {
    text(content).font(tokens.font_regular())
}

/// Entry in the "Outros temas" pick list.
#[derive(Debug, Clone, PartialEq)]
struct ThemeChoice {
    id: String,
    name: String,
}

impl std::fmt::Display for ThemeChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

fn theme_swatch_dot<'a>(
    color: orbit_core::HexColor,
    border: orbit_core::HexColor,
) -> Element<'a, Message> {
    container(Space::new(Length::Fixed(10.0), Length::Fixed(10.0)))
        .style(theme::theme_swatch_chip(
            theme::hex_to_color(color),
            theme::hex_to_color(border),
        ))
        .into()
}

fn status_dot<'a>(color: Color, size: f32) -> Element<'a, Message> {
    container(Space::new(Length::Fixed(size), Length::Fixed(size)))
        .style(theme::status_dot(color, size))
        .into()
}

fn apply_osc133_to_session(session: &mut Session, event: Osc133Event) {
    match event {
        Osc133Event::Text(chunk) => {
            session.append_output(&chunk);
        }
        Osc133Event::PromptStart => {
            if let Some(block) = session.active_block_mut() {
                if !block.output.is_empty() && !block.status.is_terminal() {
                    block.finish(None);
                }
            }
        }
        Osc133Event::CommandStart
        | Osc133Event::CommandLine(_)
        | Osc133Event::Progress { .. }
        | Osc133Event::Notify { .. } => {}
        Osc133Event::CommandExecuted { command } => {
            if let Some(cmd) = command {
                session.start_block(cmd);
            }
        }
        Osc133Event::CommandFinished {
            exit_code,
            duration_us,
        } => {
            session.finish_active_block_with_duration(exit_code, duration_us);
        }
        Osc133Event::CwdChanged(cwd) => {
            session.cwd = PathBuf::from(cwd);
        }
    }
}

/// Decide the initial cwd of a new tab/split. `None` means "use the workspace folder".
/// `live` (process cwd) only wins over the tracked OSC 7 cwd when provided; both must be
/// existing directories.
fn resolve_inherited_cwd(
    enabled: bool,
    tracked: Option<&Path>,
    live: Option<&Path>,
) -> Option<PathBuf> {
    if !enabled {
        return None;
    }
    live.into_iter()
        .chain(tracked)
        .find(|p| p.is_dir())
        .map(Path::to_path_buf)
}

const ACTIVITY_BAR_WIDTH: f32 = theme::dim::RAIL_WIDTH;
/// Intervalo da leitura do consumo de tokens das sessoes de agente.
const AGENT_USAGE_INTERVAL: StdDuration = StdDuration::from_secs(5);
/// Releitura do transcript enquanto o grafo da execucao esta aberto.
const AGENT_RUN_INTERVAL: StdDuration = StdDuration::from_secs(1);
/// Leitura do transcript para o painel do fluxo; também atualiza o tempo dos passos rodando.
const AGENT_FLOW_INTERVAL: StdDuration = StdDuration::from_millis(750);
/// Largura dos cartoes de aviso de agente no canto do painel.
const NOTICE_CARD_WIDTH: f32 = 380.0;
/// Largura do painel do fluxo ao vivo (sem a linha divisória).
const AGENT_FLOW_WIDTH: f32 = 420.0;
/// Passos mostrados no grafo da execucao (os pedidos mais recentes que cabem).
const AGENT_RUN_MAX_TURNS: usize = 40;
const STATUS_BAR_HEIGHT: f32 = theme::dim::STATUS_HEIGHT;
const SIDEBAR_PREFERRED_WIDTH: f32 = 244.0;
const SIDEBAR_MIN_WIDTH: f32 = 196.0;
const EXPLORER_PREFERRED_WIDTH: f32 = 236.0;
const EXPLORER_MIN_WIDTH: f32 = 186.0;
const NOTES_PREFERRED_WIDTH: f32 = 360.0;
const NOTES_MIN_WIDTH: f32 = 260.0;
const BROWSER_PREFERRED_WIDTH: f32 = 320.0;
const BROWSER_MIN_WIDTH: f32 = 250.0;
const MAIN_PANE_MIN_WIDTH: f32 = 560.0;
const MAIN_PANE_MIN_WIDTH_CROWDED: f32 = 520.0;

#[derive(Debug, Clone, Copy, PartialEq)]
struct PanelWidths {
    sidebar: f32,
    explorer: f32,
    notes: f32,
    browser: f32,
    main_pane: f32,
}

#[cfg_attr(not(test), allow(dead_code))]
fn compute_panel_widths(
    window_width: f32,
    explorer_open: bool,
    notes_open: bool,
    browser_open: bool,
) -> PanelWidths {
    compute_panel_widths_with_sidebar(window_width, true, explorer_open, notes_open, browser_open)
}

fn compute_panel_widths_with_sidebar(
    window_width: f32,
    sidebar_open: bool,
    explorer_open: bool,
    notes_open: bool,
    browser_open: bool,
) -> PanelWidths {
    let aux_count =
        usize::from(explorer_open) + usize::from(notes_open) + usize::from(browser_open);
    let dividers = (usize::from(sidebar_open) + aux_count) as f32;
    let min_main = if aux_count >= 3 {
        MAIN_PANE_MIN_WIDTH_CROWDED
    } else {
        MAIN_PANE_MIN_WIDTH
    };

    let sb_pref = if sidebar_open {
        SIDEBAR_PREFERRED_WIDTH
    } else {
        0.0
    };
    let sb_min = if sidebar_open { SIDEBAR_MIN_WIDTH } else { 0.0 };
    let ex_pref = if explorer_open {
        EXPLORER_PREFERRED_WIDTH
    } else {
        0.0
    };
    let ex_min = if explorer_open {
        EXPLORER_MIN_WIDTH
    } else {
        0.0
    };
    let nt_pref = if notes_open {
        NOTES_PREFERRED_WIDTH
    } else {
        0.0
    };
    let nt_min = if notes_open { NOTES_MIN_WIDTH } else { 0.0 };
    let br_pref = if browser_open {
        BROWSER_PREFERRED_WIDTH
    } else {
        0.0
    };
    let br_min = if browser_open { BROWSER_MIN_WIDTH } else { 0.0 };

    let preferred_sum = sb_pref + ex_pref + nt_pref + br_pref;
    let available_for_panels = window_width - dividers - min_main;

    let (sidebar, explorer, notes, browser) = if preferred_sum <= available_for_panels {
        (sb_pref, ex_pref, nt_pref, br_pref)
    } else {
        let deficit = preferred_sum - available_for_panels;
        let shrink_cap =
            (sb_pref - sb_min) + (ex_pref - ex_min) + (nt_pref - nt_min) + (br_pref - br_min);
        let ratio = if shrink_cap > 0.0 {
            (deficit / shrink_cap).clamp(0.0, 1.0)
        } else {
            1.0
        };

        let shrink = |pref: f32, min: f32| -> f32 {
            if pref <= 0.0 {
                0.0
            } else {
                (pref - (pref - min) * ratio).floor().clamp(min, pref)
            }
        };

        (
            shrink(sb_pref, sb_min),
            shrink(ex_pref, ex_min),
            shrink(nt_pref, nt_min),
            shrink(br_pref, br_min),
        )
    };

    let main_pane = (window_width - dividers - sidebar - explorer - notes - browser).max(0.0);

    PanelWidths {
        sidebar,
        explorer,
        notes,
        browser,
        main_pane,
    }
}

/// Detect the active Git branch (or short detached commit hash) by reading `.git/HEAD`
/// from `start_dir` or its ancestors, supporting standard repos and worktrees.
/// Estado da linha de contexto da paleta e se ele pede atenção (agente esperando entrada).
fn palette_context_state(running: usize, waiting: usize, unsaved: usize) -> (String, bool) {
    let plural = |n: usize, one: &str, many: &str| {
        if n == 1 {
            format!("1 {}", tr(one))
        } else {
            format!("{n} {}", tr(many))
        }
    };
    let mut parts = Vec::new();
    if waiting > 0 {
        parts.push(plural(waiting, "agente aguardando", "agentes aguardando"));
    }
    if running > 0 {
        parts.push(plural(running, "agente rodando", "agentes rodando"));
    }
    if unsaved > 0 {
        parts.push(plural(unsaved, "arquivo não salvo", "arquivos não salvos"));
    }
    if parts.is_empty() {
        return (tr("Tudo salvo, sem agentes ativos").to_string(), false);
    }
    (parts.join(" · "), waiting > 0)
}

fn detect_git_branch_in_dir(start_dir: &std::path::Path) -> Option<String> {
    let mut current = Some(start_dir);
    while let Some(dir) = current {
        let dot_git = dir.join(".git");
        let head_path = if dot_git.is_dir() {
            Some(dot_git.join("HEAD"))
        } else if dot_git.is_file() {
            std::fs::read_to_string(&dot_git).ok().and_then(|raw| {
                let first_line = raw.lines().next()?.trim();
                let gitdir = first_line.strip_prefix("gitdir:")?.trim();
                let resolved = PathBuf::from(gitdir);
                let full = if resolved.is_absolute() {
                    resolved
                } else {
                    dir.join(resolved)
                };
                Some(full.join("HEAD"))
            })
        } else {
            None
        };

        if let Some(head_file) = head_path {
            if let Ok(content) = std::fs::read_to_string(head_file) {
                return parse_git_head_content(&content);
            }
            return None;
        }
        current = dir.parent();
    }
    None
}

fn parse_git_head_content(raw: &str) -> Option<String> {
    let line = raw.lines().next()?.trim();
    if line.is_empty() {
        return None;
    }
    if let Some(branch) = line.strip_prefix("ref: refs/heads/") {
        let branch = branch.trim();
        return (!branch.is_empty()).then(|| branch.to_string());
    }
    if let Some(ref_rest) = line.strip_prefix("ref: ") {
        let trimmed = ref_rest.trim();
        let short = trimmed.rsplit('/').next().unwrap_or(trimmed);
        return (!short.is_empty()).then(|| short.to_string());
    }
    if line.len() >= 7 && line.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(line[..7].to_string());
    }
    None
}

fn compact_status_text(raw: &str, compact: bool) -> String {
    if !compact {
        return raw.to_string();
    }
    if let Some((head, _)) = raw.split_once(" (") {
        let trimmed = head.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    raw.to_string()
}

fn adaptive_title_chars(main_pane_width: f32) -> usize {
    ((main_pane_width - 360.0) / 8.0).clamp(18.0, 64.0) as usize
}

fn adaptive_cwd_chars(main_pane_width: f32) -> usize {
    ((main_pane_width - 360.0) / 7.0).clamp(20.0, 68.0) as usize
}

/// Splits a workspace-relative path into breadcrumb segments. When the joined path would
/// exceed `max_chars`, leading directories collapse into a single "…" segment; the file
/// name is always kept (middle-truncated only if it alone is too long).
fn breadcrumb_segments(rel_path: &str, max_chars: usize) -> Vec<String> {
    let mut parts: Vec<String> = rel_path
        .split(['/', '\\'])
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect();
    if parts.is_empty() {
        return vec![rel_path.to_string()];
    }
    let width = |p: &[String]| -> usize {
        p.iter().map(|s| s.chars().count()).sum::<usize>() + 3 * p.len().saturating_sub(1)
    };
    let mut collapsed = false;
    while parts.len() > 1 && width(&parts) > max_chars {
        if collapsed {
            // remove the segment right after the ellipsis
            if parts.len() > 2 {
                parts.remove(1);
            } else {
                break;
            }
        } else {
            parts.remove(0);
            parts.insert(0, "\u{2026}".to_string());
            collapsed = true;
        }
    }
    if let Some(name) = parts.last_mut() {
        if name.chars().count() > max_chars.max(8) {
            *name = truncate_single_line(name, max_chars.max(8));
        }
    }
    parts
}

fn truncate_single_line(raw: &str, max_chars: usize) -> String {
    let single: String = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ; ");
    let count = single.chars().count();
    if count <= max_chars {
        single
    } else {
        let mut out: String = single.chars().take(max_chars.saturating_sub(3)).collect();
        out.push_str("...");
        out
    }
}

/// Compact Portuguese age label for the recents list ("agora", "5 min", "ontem", "3 dias").
fn relative_age_label(then: DateTime<Utc>) -> String {
    let secs = (Utc::now() - then).num_seconds().max(0);
    match secs {
        0..=90 => tr("agora").to_string(),
        91..=3_599 => format!("{} min", secs / 60),
        3_600..=86_399 => format!("{} h", secs / 3_600),
        86_400..=172_799 => tr("ontem").to_string(),
        _ => trf("{n} dias", &[("n", &(secs / 86_400))]),
    }
}

/// `~/…` form of a workspace path for the welcome screen's recents list.
fn display_workspace_path(cwd: &std::path::Path) -> String {
    let full = cwd.display().to_string();
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok();
    if let Some(home) = home {
        let home = home.trim_end_matches(['/', '\\']);
        if !home.is_empty() {
            if full == home {
                return "~".to_string();
            }
            if let Some(rest) = full.strip_prefix(home) {
                if rest.starts_with('/') || rest.starts_with('\\') {
                    return format!("~{}", rest.replace('\\', "/"));
                }
            }
        }
    }
    shorten_cwd(&full)
}

fn shorten_cwd(cwd: &str) -> String {
    let trimmed = cwd.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return cwd.trim().to_string();
    }
    let parts: Vec<&str> = trimmed
        .split(['/', '\\'])
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() <= 2 {
        trimmed.to_string()
    } else {
        format!(".../{}/{}", parts[parts.len() - 2], parts[parts.len() - 1])
    }
}

fn format_window_title(workspace: Option<&str>, session: Option<&str>) -> String {
    let ws = workspace.map(str::trim).filter(|s| !s.is_empty());
    let sess = session.map(str::trim).filter(|s| !s.is_empty());
    match (ws, sess) {
        (Some(w), Some(s)) => format!("Orbit — {w} · {s}"),
        (Some(w), None) => format!("Orbit — {w}"),
        (None, Some(s)) => format!("Orbit — {s}"),
        (None, None) => "Orbit".to_string(),
    }
}

/// Um clique no Orbit (fora da pagina embutida, que recebe os proprios cliques) devolve o
/// teclado ao Orbit; sem isso o foco ficaria preso no WebView.
fn listen_browser_focus_events(
    event: Event,
    _status: event::Status,
    _window: window::Id,
) -> Option<Message> {
    match event {
        Event::Mouse(iced::mouse::Event::ButtonPressed(_)) => Some(Message::BrowserFocusOrbit),
        _ => None,
    }
}

fn pty_wakeup_stream() -> impl Stream<Item = Message> {
    iced::stream::channel(32, |mut output| async move {
        let (tx, mut rx) = mpsc::unbounded::<()>();
        let _ = output.send(Message::PtyWakeupReady(tx)).await;
        while rx.next().await.is_some() {
            while rx.try_recv().is_ok() {}
            let _ = output.send(Message::PollPty).await;
        }
    })
}

/// Split `title` around the first case-insensitive occurrence of `query`.
fn split_match(title: &str, query: &str) -> (String, String, String) {
    if query.is_empty() {
        return (title.to_string(), String::new(), String::new());
    }
    let lower = title.to_lowercase();
    let q = query.to_lowercase();
    // Only highlight when lowercase mapping preserved byte offsets.
    if lower.len() == title.len() {
        if let Some(i) = lower.find(&q) {
            let end = i + q.len();
            if title.is_char_boundary(i) && title.is_char_boundary(end) {
                return (
                    title[..i].to_string(),
                    title[i..end].to_string(),
                    title[end..].to_string(),
                );
            }
        }
    }
    (title.to_string(), String::new(), String::new())
}

/// Ícone próprio de um comando da paleta, quando o da categoria diria pouco.
fn command_icon(command: &Command) -> Option<Icon> {
    Some(match command {
        Command::NewTab => Icon::Plus,
        Command::ReopenClosed => Icon::Refresh,
        Command::ClosePane => Icon::Close,
        Command::NextTab | Command::FocusNextPane => Icon::ChevronRight,
        Command::PrevTab => Icon::ChevronLeft,
        Command::MoveTabToWindow | Command::ShareTabByLink => Icon::ExternalLink,
        Command::StopSharingTab => Icon::Close,
        Command::LaunchAgent(kind) => icons::agent_icon(*kind),
        Command::AgentVoice | Command::AgentDictateAgy | Command::MicrophoneSettings => Icon::Mic,
        Command::ShowAgentRun | Command::ToggleAgentFlow => Icon::GitFork,
        Command::ToggleAgentInbox => Icon::Bell,
        Command::RescanAgents => Icon::Refresh,
        Command::ClearTerminal => Icon::Clear,
        Command::SendInterrupt => Icon::Interrupt,
        Command::CopyBlockCmd
        | Command::CopyBlockOutput
        | Command::CopyBlockMarkdown
        | Command::CopyBlockMarkdownRaw => Icon::Copy,
        Command::RerunBlock => Icon::Refresh,
        Command::ExplainBlockError | Command::AiGenerateShell => Icon::Zap,
        Command::FilterBlockOutput
        | Command::FindInFile
        | Command::HistorySearch
        | Command::GlobalSearch => Icon::Search,
        Command::SaveFile | Command::SaveScrollback => Icon::Save,
        Command::OpenFileDialog => Icon::FolderOpen,
        Command::NewWorkspace => Icon::FolderPlus,
        Command::CreateNote => Icon::FilePlus,
        Command::ThemeFromImage => Icon::Image,
        Command::SelectTheme(_) => Icon::Image,
        Command::CheckForUpdates => Icon::Export,
        Command::ToggleBrowser => Icon::Globe,
        Command::ToggleGit | Command::ToggleGitBlame => Icon::GitBranch,
        Command::OpenGitArea => Icon::GitCommit,
        Command::ToggleExplorer => Icon::FolderTree,
        _ => return None,
    })
}

/// Atalho como teclas: "Ctrl+Shift+T" vira três tampinhas.
fn shortcut_keys<'a>(shortcut: &str, tokens: ThemeTokens) -> Element<'a, Message> {
    let mut keys = row![].spacing(3).align_y(Alignment::Center);
    for key in shortcut.split('+').map(str::trim).filter(|k| !k.is_empty()) {
        keys = keys.push(
            container(
                text(key.to_string())
                    .size(theme::type_scale::LABEL)
                    .font(tokens.font_medium())
                    .color(tokens.text_secondary),
            )
            .padding([1, 6])
            .style(theme::shortcut_badge),
        );
    }
    keys.into()
}

fn palette_icon(category: &str) -> Icon {
    match category {
        "Agents" => Icon::Agent,
        "Files" => Icon::File,
        "Settings" | "Themes" => Icon::Settings,
        "Terminal" => Icon::Terminal,
        "Tabs" => Icon::Plus,
        "Splits" | "Layout" => Icon::Sidebar,
        "Browser" => Icon::Globe,
        "Links" => Icon::Link,
        "Notes" => Icon::FileText,
        "Git" => Icon::GitBranch,
        "Docker" => Icon::Container,
        "Editor" => Icon::Edit,
        "Blocks" => Icon::Blocks,
        "Workspace" => Icon::Folder,
        "Tasks" | "SSH" => Icon::Terminal,
        "Snippets" => Icon::Zap,
        _ => Icon::Command,
    }
}

/// Tela do fluxo de uma aba do Claude: a lista de pedidos, o grafo ou a linha do tempo do
/// pedido escolhido e o detalhe do passo.
#[derive(Debug)]
pub struct AgentRunPanel {
    sid: SessionId,
    /// `None` enquanto uma leitura roda numa thread.
    reader: Option<ClaudeTraceReader>,
    /// O transcript da conversa já foi encontrado.
    found: bool,
    /// Pedidos mais recentes, do mais antigo ao mais novo, e quantos ficaram de fora.
    turns: Vec<TraceTurn>,
    hidden_turns: usize,
    /// Pedido escolhido; `None` segue o mais recente.
    turn: Option<usize>,
    filter: trace_flow::RunFilter,
    mode: trace_flow::FlowMode,
    selected: Option<String>,
    /// Grupos de ferramentas abertos.
    expanded: Vec<String>,
}

/// Fluxo ao vivo de uma aba do Claude: o pedido mais recente, em grafo.
pub struct AgentFlowPanel {
    sid: SessionId,
    /// `None` enquanto uma leitura roda numa thread.
    reader: Option<ClaudeTraceReader>,
    /// O transcript da conversa já foi encontrado.
    found: bool,
    turn: Vec<TraceStep>,
    /// Passo com o detalhe aberto.
    selected: Option<String>,
    expanded: Vec<String>,
}

impl AgentFlowPanel {
    fn new(sid: SessionId) -> Self {
        Self {
            sid,
            reader: Some(ClaudeTraceReader::default()),
            found: false,
            turn: Vec::new(),
            selected: None,
            expanded: Vec::new(),
        }
    }

    fn loaded(&mut self, reader: ClaudeTraceReader, found: bool) {
        self.found |= found;
        let turn = reader
            .turns()
            .last()
            .map(|t| t.steps.clone())
            .unwrap_or_default();
        if self.turn.first().map(|s| &s.id) != turn.first().map(|s| &s.id) {
            // Pedido novo: começa com tudo agrupado e nada aberto.
            self.selected = None;
            self.expanded.clear();
        }
        self.turn = turn;
        self.reader = Some(reader);
    }
}

impl AgentRunPanel {
    fn new(sid: SessionId) -> Self {
        Self {
            sid,
            reader: Some(ClaudeTraceReader::default()),
            found: false,
            turns: Vec::new(),
            hidden_turns: 0,
            turn: None,
            filter: trace_flow::RunFilter::All,
            mode: trace_flow::FlowMode::Graph,
            selected: None,
            expanded: Vec::new(),
        }
    }

    fn loaded(&mut self, reader: ClaudeTraceReader, found: bool) {
        self.found |= found;
        let all = reader.turns();
        let keep = all.len().min(AGENT_RUN_MAX_TURNS);
        let first_kept = all.len() - keep;
        // Mantém o pedido escolhido pelo id do primeiro passo, se a lista andou.
        let chosen = self
            .turn
            .and_then(|i| self.turns.get(i))
            .and_then(|t| t.steps.first())
            .map(|s| s.id.clone());
        self.turns = all[first_kept..].to_vec();
        self.hidden_turns = first_kept;
        self.turn = chosen.and_then(|id| {
            self.turns
                .iter()
                .position(|t| t.steps.first().is_some_and(|s| s.id == id))
        });
        self.reader = Some(reader);
    }

    /// Índice do pedido mostrado.
    fn current(&self) -> Option<usize> {
        self.turn.or_else(|| self.turns.len().checked_sub(1))
    }
}

/// Abre um grupo de ferramentas, ou junta de novo se já estava aberto.
fn toggle_group(expanded: &mut Vec<String>, id: String) {
    match expanded.iter().position(|g| *g == id) {
        Some(i) => {
            expanded.remove(i);
        }
        None => expanded.push(id),
    }
}

/// Leitor de consumo de tokens de uma aba de agente, conforme a CLI.
#[derive(Debug, Clone)]
pub enum UsageReader {
    Claude(ClaudeUsageReader),
    Codex(CodexUsageReader),
}

struct UsageJob {
    sid: SessionId,
    reader: UsageReader,
    cwd: PathBuf,
    launched_at: DateTime<Utc>,
}

/// Aviso de `config.toml` depois de reler o arquivo. Rejeitado mostra o erro e guarda o texto
/// em `shown`; válido de novo tira esse aviso, mas só se ele ainda é o que está na tela. Compara
/// pelo texto guardado, então funciona em qualquer idioma.
fn config_reload_notice(
    outcome: &orbit_core::config_reload::ReloadOutcome,
    notice: &mut Option<String>,
    shown: &mut Option<String>,
) {
    if let orbit_core::config_reload::ReloadOutcome::Rejected(err) = outcome {
        let text = err.to_string();
        *shown = Some(text.clone());
        *notice = Some(text);
    } else if let Some(text) = shown.take() {
        if notice.as_deref() == Some(text.as_str()) {
            *notice = None;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_config_error_notice_goes_away_once_the_file_is_valid_again() {
        use super::config_reload_notice;
        use orbit_core::config_reload::{evaluate_reload, ReloadOutcome};
        use orbit_core::AppConfig;
        let current = AppConfig::default();
        let broken = evaluate_reload("theme = [", &current);
        assert!(matches!(broken, ReloadOutcome::Rejected(_)));
        let valid = evaluate_reload("", &current);
        assert!(!matches!(valid, ReloadOutcome::Rejected(_)));

        let (mut notice, mut shown) = (None, None);
        config_reload_notice(&broken, &mut notice, &mut shown);
        assert!(notice.is_some(), "o erro aparece");
        config_reload_notice(&valid, &mut notice, &mut shown);
        assert_eq!(notice, None, "corrigido, o aviso some");

        config_reload_notice(&broken, &mut notice, &mut shown);
        notice = Some("Link copiado".into());
        config_reload_notice(&valid, &mut notice, &mut shown);
        assert_eq!(notice.as_deref(), Some("Link copiado"), "outro aviso fica");
        assert_eq!(shown, None);
    }

    #[test]
    fn quick_select_keys_map_to_labels_backspace_and_escape() {
        use super::{quick_select_key_message, Key, Message, Named};
        use iced::keyboard::Modifiers;
        let ch = |s: &str| Key::Character(s.into());
        assert!(matches!(
            quick_select_key_message(&ch("a"), Modifiers::empty()),
            Some(Message::QuickSelectKey('a', false))
        ));
        assert!(matches!(
            quick_select_key_message(&ch("A"), Modifiers::SHIFT),
            Some(Message::QuickSelectKey('a', true))
        ));
        assert!(quick_select_key_message(&ch("a"), Modifiers::CTRL).is_none());
        assert!(quick_select_key_message(&ch("1"), Modifiers::empty()).is_none());
        assert!(matches!(
            quick_select_key_message(&Key::Named(Named::Escape), Modifiers::empty()),
            Some(Message::QuickSelectClose)
        ));
        assert!(matches!(
            quick_select_key_message(&Key::Named(Named::Backspace), Modifiers::empty()),
            Some(Message::QuickSelectBackspace)
        ));
    }

    #[test]
    fn thousands_use_dots() {
        assert_eq!(super::format_thousands(7), "7");
        assert_eq!(super::format_thousands(1000), "1.000");
        assert_eq!(super::format_thousands(1234567), "1.234.567");
    }

    #[test]
    fn settings_search_entries_and_cursor_styles_have_english_text() {
        for entry in super::SETTINGS_INDEX {
            assert!(crate::i18n::has_english(entry.label), "{}", entry.label);
            assert!(
                crate::i18n::has_english(entry.description),
                "{}",
                entry.description
            );
        }
        for style in orbit_core::TerminalCursorStyle::ALL {
            assert!(crate::i18n::has_english(style.label()), "{}", style.label());
        }
    }

    #[test]
    fn peek_only_previews_web_links() {
        assert!(super::peek_supports_url("https://exemplo.com/a"));
        assert!(super::peek_supports_url(" HTTP://exemplo.com"));
        assert!(!super::peek_supports_url("mailto:a@b.c"));
        assert!(!super::peek_supports_url("vscode://file/x"));
    }

    #[test]
    fn scrollback_file_name_uses_tab_title() {
        assert_eq!(
            super::suggested_scrollback_file_name("my shell"),
            "my_shell-scrollback.txt"
        );
        assert_eq!(
            super::suggested_scrollback_file_name("///"),
            "terminal-scrollback.txt"
        );
    }

    #[test]
    fn project_task_opens_new_shell_tab_unless_active_is_live_shell() {
        use super::{needs_new_shell_tab, SessionKind};
        assert!(!needs_new_shell_tab(Some(SessionKind::Shell), true));
        assert!(needs_new_shell_tab(Some(SessionKind::Shell), false));
        assert!(needs_new_shell_tab(None, false));
        assert!(needs_new_shell_tab(Some(SessionKind::Agent), true));
    }

    #[test]
    fn focus_mode_toggle_saves_hides_and_restores_sidebar_and_inspector() {
        use super::FocusModeState;
        for (sidebar0, inspector0) in [(true, true), (true, false), (false, true), (false, false)] {
            let mut state = FocusModeState::default();
            let (mut sidebar, mut inspector) = (sidebar0, inspector0);
            assert!(!state.is_on());

            state.toggle(&mut sidebar, &mut inspector);
            assert!(state.is_on());
            assert!(!sidebar && !inspector, "ligar esconde os dois");

            // Mexer na visibilidade com o modo ligado nao vaza para a saida.
            sidebar = true;
            inspector = true;

            state.toggle(&mut sidebar, &mut inspector);
            assert!(!state.is_on());
            assert_eq!(
                (sidebar, inspector),
                (sidebar0, inspector0),
                "desligar restaura o estado anterior"
            );

            // Alternar de novo volta ao mesmo ciclo.
            state.toggle(&mut sidebar, &mut inspector);
            state.toggle(&mut sidebar, &mut inspector);
            assert_eq!((sidebar, inspector), (sidebar0, inspector0));
        }
    }

    #[test]
    fn hover_focus_only_when_enabled_without_overlay() {
        use super::hover_focus_allowed;
        // Ligado, janela em foco, sem overlay, outro painel: move o foco.
        assert!(hover_focus_allowed(true, true, false, false));
        // Desligado por padrao: hover nunca rouba o foco.
        assert!(!hover_focus_allowed(false, true, false, false));
        // Janela sem foco: voltar com o mouse nao troca o painel.
        assert!(!hover_focus_allowed(true, false, false, false));
        // Overlay capturando o teclado (paleta, configuracoes...): nao mexe.
        assert!(!hover_focus_allowed(true, true, true, false));
        // Ja e o painel focado: nada a fazer (sem persistir a toa).
        assert!(!hover_focus_allowed(true, true, false, true));
    }

    #[test]
    fn focus_zoom_scales_font_and_cell_metrics_up_to_the_cap() {
        use super::{focus_zoom_appearance, TerminalAppearance, MAX_FONT_SIZE};
        let base = TerminalAppearance::default();
        let zoomed = focus_zoom_appearance(base);
        assert!(zoomed.font_size > base.font_size);
        assert!(zoomed.cell_width > base.cell_width);
        assert!(zoomed.cell_height > base.cell_height);
        // O resto da aparencia nao muda (sem vazar para os outros paineis).
        assert_eq!(zoomed.tokens, base.tokens);
        assert_eq!(zoomed.font_family, base.font_family);

        let mut maxed = base;
        maxed.font_size = MAX_FONT_SIZE;
        assert_eq!(focus_zoom_appearance(maxed).font_size, MAX_FONT_SIZE);
    }

    #[test]
    fn broadcast_targets_only_origin_when_off_or_other_tab() {
        use super::broadcast_targets;
        let tab = uuid::Uuid::new_v4();
        let other_tab = uuid::Uuid::new_v4();
        let origin = uuid::Uuid::new_v4();
        let panes = [origin, uuid::Uuid::new_v4(), uuid::Uuid::new_v4()];

        // Desligado: so a origem.
        assert_eq!(
            broadcast_targets(None, Some(tab), origin, &panes, |_| true, |_| false),
            vec![origin]
        );
        // Ligado em outra aba: trocar de aba nao transmite nela.
        assert_eq!(
            broadcast_targets(
                Some(other_tab),
                Some(tab),
                origin,
                &panes,
                |_| true,
                |_| false
            ),
            vec![origin]
        );
        // Origem fora dos paineis da aba ativa (ex.: aba de arquivo): so ela.
        assert_eq!(
            broadcast_targets(Some(tab), Some(tab), origin, &[], |_| true, |_| false),
            vec![origin]
        );
    }

    #[test]
    fn broadcast_targets_all_live_panes_without_duplicates() {
        use super::broadcast_targets;
        let tab = uuid::Uuid::new_v4();
        let origin = uuid::Uuid::new_v4();
        let second = uuid::Uuid::new_v4();
        let dead = uuid::Uuid::new_v4();
        // Origem repetida na lista nao duplica; painel sem PTY fica fora.
        let panes = [origin, second, dead, origin];

        let targets = broadcast_targets(
            Some(tab),
            Some(tab),
            origin,
            &panes,
            |sid| sid != dead,
            |_| false,
        );
        assert_eq!(targets, vec![origin, second]);
    }

    #[test]
    fn broadcast_targets_exclude_agent_panes() {
        use super::broadcast_targets;
        let tab = uuid::Uuid::new_v4();
        let origin = uuid::Uuid::new_v4();
        let shell = uuid::Uuid::new_v4();
        let agent = uuid::Uuid::new_v4();
        let panes = [origin, agent, shell];

        // Painel de agente com PTY vivo nao recebe a transmissao.
        let targets = broadcast_targets(
            Some(tab),
            Some(tab),
            origin,
            &panes,
            |_| true,
            |sid| sid == agent,
        );
        assert_eq!(targets, vec![origin, shell]);

        // Origem sendo o painel de agente: nao transmite para os shells,
        // so o proprio agente recebe o que foi digitado nele.
        let targets = broadcast_targets(
            Some(tab),
            Some(tab),
            agent,
            &panes,
            |_| true,
            |sid| sid == agent,
        );
        assert_eq!(targets, vec![agent]);
    }

    use super::breadcrumb_segments;

    #[test]
    fn breadcrumb_keeps_all_segments_when_it_fits() {
        assert_eq!(
            breadcrumb_segments("src/ui/app.rs", 60),
            vec!["src", "ui", "app.rs"]
        );
        assert_eq!(breadcrumb_segments("main.rs", 10), vec!["main.rs"]);
    }

    #[test]
    fn breadcrumb_collapses_leading_dirs_but_keeps_file_name() {
        let out = breadcrumb_segments("crates/orbit-ui/src/widgets/panel.rs", 22);
        assert_eq!(out.first().map(String::as_str), Some("\u{2026}"));
        assert_eq!(out.last().map(String::as_str), Some("panel.rs"));
        assert!(out.len() < 5);
    }
    use super::*;

    #[test]
    fn undo_press_is_plain_ctrl_z() {
        let z = Key::Character("z".into());
        let ctrl = keyboard::Modifiers::CTRL;
        assert!(is_undo_press(&z, ctrl));
        assert!(is_undo_press(&Key::Character("Z".into()), ctrl));
        assert!(!is_undo_press(&z, ctrl | keyboard::Modifiers::SHIFT));
        assert!(!is_undo_press(&z, ctrl | keyboard::Modifiers::ALT));
        assert!(!is_undo_press(&z, keyboard::Modifiers::default()));
        assert!(!is_undo_press(&Key::Character("y".into()), ctrl));
    }

    #[test]
    fn formats_dynamic_window_title_for_all_states() {
        assert_eq!(
            format_window_title(Some("orbit"), Some("Shell 1")),
            "Orbit — orbit · Shell 1"
        );
        assert_eq!(format_window_title(Some("orbit"), None), "Orbit — orbit");
        assert_eq!(format_window_title(None, Some("claude")), "Orbit — claude");
        assert_eq!(format_window_title(None, None), "Orbit");
        assert_eq!(format_window_title(Some("  "), Some("")), "Orbit");
    }

    #[test]
    fn formats_shortened_cwd_and_single_line_truncation_cleanly() {
        assert_eq!(
            shorten_cwd("/home/node/workspace/orbit"),
            ".../workspace/orbit"
        );
        assert_eq!(shorten_cwd("/home/orbit/"), "/home/orbit");
        assert_eq!(
            shorten_cwd(r"C:\Users\dev\projects\orbit"),
            ".../projects/orbit"
        );
        assert_eq!(shorten_cwd("/"), "/");

        assert_eq!(
            truncate_single_line("  echo hi \n  cargo test  ", 40),
            "echo hi ; cargo test"
        );
        assert_eq!(truncate_single_line("abcdefghij", 7), "abcd...");
    }

    #[test]
    fn applies_osc133_lifecycle_events_and_cwd_updates_to_session() {
        let mut ws = Workspace::new("Orbit", PathBuf::from("/tmp"));
        let sid = ws.add_session("Shell 1", SessionKind::Shell);
        let session = ws.session_mut(sid).expect("session exists");

        apply_osc133_to_session(
            session,
            Osc133Event::CommandExecuted {
                command: Some("cargo test".to_string()),
            },
        );
        apply_osc133_to_session(session, Osc133Event::Text("all green\n".to_string()));
        apply_osc133_to_session(
            session,
            Osc133Event::CommandFinished {
                exit_code: Some(0),
                duration_us: Some(37),
            },
        );
        apply_osc133_to_session(
            session,
            Osc133Event::CwdChanged("/home/dev/orbit".to_string()),
        );

        assert_eq!(session.blocks.len(), 1);
        assert_eq!(session.blocks[0].command, "cargo test");
        assert_eq!(session.blocks[0].output, "all green\n");
        assert_eq!(session.blocks[0].status, orbit_core::BlockStatus::Succeeded);
        assert_eq!(session.blocks[0].duration_us, Some(37));
        assert_eq!(session.cwd, PathBuf::from("/home/dev/orbit"));
    }

    #[test]
    fn inherited_cwd_follows_active_session_and_options() {
        let base = std::env::temp_dir().join(format!("orbit-inherit-{}", std::process::id()));
        let deep = base.join("deep");
        std::fs::create_dir_all(&deep).unwrap();
        // (a) enabled: the session cwd (not the workspace root) is used
        assert_eq!(
            resolve_inherited_cwd(true, Some(&deep), None),
            Some(deep.clone())
        );
        // live process cwd wins over the tracked one
        assert_eq!(
            resolve_inherited_cwd(true, Some(&deep), Some(&base)),
            Some(base.clone())
        );
        // (b) disabled: falls back to the workspace (None)
        assert_eq!(resolve_inherited_cwd(false, Some(&deep), None), None);
        // (c) no active session
        assert_eq!(resolve_inherited_cwd(true, None, None), None);
        // vanished directory -> workspace fallback
        assert_eq!(
            resolve_inherited_cwd(true, Some(&base.join("gone")), None),
            None
        );
        // CwdChanged changes what the next tab inherits
        let mut session = Session::new(
            WorkspaceId::default(),
            "t",
            SessionKind::Shell,
            base.clone(),
        );
        apply_osc133_to_session(
            &mut session,
            Osc133Event::CwdChanged(deep.display().to_string()),
        );
        assert_eq!(
            resolve_inherited_cwd(true, Some(&session.cwd), None),
            Some(deep.clone())
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn computes_responsive_panel_widths_at_1280x800() {
        // Explorer + Editor/Terminal + Notes open simultaneously
        let both = compute_panel_widths(1280.0, true, true, false);
        assert!(
            both.main_pane >= MAIN_PANE_MIN_WIDTH,
            "expected main_pane >= 560, got {}",
            both.main_pane
        );
        assert!((SIDEBAR_MIN_WIDTH..=SIDEBAR_PREFERRED_WIDTH).contains(&both.sidebar));
        assert!((EXPLORER_MIN_WIDTH..=EXPLORER_PREFERRED_WIDTH).contains(&both.explorer));
        assert!((NOTES_MIN_WIDTH..=NOTES_PREFERRED_WIDTH).contains(&both.notes));
        assert_eq!(both.browser, 0.0);

        // Only Notes open
        let only_notes = compute_panel_widths(1280.0, false, true, false);
        assert_eq!(only_notes.sidebar, SIDEBAR_PREFERRED_WIDTH);
        assert_eq!(only_notes.explorer, 0.0);
        assert_eq!(only_notes.notes, NOTES_PREFERRED_WIDTH);
        assert_eq!(only_notes.browser, 0.0);
        assert!(only_notes.main_pane >= MAIN_PANE_MIN_WIDTH);

        // Only Explorer open
        let only_explorer = compute_panel_widths(1280.0, true, false, false);
        assert_eq!(only_explorer.sidebar, SIDEBAR_PREFERRED_WIDTH);
        assert_eq!(only_explorer.explorer, EXPLORER_PREFERRED_WIDTH);
        assert_eq!(only_explorer.notes, 0.0);
        assert!(only_explorer.main_pane >= MAIN_PANE_MIN_WIDTH);

        // Nothing open (sidebar + main only)
        let minimal = compute_panel_widths(1280.0, false, false, false);
        assert_eq!(minimal.sidebar, SIDEBAR_PREFERRED_WIDTH);
        assert_eq!(minimal.explorer, 0.0);
        assert_eq!(minimal.notes, 0.0);
        assert_eq!(minimal.browser, 0.0);
        assert_eq!(minimal.main_pane, 1280.0 - 1.0 - SIDEBAR_PREFERRED_WIDTH);
    }

    #[test]
    fn computes_responsive_panel_widths_at_1024x768_and_1920x1080() {
        // 1024x768 with only Notes shrinks proportionally to preserve >= 560px main pane
        let narrow_notes = compute_panel_widths(1024.0, false, true, false);
        assert!(narrow_notes.main_pane >= MAIN_PANE_MIN_WIDTH);
        assert!((SIDEBAR_MIN_WIDTH..=SIDEBAR_PREFERRED_WIDTH).contains(&narrow_notes.sidebar));
        assert!((NOTES_MIN_WIDTH..=NOTES_PREFERRED_WIDTH).contains(&narrow_notes.notes));

        // 1024x768 with Explorer + Notes clamps panels to their minimums without going below
        let narrow_both = compute_panel_widths(1024.0, true, true, false);
        assert_eq!(narrow_both.sidebar, SIDEBAR_MIN_WIDTH);
        assert_eq!(narrow_both.explorer, EXPLORER_MIN_WIDTH);
        assert_eq!(narrow_both.notes, NOTES_MIN_WIDTH);
        assert!(narrow_both.main_pane > 0.0);

        // 1920x1080 keeps all panels at preferred width even with all 3 auxiliary panels open
        let wide_all = compute_panel_widths(1920.0, true, true, true);
        assert_eq!(wide_all.sidebar, SIDEBAR_PREFERRED_WIDTH);
        assert_eq!(wide_all.explorer, EXPLORER_PREFERRED_WIDTH);
        assert_eq!(wide_all.notes, NOTES_PREFERRED_WIDTH);
        assert_eq!(wide_all.browser, BROWSER_PREFERRED_WIDTH);
        assert!(wide_all.main_pane >= MAIN_PANE_MIN_WIDTH_CROWDED);
    }

    #[test]
    fn compacts_status_label_and_scales_adaptive_truncation() {
        assert_eq!(
            compact_status_text("Connected (/bin/bash)", false),
            "Connected (/bin/bash)"
        );
        assert_eq!(
            compact_status_text("Connected (/bin/bash)", true),
            "Connected"
        );
        assert_eq!(compact_status_text("Pronto", true), "Pronto");

        assert!(adaptive_title_chars(560.0) < adaptive_title_chars(960.0));
        assert!(adaptive_cwd_chars(560.0) < adaptive_cwd_chars(960.0));
    }

    #[test]
    fn tab_state_dot_follows_agent_and_dirty_state() {
        assert_eq!(tab_state_dot(false, None), None);
        assert_eq!(tab_state_dot(true, None), Some(TabDot::Attention));
        assert_eq!(
            tab_state_dot(false, Some(AgentStatus::Running)),
            Some(TabDot::Running)
        );
        assert_eq!(
            tab_state_dot(false, Some(AgentStatus::WaitingInput)),
            Some(TabDot::Attention)
        );
        assert_eq!(tab_state_dot(false, Some(AgentStatus::Idle)), None);
        assert_eq!(tab_state_dot(false, Some(AgentStatus::Exited)), None);
    }

    #[test]
    fn tab_close_shows_on_active_or_hover_only() {
        assert!(tab_close_visible(true, false));
        assert!(tab_close_visible(false, true));
        assert!(!tab_close_visible(false, false));
    }

    #[test]
    fn configured_accent_overrides_theme_accent() {
        let catalog = ThemeCatalog::builtins_only();
        let dark = catalog.find("orbit-dark").unwrap();
        let light = catalog.find("orbit-light").unwrap();
        assert_eq!(apply_accent(dark, None), dark.clone());
        assert_eq!(apply_accent(dark, Some("indigo")), dark.clone());
        let teal_dark = apply_accent(dark, Some("teal"));
        assert_eq!(teal_dark.accent.to_hex(), "#5eb1a6");
        let teal_light = apply_accent(light, Some("teal"));
        assert_eq!(teal_light.accent.to_hex(), "#2e8478");
        let tokens = ThemeTokens::from_resolved(&teal_dark);
        assert_eq!(tokens.accent_tint.a, 0.14);
        assert_eq!(apply_accent(dark, Some("garbage")), dark.clone());
    }

    #[test]
    fn collapsed_sidebar_returns_full_width_to_main_pane() {
        let content_width = 1280.0 - ACTIVITY_BAR_WIDTH - theme::dim::PANEL_MARGIN_RIGHT;
        let collapsed =
            compute_panel_widths_with_sidebar(content_width, false, false, false, false);
        assert_eq!(collapsed.sidebar, 0.0);
        assert_eq!(collapsed.main_pane, content_width);
    }

    #[test]
    fn palette_context_labels_have_english_text() {
        for label in [
            "agente aguardando",
            "agentes aguardando",
            "agente rodando",
            "agentes rodando",
            "arquivo não salvo",
            "arquivos não salvos",
        ] {
            assert!(crate::i18n::has_english(label), "{label}");
        }
    }

    #[test]
    fn palette_context_state_lists_agents_and_unsaved_files() {
        assert_eq!(
            palette_context_state(0, 0, 0),
            ("Tudo salvo, sem agentes ativos".to_string(), false)
        );
        assert_eq!(
            palette_context_state(2, 1, 0),
            ("1 agente aguardando · 2 agentes rodando".to_string(), true)
        );
        assert_eq!(
            palette_context_state(1, 0, 3),
            (
                "1 agente rodando · 3 arquivos não salvos".to_string(),
                false
            )
        );
    }

    #[test]
    fn detects_git_branch_from_repo_worktree_and_detached_head() {
        let base =
            std::env::temp_dir().join(format!("orbit-git-branch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);

        // Standard repo with nested subdir
        let repo = base.join("repo");
        let nested = repo.join("src").join("nested");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(repo.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(detect_git_branch_in_dir(&nested).as_deref(), Some("main"));

        // Worktree pointing via .git file
        let wt_gitdir = base.join("wt-meta");
        let wt = base.join("worktree");
        std::fs::create_dir_all(&wt_gitdir).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt_gitdir.join("HEAD"), "ref: refs/heads/feat/remote\n").unwrap();
        std::fs::write(
            wt.join(".git"),
            format!("gitdir: {}\n", wt_gitdir.display()),
        )
        .unwrap();
        assert_eq!(
            detect_git_branch_in_dir(&wt).as_deref(),
            Some("feat/remote")
        );

        // Detached HEAD returns 7-char short sha
        assert_eq!(
            parse_git_head_content("9218a8f4d5e7c8901234567890abcdef12345678\n").as_deref(),
            Some("9218a8f")
        );

        // Non-git isolated folder returns None
        let plain = base.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert_eq!(detect_git_branch_in_dir(&plain), None);

        let _ = std::fs::remove_dir_all(&base);
    }
}
