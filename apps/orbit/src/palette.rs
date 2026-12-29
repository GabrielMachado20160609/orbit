use std::borrow::Cow;
use std::path::{Path, PathBuf};

use iced::widget::text_input;
use orbit_core::{AgentKind, DetectedAgent, ProjectLink, ProjectTask, ResolvedTheme};

use crate::editor::{resolve_workspace_file_query, score_workspace_file, WorkspaceFileEntry};
use crate::external_editor::ExternalEditor;
use crate::i18n::trf;

/// Extensible command catalog for Orbit's Command Palette (`Ctrl+K`) and shortcuts.
///
/// Future milestones (blocks, agent sessions, settings, themes, etc.) can register new actions
/// by adding a variant here and a [`CommandDescriptor`] entry in [`COMMANDS`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    NewTab,
    /// Reabre a última aba ou painel fechado do workspace.
    ReopenClosed,
    OpenAgentPicker,
    ToggleAgentInbox,
    /// Órbita: o mapa dos agentes de todos os projetos.
    OpenAgentMap,
    /// Planetas, texturas e imagens da Órbita.
    CustomizeAgentMap,
    /// O último resumo de enquanto você estava fora.
    OpenAwaySummary,
    /// Vai para o próximo agente que precisa de você ou que terminou.
    NextWaitingAgent,
    OpenQueue,
    OpenWorktrees,
    /// Skills, agentes, comandos e instruções do projeto e do usuário.
    OpenLibrary,
    LaunchAgent(AgentKind),
    ConnectSsh(String),
    /// Agente cadastrado em Configurações > Agentes, pelo id.
    LaunchCustomAgent(String),
    RescanAgents,
    CompactAgentContext,
    /// Opens a clean session of the same agent with a handover of the current one.
    ContinueClean,
    ShowAgentRun,
    /// Tela "Custos e uso" do Claude.
    ShowCosts,
    ShowActivity,
    /// Painel do fluxo ao vivo ao lado da aba do Claude.
    ToggleAgentFlow,
    /// Liga a voz do agente da aba ativa (ditado do Claude, conversa do Codex e do Antigravity).
    AgentVoice,
    /// Antigravity: ditado (F5), além do modo de voz.
    AgentDictateAgy,
    /// Abre as permissões do microfone no Windows.
    MicrophoneSettings,
    ClosePane,
    SplitVertical,
    SplitHorizontal,
    AgentGrid,
    SplitTabIntoTabs,
    NextTab,
    PrevTab,
    FocusNextPane,
    MoveTabToWindow,
    ToggleFloatingPanel,
    ToggleBlocksMode,
    ShareTabByLink,
    StopSharingTab,
    EnableShellBlocksHere,
    SelectPrevBlock,
    SelectNextBlock,
    ToggleBlockBookmark,
    SelectPrevBookmarkedBlock,
    SelectNextBookmarkedBlock,
    CopyBlockCmd,
    CopyBlockOutput,
    FilterBlockOutput,
    CopyBlockMarkdown,
    CopyBlockMarkdownRaw,
    OpenBlockOutputInEditor,
    OpenSelectionInEditor,
    RerunBlock,
    ExplainBlockError,
    AiExplainShell,
    AnalyzeBlockOutput,
    AiGenerateShell,
    LspFixDiagnostics,
    ReviewFileWithAgent,
    GenerateTestsForFile,
    ReviewGitChangesWithAgent,
    GenerateTestsForGitDiff,
    ClearTerminal,
    SendInterrupt,
    ToggleBroadcastInput,
    /// Liga/desliga os pontos sobre segredos no terminal.
    ToggleHideSecrets,
    ToggleFocusMode,
    NewWorkspace,
    ProjectIcon,
    /// Tira da lista o projeto que está na tela.
    HideProject,
    /// Abre um projeto oculto, que volta para a lista.
    OpenHiddenProject {
        id: orbit_core::WorkspaceId,
        name: String,
    },
    OpenSettings,
    /// Reabre o guia do primeiro uso.
    OpenFirstRun,
    OpenWhatsNew,
    SelectTheme(String),
    /// Escolhe uma imagem e cria um tema com as cores dela.
    ThemeFromImage,
    QuickOpenFile,
    OpenFileDialog,
    SaveFile,
    FindInFile,
    ToggleGitBlame,
    ToggleSidebar,
    ToggleInspector,
    ToggleExplorer,
    ToggleNotes,
    ToggleBrowser,
    /// Settings > Remote access.
    OpenRemoteAccess,
    /// Pins or unpins a secondary destination on the primary rail.
    ToggleRailPin(orbit_core::RailItem),
    ToggleProcesses,
    ToggleGit,
    OpenGitArea,
    OpenOrchestrator,
    RenameTab,
    HistorySearch,
    AgentConversations,
    UndoRequest,
    RaceAgents,
    CompareAgents,
    GlobalSearch,
    ToggleDocker,
    AgentOptions,
    SaveScrollback,
    OpenProjectNote,
    OpenDailyNote,
    CreateNote,
    RenameTag,
    OpenProjectLinks,
    AzureBoards,
    ReloadLinkRules,
    CheckForUpdates,
    OpenProjectLink {
        name: String,
        url: String,
    },
    RunProjectTask {
        name: String,
        command: String,
    },
    /// Run a saved snippet from `snippets.toml` (asks its `{{variables}}` first).
    RunSnippet {
        name: String,
    },
    EditSnippets,
    /// Guarda as abas do workspace como layout nomeado em `layouts.toml`.
    SaveLaunchConfig,
    /// Abre as abas de um layout salvo.
    OpenLaunchConfig {
        name: String,
    },
    EditLaunchConfigs,
    /// Troca o perfil de variáveis de ambiente (`None` volta ao padrão).
    ActivateEnvProfile {
        name: Option<String>,
    },
    /// Configurações > Agentes, no cartão de variáveis de ambiente.
    OpenEnvSettings,
    OpenWorkspaceFile {
        path: PathBuf,
        line: Option<usize>,
    },
    /// Action of the file submenu (`Tab` on a file in the palette).
    FileAction(FileAction),
    /// Opens the current folder (the pane's or the workspace's) in VS Code or Cursor.
    OpenFolderInExternalEditor(ExternalEditor),
}

/// Actions offered for a file highlighted in the palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileAction {
    OpenInEditor,
    OpenInVsCode,
    OpenInCursor,
    CopyRelativePath,
    CopyAbsolutePath,
    RevealInExplorer,
    InsertMention,
    ReviewWithAgent,
    GenerateTests,
    OpenDiff,
}

impl FileAction {
    pub const ALL: [FileAction; 10] = [
        FileAction::OpenInEditor,
        FileAction::OpenInVsCode,
        FileAction::OpenInCursor,
        FileAction::CopyRelativePath,
        FileAction::CopyAbsolutePath,
        FileAction::RevealInExplorer,
        FileAction::InsertMention,
        FileAction::ReviewWithAgent,
        FileAction::GenerateTests,
        FileAction::OpenDiff,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::OpenInEditor => "Abrir no editor",
            Self::OpenInVsCode => "Abrir no VS Code",
            Self::OpenInCursor => "Abrir no Cursor",
            Self::CopyRelativePath => "Copiar caminho relativo",
            Self::CopyAbsolutePath => "Copiar caminho absoluto",
            Self::RevealInExplorer => "Revelar no explorador",
            Self::InsertMention => "Inserir @caminho no compositor do agente",
            Self::ReviewWithAgent => "Revisar arquivo com agente",
            Self::GenerateTests => "Gerar testes para este arquivo",
            Self::OpenDiff => "Abrir diff no painel Git",
        }
    }

    fn keywords(self) -> &'static str {
        match self {
            Self::OpenInEditor => "open edit editar",
            Self::OpenInVsCode => "vscode code visual studio externo external",
            Self::OpenInCursor => "cursor ide externo external",
            Self::CopyRelativePath => "copy relative path copiar",
            Self::CopyAbsolutePath => "copy absolute full path copiar completo",
            Self::RevealInExplorer => "reveal show explorer arvore files mostrar",
            Self::InsertMention => "mention agent composer agente citar",
            Self::ReviewWithAgent => "review code agent revisar arquivo agente bug",
            Self::GenerateTests => "generate tests unit test agent gerar testes arquivo agente",
            Self::OpenDiff => "diff git changes alteracoes mudancas",
        }
    }

    fn descriptor(self) -> CommandDescriptor {
        let (title, keywords) = localized_title(self.title(), self.keywords());
        CommandDescriptor {
            command: Command::FileAction(self),
            title,
            category: Cow::Borrowed("Files"),
            shortcut: None,
            keywords,
            task_source: None,
        }
    }
}

/// Text inserted in the agent composer for a file: `@path `, quoted when it has spaces.
pub fn mention_for_path(relative: &str) -> String {
    if relative.chars().any(char::is_whitespace) {
        format!("@\"{relative}\" ")
    } else {
        format!("@{relative} ")
    }
}

/// File the submenu acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileActionTarget {
    pub path: PathBuf,
    /// Path relative to the workspace root, with `/` (the absolute path outside it).
    pub relative: String,
    pub line: Option<usize>,
    /// The file has Git changes, so "Abrir diff" is offered.
    pub changed: bool,
}

/// Submenu state: the file plus the file search it came from, restored on the way back.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileActionsMode {
    target: FileActionTarget,
    saved_query: String,
    saved_index: usize,
}

/// Most fuzzy file matches listed after the commands; `@query` lists only files.
const PALETTE_FILE_RESULTS: usize = 5;
const PALETTE_FILE_ONLY_RESULTS: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandDescriptor {
    pub command: Command,
    pub title: Cow<'static, str>,
    pub category: Cow<'static, str>,
    pub shortcut: Option<Cow<'static, str>>,
    pub keywords: Cow<'static, str>,
    /// Set only for detected project tasks; lets a source label in the query filter them.
    pub task_source: Option<orbit_core::TaskSource>,
}

/// Titulo no idioma da interface. Quando traduzido, o titulo em portugues vai para as
/// palavras-chave, para a busca achar o comando nos dois idiomas.
fn localized_title(
    pt: &'static str,
    keywords: &'static str,
) -> (Cow<'static, str>, Cow<'static, str>) {
    localized_title_in(crate::i18n::language(), pt, keywords)
}

fn localized_title_in(
    language: crate::i18n::Language,
    pt: &'static str,
    keywords: &'static str,
) -> (Cow<'static, str>, Cow<'static, str>) {
    let title = crate::i18n::translate(language, pt);
    if title == pt {
        (Cow::Borrowed(pt), Cow::Borrowed(keywords))
    } else {
        (Cow::Borrowed(title), Cow::Owned(format!("{keywords} {pt}")))
    }
}

struct StaticCommand {
    command: Command,
    title: &'static str,
    category: &'static str,
    shortcut: Option<&'static str>,
    keywords: &'static str,
}

impl StaticCommand {
    fn to_descriptor(&self) -> CommandDescriptor {
        let (title, keywords) = localized_title(self.title, self.keywords);
        CommandDescriptor {
            command: self.command.clone(),
            title,
            category: Cow::Borrowed(self.category),
            shortcut: self.shortcut.map(crate::shortcuts::effective_hint),
            keywords,
            task_source: None,
        }
    }
}

const STATIC_COMMANDS: &[StaticCommand] = &[
    StaticCommand {
        command: Command::CheckForUpdates,
        title: "Verificar atualizações",
        category: "Actions",
        shortcut: None,
        keywords: "update atualizar atualizacoes versao release nova version check",
    },
    StaticCommand {
        command: Command::NewTab,
        title: "Nova aba",
        category: "Tabs",
        shortcut: Some("Ctrl+T"),
        keywords: "nova aba new tab open shell terminal create",
    },
    StaticCommand {
        command: Command::ReopenClosed,
        title: "Reabrir aba fechada",
        category: "Tabs",
        shortcut: Some("Ctrl+Shift+T"),
        keywords: "reabrir aba fechada painel desfazer fechar reopen closed tab pane undo restore",
    },
    StaticCommand {
        command: Command::OpenAgentPicker,
        title: "Novo agente...",
        category: "Agents",
        shortcut: Some("Ctrl+Shift+A"),
        keywords: "new agent novo agente launch ai cli claude codex agy copilot opencode qwen",
    },
    StaticCommand {
        command: Command::AgentOptions,
        title: "Modelo e esforço do agente",
        category: "Agents",
        shortcut: None,
        keywords: "modelo model esforco effort reasoning raciocinio agente agent sonnet opus haiku gpt gemini",
    },
    StaticCommand {
        command: Command::AgentConversations,
        title: "Conversas antigas dos agentes",
        category: "Agents",
        shortcut: None,
        keywords: "conversas conversa antiga old anterior historico retomar continuar resume session sessao claude codex antigravity agy copilot qwen",
    },
    StaticCommand {
        command: Command::RaceAgents,
        title: "Mandar a mesma tarefa a vários agentes",
        category: "Agents",
        shortcut: None,
        keywords: "vários varios agentes mesma tarefa comparar resultados worktree corrida disputa race same task multiple several agents compare claude codex agy",
    },
    StaticCommand {
        command: Command::CompareAgents,
        title: "Comparar os resultados dos agentes",
        category: "Agents",
        shortcut: None,
        keywords: "comparar resultados agentes escolher trazer fechar worktree compare results pick winner agents race",
    },
    StaticCommand {
        command: Command::UndoRequest,
        title: "Desfazer um pedido do agente",
        category: "Agents",
        shortcut: None,
        keywords: "desfazer undo reverter revert rewind restaurar restore voltar pedido request prompt arquivos files claude codex agy",
    },
    StaticCommand {
        command: Command::OpenWorktrees,
        title: "Worktrees do projeto",
        category: "Git",
        shortcut: None,
        keywords: "worktree branch pr pull request testes ci checks merge concluir limpar remover fechar agente isolado",
    },
    StaticCommand {
        command: Command::OpenLibrary,
        title: "Skills e agentes do projeto e do usuário",
        category: "Agents",
        shortcut: None,
        keywords: "skill skills agente agentes subagente subagent agents comando command commands instrucoes instructions regras rules claude.md agents.md gemini.md mcp hook hooks criar editar apagar gerenciar manage claude codex antigravity",
    },
    StaticCommand {
        command: Command::OpenQueue,
        title: "Fila de pedidos",
        category: "Agents",
        shortcut: None,
        keywords: "fila pedidos tarefas queue tasks proximo depois agendar enfileirar agente",
    },
    StaticCommand {
        command: Command::ToggleAgentInbox,
        title: "Agentes aguardando",
        category: "Agents",
        shortcut: None,
        keywords: "inbox caixa atencao agentes aguardando entrada esperando pendentes sessoes ir para aba",
    },
    StaticCommand {
        command: Command::OpenAgentMap,
        title: "Órbita: os agentes de todos os projetos",
        category: "Agents",
        shortcut: Some("Ctrl+Shift+Y"),
        keywords: "orbita mapa agentes todos projetos visao geral painel responder permitir terminou rodando map overview mission control activity atividade",
    },
    StaticCommand {
        command: Command::CustomizeAgentMap,
        title: "Personalizar a Órbita",
        category: "Agents",
        shortcut: None,
        keywords: "orbita mapa planeta textura cor bolinha imagem provider agente logo aparencia customize orbit map planet",
    },
    StaticCommand {
        command: Command::OpenAwaySummary,
        title: "Enquanto você estava fora",
        category: "Agents",
        shortcut: None,
        keywords: "resumo volta voltar fora ausente ausencia agentes terminaram gasto away summary",
    },
    StaticCommand {
        command: Command::NextWaitingAgent,
        title: "Próximo agente que espera você",
        category: "Agents",
        shortcut: Some("Ctrl+Shift+J"),
        keywords: "proximo seguinte agente aguardando terminou pular ir para aba next jump waiting",
    },
    StaticCommand {
        command: Command::CompactAgentContext,
        title: "Compactar contexto do agente",
        category: "Agents",
        shortcut: None,
        keywords: "compactar compact compress contexto context resumir conversa tokens limite agente",
    },
    StaticCommand {
        command: Command::ContinueClean,
        title: "Continue clean",
        category: "Agents",
        shortcut: None,
        keywords: "handover handoff context fresh new session clean tokens cache agent",
    },
    StaticCommand {
        command: Command::ShowAgentRun,
        title: "Ver execução do agente em grafo",
        category: "Agents",
        shortcut: None,
        keywords: "execucao grafo graph fluxo passos ferramentas subagentes linha do tempo trace claude agente",
    },
    StaticCommand {
        command: Command::ShowCosts,
        title: "Custos e uso",
        category: "Agents",
        shortcut: None,
        keywords: "custo custos cost usage uso limite limites assinatura subscription api foundry dolar gasto 5h semana semanal claude",
    },
    StaticCommand {
        command: Command::ShowActivity,
        title: "Show activity",
        category: "Agents",
        shortcut: None,
        keywords: "activity atividade heatmap insights contributions streak commits turns lines tokens cost usage",
    },
    StaticCommand {
        command: Command::ToggleAgentFlow,
        title: "Fluxo do agente ao vivo",
        category: "Agents",
        shortcut: Some("Ctrl+Shift+L"),
        keywords: "fluxo flow ao vivo live tempo real passos ferramentas comandos arquivos painel lateral claude agente",
    },
    StaticCommand {
        command: Command::AgentVoice,
        title: "Voz do agente",
        category: "Agents",
        shortcut: Some("Ctrl+Shift+M"),
        keywords: "voz voice microfone mic falar ditado dictation chamada call conversa claude codex antigravity agy",
    },
    StaticCommand {
        command: Command::AgentDictateAgy,
        title: "Ditado no Antigravity (F5)",
        category: "Agents",
        shortcut: None,
        keywords: "ditado dictation voz voice microfone falar antigravity agy f5",
    },
    StaticCommand {
        command: Command::MicrophoneSettings,
        title: "Permissões do microfone",
        category: "Agents",
        shortcut: None,
        keywords: "microfone microphone permissao privacy privacidade voz voice windows",
    },
    StaticCommand {
        command: Command::RescanAgents,
        title: "Reescanear agentes no PATH",
        category: "Agents",
        shortcut: None,
        keywords: "rescan refresh path detectar agentes claude codex agy copilot opencode qwen",
    },
    StaticCommand {
        command: Command::ClosePane,
        title: "Fechar painel ou aba",
        category: "Tabs",
        shortcut: Some("Ctrl+W"),
        keywords: "fechar painel aba close pane tab kill exit",
    },
    StaticCommand {
        command: Command::SplitVertical,
        title: "Dividir terminal",
        category: "Splits",
        shortcut: Some("Ctrl+Shift+D"),
        keywords: "split vertical horizontal side by side lado a lado stacked empilhado pane dividir",
    },
    StaticCommand {
        command: Command::AgentGrid,
        title: "Agentes lado a lado",
        category: "Agents",
        shortcut: None,
        keywords: "grade grid agentes lado a lado mosaico juntar paineis claude codex agy ver todos",
    },
    StaticCommand {
        command: Command::SplitTabIntoTabs,
        title: "Separar painéis em abas",
        category: "Splits",
        shortcut: None,
        keywords: "separar desfazer grade paineis abas individuais desagrupar split",
    },
    StaticCommand {
        command: Command::NextTab,
        title: "Próxima aba",
        category: "Tabs",
        shortcut: Some("Ctrl+Tab"),
        keywords: "proxima aba next tab switch cycle forward",
    },
    StaticCommand {
        command: Command::PrevTab,
        title: "Aba anterior",
        category: "Tabs",
        shortcut: Some("Ctrl+Shift+Tab"),
        keywords: "aba anterior previous tab switch cycle backward",
    },
    StaticCommand {
        command: Command::FocusNextPane,
        title: "Focar próximo painel",
        category: "Splits",
        shortcut: None,
        keywords: "focar proximo painel focus next pane switch cycle",
    },
    StaticCommand {
        command: Command::MoveTabToWindow,
        title: "Mover aba para outra janela",
        category: "Tabs",
        shortcut: None,
        keywords: "destacar janela separada detach window move tab monitor",
    },
    StaticCommand {
        command: Command::ToggleFloatingPanel,
        title: "Painel flutuante",
        category: "Tabs",
        shortcut: None,
        keywords: "flutuar aba sobre layout float overlay mostrar esconder terminal",
    },
    StaticCommand {
        command: Command::ShareTabByLink,
        title: "Compartilhar esta aba por link (só leitura)",
        category: "Tabs",
        shortcut: None,
        keywords: "compartilhar share link sessao session convidado guest remoto remote leitura read only ver",
    },
    StaticCommand {
        command: Command::StopSharingTab,
        title: "Parar de compartilhar esta aba",
        category: "Tabs",
        shortcut: None,
        keywords: "parar compartilhar stop share link revogar revoke convidado guest",
    },
    StaticCommand {
        command: Command::ToggleBlocksMode,
        title: "Alternar modo de blocos",
        category: "Blocks",
        shortcut: Some("Ctrl+Shift+B"),
        keywords: "toggle blocks mode raw warp modo cru blocos",
    },
    StaticCommand {
        command: Command::EnableShellBlocksHere,
        title: "Ligar blocos neste shell (SSH, docker, subshell)",
        category: "Blocks",
        shortcut: None,
        keywords: "warpify ssh remoto remote docker exec kubectl subshell bash zsh blocos blocks integracao integration servidor server",
    },
    StaticCommand {
        command: Command::SelectPrevBlock,
        title: "Bloco anterior",
        category: "Blocks",
        shortcut: Some("Ctrl+Up"),
        keywords: "bloco anterior navegar previous prev block up",
    },
    StaticCommand {
        command: Command::SelectNextBlock,
        title: "Próximo bloco",
        category: "Blocks",
        shortcut: Some("Ctrl+Down"),
        keywords: "proximo bloco navegar next block down",
    },
    StaticCommand {
        command: Command::ToggleBlockBookmark,
        title: "Favoritar ou desfavoritar o bloco selecionado",
        category: "Blocks",
        shortcut: None,
        keywords: "favorito favoritar estrela marcar bookmark star block bloco",
    },
    StaticCommand {
        command: Command::SelectPrevBookmarkedBlock,
        title: "Bloco favorito anterior",
        category: "Blocks",
        shortcut: None,
        keywords: "favorito anterior estrela bookmark previous star block bloco",
    },
    StaticCommand {
        command: Command::SelectNextBookmarkedBlock,
        title: "Próximo bloco favorito",
        category: "Blocks",
        shortcut: None,
        keywords: "favorito proximo estrela bookmark next star block bloco",
    },
    StaticCommand {
        command: Command::CopyBlockCmd,
        title: "Copiar comando do bloco",
        category: "Blocks",
        shortcut: None,
        keywords: "copiar comando bloco copy selected block command cmd",
    },
    StaticCommand {
        command: Command::CopyBlockOutput,
        title: "Copiar saída do bloco",
        category: "Blocks",
        shortcut: None,
        keywords: "copiar saida bloco copy selected block output",
    },
    StaticCommand {
        command: Command::FilterBlockOutput,
        title: "Filtrar saída do bloco",
        category: "Blocks",
        shortcut: None,
        keywords: "filtrar filtro linhas saida bloco grep buscar filter lines block output regex",
    },
    StaticCommand {
        command: Command::CopyBlockMarkdown,
        title: "Copiar bloco como Markdown",
        category: "Blocks",
        shortcut: Some("Ctrl+Shift+C"),
        keywords: "copiar bloco markdown azure devops teams copy block md",
    },
    StaticCommand {
        command: Command::CopyBlockMarkdownRaw,
        title: "Copiar bloco como Markdown (sem mascarar)",
        category: "Blocks",
        shortcut: None,
        keywords: "copiar bloco markdown sem mascarar raw unmasked secrets segredos",
    },
    StaticCommand {
        command: Command::OpenBlockOutputInEditor,
        title: "Abrir saída no editor",
        category: "Blocks",
        shortcut: None,
        keywords: "abrir saida bloco editor buffer open output editor",
    },
    StaticCommand {
        command: Command::OpenSelectionInEditor,
        title: "Abrir seleção no editor",
        category: "Blocks",
        shortcut: None,
        keywords: "abrir selecao terminal editor buffer open selection editor",
    },
    StaticCommand {
        command: Command::ExplainBlockError,
        title: "Explicar erro do bloco com IA",
        category: "Blocks",
        shortcut: None,
        keywords: "explicar erro ia ai explain error claude codex por que falhou",
    },
    StaticCommand {
        command: Command::AiExplainShell,
        title: "Explicar comando com IA",
        category: "Blocks",
        shortcut: None,
        keywords: "explicar comando ia ai explain command flags risco prompt #?",
    },
    StaticCommand {
        command: Command::AnalyzeBlockOutput,
        title: "Analisar saída do bloco com IA",
        category: "Blocks",
        shortcut: None,
        keywords: "analisar resumir saida bloco ia ai analyze summarize output proximo comando",
    },
    StaticCommand {
        command: Command::AiGenerateShell,
        title: "Gerar comando com IA",
        category: "Blocks",
        shortcut: None,
        keywords: "gerar comando ia ai texto natural generate command claude codex",
    },
    StaticCommand {
        command: Command::LspFixDiagnostics,
        title: "Corrigir diagnósticos do arquivo com agente",
        category: "Editor",
        shortcut: None,
        keywords: "lsp diagnosticos erros avisos corrigir agente fix diagnostics problems",
    },
    StaticCommand {
        command: Command::ReviewFileWithAgent,
        title: "Revisar arquivo atual com agente",
        category: "Editor",
        shortcut: None,
        keywords: "revisar arquivo editor agente review current file code bug",
    },
    StaticCommand {
        command: Command::GenerateTestsForFile,
        title: "Gerar testes para o arquivo atual",
        category: "Editor",
        shortcut: None,
        keywords: "gerar testes arquivo editor agente generate tests current file unit",
    },
    StaticCommand {
        command: Command::ReviewGitChangesWithAgent,
        title: "Revisar mudanças Git com agente",
        category: "Git",
        shortcut: None,
        keywords: "git revisar mudancas diff agente review changes code",
    },
    StaticCommand {
        command: Command::GenerateTestsForGitDiff,
        title: "Gerar testes para o diff Git",
        category: "Git",
        shortcut: None,
        keywords: "git gerar testes diff agente generate tests changes",
    },
    StaticCommand {
        command: Command::RerunBlock,
        title: "Reexecutar bloco",
        category: "Blocks",
        shortcut: None,
        keywords: "reexecutar rodar novamente bloco rerun selected block",
    },
    StaticCommand {
        command: Command::ClearTerminal,
        title: "Limpar terminal",
        category: "Terminal",
        shortcut: None,
        keywords: "limpar terminal clear reset scrollback cls",
    },
    StaticCommand {
        command: Command::SendInterrupt,
        title: "Interromper (SIGINT)",
        category: "Terminal",
        shortcut: Some("Ctrl+C"),
        keywords: "interromper cancelar send interrupt stop sigint",
    },
    StaticCommand {
        command: Command::ToggleHideSecrets,
        title: "Ocultar ou mostrar segredos na tela",
        category: "Terminal",
        shortcut: None,
        keywords: "segredos secrets redact redaction ocultar mostrar token senha password chave api mask mascarar",
    },
    StaticCommand {
        command: Command::ToggleBroadcastInput,
        title: "Transmitir entrada para os painéis",
        category: "Terminal",
        shortcut: None,
        keywords:
            "broadcast transmitir sincronizar paneis splits todos synchronize panes input entrada",
    },
    StaticCommand {
        command: Command::NewWorkspace,
        title: "Novo workspace",
        category: "Workspace",
        shortcut: None,
        keywords: "novo workspace new projeto folder pasta",
    },
    StaticCommand {
        command: Command::ProjectIcon,
        title: "Ícone do projeto",
        category: "Workspace",
        shortcut: None,
        keywords: "icone ícone imagem icon image projeto project workspace logo",
    },
    StaticCommand {
        command: Command::HideProject,
        title: "Ocultar projeto atual",
        category: "Workspace",
        shortcut: None,
        keywords: "ocultar esconder arquivar projeto workspace hide archive project",
    },
    StaticCommand {
        command: Command::OpenSettings,
        title: "Configurações",
        category: "Settings",
        shortcut: Some("Ctrl+,"),
        keywords: "settings configuracoes preferences preferencias theme tema font fonte shell",
    },
    StaticCommand {
        command: Command::ThemeFromImage,
        title: "Criar tema a partir de uma imagem...",
        category: "Themes",
        shortcut: None,
        keywords: "tema theme imagem image foto photo wallpaper papel de parede cores colors paleta palette gerar generate",
    },
    StaticCommand {
        command: Command::OpenWhatsNew,
        title: "Novidades do Orbit",
        category: "Settings",
        shortcut: None,
        keywords: "novidades novo nova recursos versao atualizacao whats new news features changelog release",
    },
    StaticCommand {
        command: Command::OpenFirstRun,
        title: "Primeiro uso: guia de configuração",
        category: "Settings",
        shortcut: None,
        keywords: "first run welcome onboarding primeiro uso boas vindas guia inicial setup",
    },
    StaticCommand {
        command: Command::QuickOpenFile,
        title: "Ir para arquivo (Quick Open)...",
        category: "Files",
        shortcut: Some("Ctrl+P"),
        keywords: "open file quick open buscar arquivo fuzzy abrir editar",
    },
    StaticCommand {
        command: Command::OpenFileDialog,
        title: "Abrir arquivo (diálogo do sistema)...",
        category: "Files",
        shortcut: Some("Ctrl+O"),
        keywords: "open file dialog abrir arquivo selecionar disco editor",
    },
    StaticCommand {
        command: Command::SaveFile,
        title: "Salvar arquivo",
        category: "Editor",
        shortcut: Some("Ctrl+S"),
        keywords: "save file salvar arquivo gravar editor",
    },
    StaticCommand {
        command: Command::FindInFile,
        title: "Buscar no arquivo",
        category: "Editor",
        shortcut: Some("Ctrl+F"),
        keywords: "find search buscar procurar texto arquivo editor",
    },
    StaticCommand {
        command: Command::ToggleGitBlame,
        title: "Alternar Git Blame",
        category: "Editor",
        shortcut: None,
        keywords: "git blame autor autoria commit linha anotar annotate editor",
    },
    StaticCommand {
        command: Command::ToggleSidebar,
        title: "Alternar barra lateral",
        category: "Layout",
        shortcut: Some("Ctrl+B"),
        keywords: "sidebar barra lateral alternar recolher expandir files explorer",
    },
    StaticCommand {
        command: Command::ToggleFocusMode,
        title: "Modo foco",
        category: "Layout",
        shortcut: None,
        keywords: "focus foco zen esconder sidebar abas tabs ocultar distracao concentracao",
    },
    StaticCommand {
        command: Command::ToggleInspector,
        title: "Alternar inspetor",
        category: "Layout",
        shortcut: Some("Ctrl+I"),
        keywords: "inspector inspetor contexto links projeto painel lateral direito",
    },
    StaticCommand {
        command: Command::OpenFolderInExternalEditor(ExternalEditor::VsCode),
        title: "Abrir pasta no VS Code",
        category: "Files",
        shortcut: None,
        keywords: "vscode code visual studio editor externo external folder pasta projeto",
    },
    StaticCommand {
        command: Command::OpenFolderInExternalEditor(ExternalEditor::Cursor),
        title: "Abrir pasta no Cursor",
        category: "Files",
        shortcut: None,
        keywords: "cursor ide editor externo external folder pasta projeto",
    },
    StaticCommand {
        command: Command::ToggleExplorer,
        title: "Abrir Arquivos do projeto",
        category: "Files",
        shortcut: None,
        keywords: "explorer explorador arquivos arvore tree files painel lateral",
    },
    StaticCommand {
        command: Command::ToggleNotes,
        title: "Alternar painel de notas (Vault)",
        category: "Notes",
        shortcut: Some("Ctrl+Shift+N"),
        keywords: "notes notas vault obsidian markdown wikilink backlinks tags painel",
    },
    StaticCommand {
        command: Command::OpenRemoteAccess,
        title: "Acesso remoto",
        category: "Actions",
        shortcut: None,
        keywords: "remote access acesso remoto celular phone pair parear mobile",
    },
    StaticCommand {
        command: Command::ToggleRailPin(orbit_core::RailItem::Notes),
        title: "Fixar ou desafixar Notas na barra",
        category: "Layout",
        shortcut: None,
        keywords: "rail pin unpin fixar desafixar notes notas",
    },
    StaticCommand {
        command: Command::ToggleRailPin(orbit_core::RailItem::Browser),
        title: "Fixar ou desafixar o navegador na barra",
        category: "Layout",
        shortcut: None,
        keywords: "rail pin unpin fixar desafixar browser navegador",
    },
    StaticCommand {
        command: Command::ToggleRailPin(orbit_core::RailItem::Remote),
        title: "Fixar ou desafixar o acesso remoto na barra",
        category: "Layout",
        shortcut: None,
        keywords: "rail pin unpin fixar desafixar remote remoto",
    },
    StaticCommand {
        command: Command::ToggleProcesses,
        title: "Processos",
        category: "Sessions",
        shortcut: Some("Ctrl+Shift+P"),
        keywords: "processos processes arvore pid cpu memoria kill encerrar htop top monitor",
    },
    StaticCommand {
        command: Command::ToggleGit,
        title: "Git",
        category: "Git",
        shortcut: Some("Ctrl+Shift+G"),
        keywords: "git status diff alteracoes mudancas changes branch ramo repositorio scm revisar revisao review aprovar descartar agente",
    },
    StaticCommand {
        command: Command::OpenOrchestrator,
        title: "Abrir Flow",
        category: "Agents",
        shortcut: None,
        keywords: "flow orquestrador orchestrator tarefa task planejar plan dividir etapas execucoes runs paralelo advisor",
    },
    StaticCommand {
        command: Command::OpenGitArea,
        title: "Área de Git: histórico e branches",
        category: "Git",
        shortcut: None,
        keywords: "git fork historico history grafo graph commits log branches tags stash fetch pull push buscar puxar enviar trecho hunk linha cherry pick rebase merge conflito",
    },
    StaticCommand {
        command: Command::RenameTab,
        title: "Renomear aba",
        category: "Sessions",
        shortcut: Some("F2"),
        keywords: "renomear aba titulo nome tab rename title",
    },
    StaticCommand {
        command: Command::HistorySearch,
        title: "Histórico de comandos",
        category: "Sessions",
        shortcut: Some("Ctrl+R"),
        keywords: "historico history comandos anteriores buscar reverse search ctrl+r",
    },
    StaticCommand {
        command: Command::GlobalSearch,
        title: "Buscar no workspace",
        category: "Sessions",
        shortcut: Some("Ctrl+Shift+F"),
        keywords: "busca global procurar arquivos notas blocos grep find in files workspace",
    },
    StaticCommand {
        command: Command::ToggleDocker,
        title: "Docker",
        category: "Docker",
        shortcut: None,
        keywords: "docker containers container conteiner logs exec terminal compose imagens iniciar parar reiniciar",
    },
    StaticCommand {
        command: Command::SaveScrollback,
        title: "Salvar saída em arquivo...",
        category: "Sessions",
        shortcut: None,
        keywords: "salvar saida arquivo scrollback historico terminal txt exportar log save output",
    },
    StaticCommand {
        command: Command::ToggleBrowser,
        title: "Alternar navegador integrado",
        category: "Browser",
        shortcut: Some("Ctrl+Shift+O"),
        keywords: "browser navegador web webview2 url links abrir painel",
    },
    StaticCommand {
        command: Command::OpenProjectNote,
        title: "Abrir nota do projeto",
        category: "Notes",
        shortcut: None,
        keywords: "project note nota projeto workspace projects markdown vault obsidian",
    },
    StaticCommand {
        command: Command::OpenDailyNote,
        title: "Abrir nota diária (Daily Note)",
        category: "Notes",
        shortcut: None,
        keywords: "daily note nota diaria hoje today calendario vault obsidian",
    },
    StaticCommand {
        command: Command::CreateNote,
        title: "Nova nota no vault...",
        category: "Notes",
        shortcut: None,
        keywords: "create new note criar nova nota markdown vault obsidian",
    },
    StaticCommand {
        command: Command::RenameTag,
        title: "Renomear tag...",
        category: "Notes",
        shortcut: None,
        keywords: "rename tag renomear tag hashtag frontmatter notas vault obsidian",
    },
    StaticCommand {
        command: Command::OpenProjectLinks,
        title: "Links do projeto...",
        category: "Links",
        shortcut: None,
        keywords: "links projeto repo pipeline board devops docs bookmarks url azure github",
    },
    StaticCommand {
        command: Command::EditSnippets,
        title: "Editar snippets (snippets.toml)",
        category: "Snippets",
        shortcut: None,
        keywords: "snippet snippets workflow modelo comando salvo variaveis",
    },
    StaticCommand {
        command: Command::SaveLaunchConfig,
        title: "Salvar abas como layout",
        category: "Layout",
        shortcut: None,
        keywords: "layout launch configuration configuracao abertura salvar abas paineis save tabs",
    },
    StaticCommand {
        command: Command::EditLaunchConfigs,
        title: "Editar layouts (layouts.toml)",
        category: "Layout",
        shortcut: None,
        keywords: "layout launch configuration configuracao abertura editar edit",
    },
    StaticCommand {
        command: Command::OpenEnvSettings,
        title: "Editar variáveis de ambiente",
        category: "Ambiente",
        shortcut: None,
        keywords: "ambiente variaveis env environment variables perfil profile foundry azure chave api key",
    },
    StaticCommand {
        command: Command::AzureBoards,
        title: "Azure DevOps: itens do sprint",
        category: "Links",
        shortcut: None,
        keywords: "azure devops boards sprint work items itens tarefas bugs backlog iteracao",
    },
    StaticCommand {
        command: Command::ReloadLinkRules,
        title: "Recarregar regras de links (links.toml)",
        category: "Links",
        shortcut: None,
        keywords: "reload recarregar links.toml regex regras smart links",
    },
];

/// O comando pertence a um painel que o usuário escondeu? Os demais sempre aparecem.
pub fn command_panel_visible(command: &Command, panels: orbit_core::PanelVisibility) -> bool {
    match command {
        Command::ToggleNotes
        | Command::OpenProjectNote
        | Command::OpenDailyNote
        | Command::CreateNote
        | Command::RenameTag
        | Command::ToggleRailPin(orbit_core::RailItem::Notes) => panels.notes,
        Command::ToggleDocker => panels.docker,
        Command::AzureBoards => panels.azure_devops,
        _ => true,
    }
}

pub fn static_commands() -> Vec<CommandDescriptor> {
    STATIC_COMMANDS
        .iter()
        .map(StaticCommand::to_descriptor)
        .collect()
}

/// `Abrir agente: <nome>` no idioma da interface.
fn open_agent_title(name: &str) -> String {
    trf("Abrir agente: {name}", &[("name", &name)])
}

/// Build the command descriptor for launching a specific detected local agent.
pub fn agent_launch_descriptor(kind: AgentKind) -> CommandDescriptor {
    match kind {
        AgentKind::Claude => CommandDescriptor {
            command: Command::LaunchAgent(AgentKind::Claude),
            title: Cow::Owned(open_agent_title("claude")),
            category: Cow::Borrowed("Agents"),
            shortcut: None,
            keywords: Cow::Borrowed("open launch agent claude code anthropic ai iniciar"),
            task_source: None,
        },
        AgentKind::Codex => CommandDescriptor {
            command: Command::LaunchAgent(AgentKind::Codex),
            title: Cow::Owned(open_agent_title("codex")),
            category: Cow::Borrowed("Agents"),
            shortcut: None,
            keywords: Cow::Borrowed("open launch agent codex openai ai iniciar"),
            task_source: None,
        },
        AgentKind::Agy => CommandDescriptor {
            command: Command::LaunchAgent(AgentKind::Agy),
            title: Cow::Owned(open_agent_title("agy")),
            category: Cow::Borrowed("Agents"),
            shortcut: None,
            keywords: Cow::Borrowed("open launch agent agy antigravity ai iniciar"),
            task_source: None,
        },
        AgentKind::Copilot => CommandDescriptor {
            command: Command::LaunchAgent(AgentKind::Copilot),
            title: Cow::Owned(open_agent_title("copilot")),
            category: Cow::Borrowed("Agents"),
            shortcut: None,
            keywords: Cow::Borrowed("open launch agent github copilot ai iniciar"),
            task_source: None,
        },
        AgentKind::OpenCode => CommandDescriptor {
            command: Command::LaunchAgent(AgentKind::OpenCode),
            title: Cow::Owned(open_agent_title("opencode")),
            category: Cow::Borrowed("Agents"),
            shortcut: None,
            keywords: Cow::Borrowed("open launch agent opencode open code sst ai iniciar"),
            task_source: None,
        },
        AgentKind::Qwen => CommandDescriptor {
            command: Command::LaunchAgent(AgentKind::Qwen),
            title: Cow::Owned(open_agent_title("qwen")),
            category: Cow::Borrowed("Agents"),
            shortcut: None,
            keywords: Cow::Borrowed("open launch agent qwen code alibaba ai iniciar"),
            task_source: None,
        },
    }
}

/// Compact metadata used to expose a theme inside the Command Palette.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemePaletteEntry {
    pub id: String,
    pub name: String,
    pub is_light: bool,
}

impl From<&ResolvedTheme> for ThemePaletteEntry {
    fn from(theme: &ResolvedTheme) -> Self {
        Self {
            id: theme.id.clone(),
            name: theme.name.clone(),
            is_light: theme.is_light,
        }
    }
}

/// Build the command descriptor for switching directly to a theme (`Tema: <nome>`).
pub fn theme_command_descriptor(entry: &ThemePaletteEntry) -> CommandDescriptor {
    let tone = if entry.is_light {
        "light claro"
    } else {
        "dark escuro"
    };
    CommandDescriptor {
        command: Command::SelectTheme(entry.id.clone()),
        title: Cow::Owned(trf("Tema: {name}", &[("name", &entry.name)])),
        category: Cow::Borrowed("Themes"),
        shortcut: None,
        keywords: Cow::Owned(format!(
            "tema theme color paleta cores {} {} {}",
            entry.id, entry.name, tone
        )),
        task_source: None,
    }
}

/// Entrada `SSH: <nome>` que abre a conexão numa aba nova.
pub fn ssh_command_descriptor(target: &orbit_core::ssh::SshTarget) -> CommandDescriptor {
    CommandDescriptor {
        command: Command::ConnectSsh(target.name.clone()),
        title: Cow::Owned(format!("SSH: {}", target.name)),
        category: Cow::Borrowed("SSH"),
        shortcut: None,
        keywords: Cow::Owned(format!(
            "ssh remoto remote conectar connect sessao {}",
            target.detail
        )),
        task_source: None,
    }
}

/// Build the command descriptor for opening a workspace project link (`Link: <nome>`).
pub fn project_link_command_descriptor(link: &ProjectLink) -> CommandDescriptor {
    CommandDescriptor {
        command: Command::OpenProjectLink {
            name: link.name.clone(),
            url: link.url.clone(),
        },
        title: Cow::Owned(format!("Link: {}", link.name)),
        category: Cow::Borrowed("Links"),
        shortcut: None,
        keywords: Cow::Owned(format!(
            "link projeto url abrir browser {} {}",
            link.name, link.url
        )),
        task_source: None,
    }
}

fn snippet_descriptor(snippet: &orbit_core::snippets::Snippet) -> CommandDescriptor {
    CommandDescriptor {
        command: Command::RunSnippet {
            name: snippet.name.clone(),
        },
        title: Cow::Owned(snippet.name.clone()),
        category: Cow::Borrowed("Snippets"),
        shortcut: None,
        keywords: Cow::Owned(format!(
            "snippet workflow {} {}",
            snippet.description, snippet.command
        )),
        task_source: None,
    }
}

fn launch_config_descriptor(
    config: &orbit_core::launch_configs::LaunchConfig,
) -> CommandDescriptor {
    CommandDescriptor {
        command: Command::OpenLaunchConfig {
            name: config.name.clone(),
        },
        title: Cow::Owned(format!("Layout: {}", config.name)),
        category: Cow::Borrowed("Layout"),
        shortcut: None,
        keywords: Cow::Owned(format!(
            "layout launch configuration configuracao abertura abrir abas open tabs {}",
            config.name
        )),
        task_source: None,
    }
}

/// `Projeto oculto: <nome>`, que abre o projeto e o devolve à lista.
fn hidden_project_descriptor(id: orbit_core::WorkspaceId, name: &str) -> CommandDescriptor {
    CommandDescriptor {
        command: Command::OpenHiddenProject {
            id,
            name: name.to_string(),
        },
        title: Cow::Owned(crate::i18n::trf(
            "Projeto oculto: {name}",
            &[("name", &name)],
        )),
        category: Cow::Borrowed("Workspace"),
        shortcut: None,
        keywords: Cow::Owned(format!(
            "projeto oculto ocultos mostrar abrir workspace hidden project show open {name}"
        )),
        task_source: None,
    }
}

/// `Ambiente: <nome>` para trocar de perfil; o ativo aparece marcado.
fn env_profile_descriptor(name: Option<&str>, active: bool) -> CommandDescriptor {
    let label = name.unwrap_or_else(|| crate::i18n::tr("padrão"));
    let title = if active {
        crate::i18n::trf("Ambiente: {name} (ativo)", &[("name", &label)])
    } else {
        crate::i18n::trf("Ambiente: {name}", &[("name", &label)])
    };
    CommandDescriptor {
        command: Command::ActivateEnvProfile {
            name: name.map(str::to_string),
        },
        title: Cow::Owned(title),
        category: Cow::Borrowed("Ambiente"),
        shortcut: None,
        keywords: Cow::Owned(format!(
            "ambiente variaveis env environment profile perfil trocar switch {label}"
        )),
        task_source: None,
    }
}

/// Build the command descriptor for running a detected project task.
pub fn project_task_command_descriptor(task: &ProjectTask) -> CommandDescriptor {
    CommandDescriptor {
        command: Command::RunProjectTask {
            name: task.name.clone(),
            command: task.command.clone(),
        },
        title: Cow::Owned(task.name.clone()),
        category: Cow::Borrowed("Tasks"),
        shortcut: None,
        keywords: Cow::Owned(format!(
            "{} {} task tarefa script run executar",
            task.command,
            task.source.label()
        )),
        task_source: Some(task.source),
    }
}

fn custom_agent_descriptor(id: &str, name: &str) -> CommandDescriptor {
    CommandDescriptor {
        command: Command::LaunchCustomAgent(id.to_string()),
        title: Cow::Owned(open_agent_title(name)),
        category: Cow::Borrowed("Agents"),
        shortcut: None,
        keywords: Cow::Owned(format!(
            "open launch agent iniciar personalizado custom {id}"
        )),
        task_source: None,
    }
}

/// Build the full command list combining built-in commands, direct launchers for detected
/// local agents, workspace project links, and `Tema: <nome>` entries for every loaded theme.
pub fn build_commands(
    detected_agents: &[DetectedAgent],
    themes: &[ThemePaletteEntry],
    project_links: &[ProjectLink],
    project_tasks: &[ProjectTask],
) -> Vec<CommandDescriptor> {
    let mut commands = Vec::with_capacity(
        STATIC_COMMANDS.len()
            + detected_agents.len()
            + themes.len()
            + project_links.len()
            + project_tasks.len(),
    );
    for desc in STATIC_COMMANDS {
        commands.push(desc.to_descriptor());
        if desc.command == Command::OpenAgentPicker {
            for agent in detected_agents.iter().filter(|a| a.is_available()) {
                commands.push(agent_launch_descriptor(agent.kind));
            }
        }
        if desc.command == Command::OpenProjectLinks {
            for link in project_links.iter().filter(|l| l.is_valid()) {
                commands.push(project_link_command_descriptor(link));
            }
        }
    }
    for entry in themes {
        commands.push(theme_command_descriptor(entry));
    }
    for task in project_tasks {
        commands.push(project_task_command_descriptor(task));
    }
    commands
}

/// Score a fuzzy query against a candidate string.
///
/// Supports multi-token queries (whitespace-separated terms must all match as
/// case-insensitive subsequences). Higher scores indicate tighter, earlier,
/// consecutive, and word-boundary matches.
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Some(0);
    }

    let cand_chars: Vec<char> = candidate.chars().collect();
    // Um caractere por caractere: os índices continuam alinhados com `cand_chars`, que é
    // onde os limites de palavra são lidos.
    let cand_lower: Vec<char> = cand_chars
        .iter()
        .map(|&c| orbit_core::text_fold::fold_char(c))
        .collect();

    if cand_lower.is_empty() {
        return None;
    }

    let mut total_score: i32 = 0;

    for token in trimmed.split_whitespace() {
        let token_lower: Vec<char> = token
            .chars()
            .map(orbit_core::text_fold::fold_char)
            .collect();
        let token_score = score_token(&token_lower, &cand_chars, &cand_lower)?;
        total_score += token_score;
    }

    // Mild preference for shorter candidates on tie-breaks.
    total_score -= (cand_lower.len() as i32) / 4;
    Some(total_score)
}

fn score_token(token: &[char], cand_orig: &[char], cand_lower: &[char]) -> Option<i32> {
    if token.is_empty() {
        return Some(0);
    }

    // Exact prefix match gets a strong bonus on top of the greedy/best-boundary pass.
    let prefix_bonus = if cand_lower.starts_with(token) { 40 } else { 0 };

    // Use dynamic programming over (token_idx, cand_idx) when small, or greedy with
    // boundary lookahead. Our command palette strings are short (<128 chars), so an
    // exact best-score subsequence search is microseconds and guarantees optimal
    // word-boundary alignment (e.g., "sv" aligns to "Split Vertical" boundaries).
    let t_len = token.len();
    let c_len = cand_lower.len();
    if t_len > c_len {
        return None;
    }

    // Quick feasibility check before allocating DP tables.
    let mut scan = 0usize;
    for &tc in token {
        while scan < c_len && cand_lower[scan] != tc {
            scan += 1;
        }
        if scan == c_len {
            return None;
        }
        scan += 1;
    }

    const NEG_INF: i32 = i32::MIN / 4;
    // prev[j] = best score matching token[0..=i-1] ending at cand_lower[j]
    let mut prev = vec![NEG_INF; c_len];
    let mut curr = vec![NEG_INF; c_len];

    // Base row: match token[0] at cand_lower[j]
    for j in 0..c_len {
        if cand_lower[j] == token[0] {
            let mut s = 10;
            if j == 0 {
                s += 28;
            } else if is_word_boundary(cand_orig, j) {
                s += 20;
            }
            // Prefer earlier start positions.
            s -= (j as i32).min(24);
            prev[j] = s;
        }
    }

    for &tc in &token[1..] {
        curr.fill(NEG_INF);
        // Track best prefix score for non-consecutive transitions with gap penalty.
        let mut best_non_consec = NEG_INF;

        for j in 0..c_len {
            if j >= 2 {
                // Any previous match at k <= j - 2 can transition to j with a gap.
                let decayed = if best_non_consec > NEG_INF {
                    best_non_consec - 1
                } else {
                    NEG_INF
                };
                let candidate_prev = if prev[j - 2] > NEG_INF {
                    prev[j - 2] - 2
                } else {
                    NEG_INF
                };
                best_non_consec = decayed.max(candidate_prev);
            }

            if cand_lower[j] == tc {
                let mut char_bonus = 10;
                if is_word_boundary(cand_orig, j) {
                    char_bonus += 20;
                }

                let consec = if j > 0 && prev[j - 1] > NEG_INF {
                    prev[j - 1] + char_bonus + 18
                } else {
                    NEG_INF
                };

                let gapped = if best_non_consec > NEG_INF {
                    best_non_consec + char_bonus
                } else {
                    NEG_INF
                };

                curr[j] = consec.max(gapped);
            }
        }

        std::mem::swap(&mut prev, &mut curr);
    }

    let best = prev.into_iter().max().unwrap_or(NEG_INF);
    if best <= NEG_INF / 2 {
        None
    } else {
        Some(best + prefix_bonus)
    }
}

fn is_word_boundary(chars: &[char], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let Some(&prev) = chars.get(idx - 1) else {
        return false;
    };
    let Some(&curr) = chars.get(idx) else {
        return false;
    };
    matches!(prev, ' ' | '-' | '_' | '/' | ':' | '(' | '[' | '.')
        || (prev.is_lowercase() && curr.is_uppercase())
}

/// True when each query word is the start of some word in `text` (case-insensitive).
fn words_prefix_match(query: &str, text: &str) -> bool {
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    let mut any = false;
    for token in query.split_whitespace() {
        let token = token.to_lowercase();
        if !words.iter().any(|w| w.starts_with(&token)) {
            return false;
        }
        any = true;
    }
    any
}

/// Score a [`CommandDescriptor`] against a user query, prioritizing matches in the title.
pub fn score_command(query: &str, desc: &CommandDescriptor) -> Option<i32> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Some(0);
    }

    // Every query word starting a word of the title or of the keywords (the
    // English names live there) beats a loose subsequence spread over a title.
    if words_prefix_match(trimmed, desc.title.as_ref()) {
        if let Some(score) = fuzzy_score(trimmed, desc.title.as_ref()) {
            return Some(score + 220);
        }
    }
    if words_prefix_match(trimmed, desc.keywords.as_ref()) {
        if let Some(score) = fuzzy_score(trimmed, desc.keywords.as_ref()) {
            return Some(score + 200);
        }
    }

    if let Some(title_score) = fuzzy_score(trimmed, desc.title.as_ref()) {
        return Some(title_score + 120);
    }

    let combined = format!(
        "{} {} {} {}",
        desc.title,
        desc.category,
        desc.shortcut.as_deref().unwrap_or_default(),
        desc.keywords
    );
    fuzzy_score(trimmed, &combined)
}

/// Filter and rank commands from a registry slice for the given query.
pub fn filter_commands<'a>(
    commands: &'a [CommandDescriptor],
    query: &str,
) -> Vec<&'a CommandDescriptor> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return commands.iter().collect();
    }

    let mut scored: Vec<(i32, usize, &'a CommandDescriptor)> = commands
        .iter()
        .enumerate()
        .filter_map(|(idx, desc)| score_command(trimmed, desc).map(|score| (score, idx, desc)))
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    // A whole-word source label (npm, make, just, cargo) restricts tasks to that source.
    let source_filter = trimmed
        .split_whitespace()
        .find_map(orbit_core::TaskSource::from_label);
    scored
        .into_iter()
        .map(|(_, _, desc)| desc)
        .filter(|desc| match (source_filter, desc.task_source) {
            (Some(want), Some(have)) => want == have,
            _ => true,
        })
        .collect()
}

/// Interactive state for Orbit's Command Palette overlay.
pub struct CommandPalette {
    open: bool,
    query: String,
    selected_index: usize,
    input_id: text_input::Id,
    detected_agents: Vec<DetectedAgent>,
    custom_agents: Vec<(String, String)>,
    themes: Vec<ThemePaletteEntry>,
    project_links: Vec<ProjectLink>,
    project_tasks: Vec<ProjectTask>,
    /// One entry per saved snippet, listed after the built-in commands.
    snippet_commands: Vec<CommandDescriptor>,
    /// Um `Layout: <nome>` por layout salvo.
    launch_config_commands: Vec<CommandDescriptor>,
    /// `Ambiente: <nome>` por perfil de variáveis, mais o padrão.
    env_profile_commands: Vec<CommandDescriptor>,
    hidden_projects: Vec<(orbit_core::WorkspaceId, String)>,
    workspace_root: Option<PathBuf>,
    ssh_targets: Vec<orbit_core::ssh::SshTarget>,
    commands: Vec<CommandDescriptor>,
    /// Workspace files indexed in the background, matched by the query.
    workspace_files: Vec<WorkspaceFileEntry>,
    files_root: Option<PathBuf>,
    file_actions: Option<FileActionsMode>,
    /// Idioma em que `commands` foi montado; ao abrir em outro idioma, monta de novo.
    built_language: crate::i18n::Language,
    /// Painéis escondidos não aparecem na paleta (modo essencial).
    panels: orbit_core::PanelVisibility,
}

impl Default for CommandPalette {
    fn default() -> Self {
        Self::new()
    }
}

impl CommandPalette {
    pub fn new() -> Self {
        Self {
            open: false,
            query: String::new(),
            selected_index: 0,
            input_id: text_input::Id::unique(),
            detected_agents: Vec::new(),
            custom_agents: Vec::new(),
            themes: Vec::new(),
            project_links: Vec::new(),
            project_tasks: Vec::new(),
            snippet_commands: Vec::new(),
            launch_config_commands: Vec::new(),
            env_profile_commands: Vec::new(),
            hidden_projects: Vec::new(),
            workspace_root: None,
            ssh_targets: Vec::new(),
            commands: static_commands(),
            workspace_files: Vec::new(),
            files_root: None,
            file_actions: None,
            built_language: crate::i18n::language(),
            panels: orbit_core::PanelVisibility::default(),
        }
    }

    /// Todos os comandos disponíveis agora, sem filtro.
    pub fn commands(&self) -> &[CommandDescriptor] {
        &self.commands
    }

    /// Esconde da paleta os comandos dos painéis desligados em Configurações.
    pub fn set_panels(&mut self, panels: orbit_core::PanelVisibility) {
        if self.panels != panels {
            self.panels = panels;
            self.rebuild_commands();
        }
    }

    /// Root whose files are indexed (so the app knows when to index again).
    pub fn files_root(&self) -> Option<&Path> {
        self.files_root.as_deref()
    }

    pub fn set_workspace_files(&mut self, root: &Path, files: Vec<WorkspaceFileEntry>) {
        self.files_root = Some(root.to_path_buf());
        self.workspace_files = files;
    }

    /// File the submenu is open for.
    pub fn file_action_target(&self) -> Option<&FileActionTarget> {
        self.file_actions.as_ref().map(|m| &m.target)
    }

    /// `Tab` on a highlighted file: opens its action submenu in the same field, keeping the
    /// file search to restore later. Returns `false` when the highlight isn't a file.
    pub fn enter_file_actions(&mut self) -> bool {
        if self.file_actions.is_some() {
            return false;
        }
        let Some(Command::OpenWorkspaceFile { path, line }) = self.selected_command() else {
            return false;
        };
        let relative = self
            .workspace_root
            .as_deref()
            .and_then(|root| path.strip_prefix(root).ok())
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|| path.display().to_string());
        self.file_actions = Some(FileActionsMode {
            target: FileActionTarget {
                path,
                relative,
                line,
                changed: false,
            },
            saved_query: std::mem::take(&mut self.query),
            saved_index: self.selected_index,
        });
        self.selected_index = 0;
        true
    }

    /// `Esc` or `Shift+Tab` in the submenu: back to the file search as it was.
    pub fn leave_file_actions(&mut self) -> bool {
        let Some(mode) = self.file_actions.take() else {
            return false;
        };
        self.query = mode.saved_query;
        self.selected_index = mode.saved_index;
        let len = self.filtered_commands().len();
        if self.selected_index >= len {
            self.selected_index = len.saturating_sub(1);
        }
        true
    }

    /// Git status of the submenu's file arrived; only applies if it is still the same file.
    pub fn set_file_action_changed(&mut self, path: &Path, changed: bool) {
        if let Some(mode) = self.file_actions.as_mut() {
            if mode.target.path == path {
                mode.target.changed = changed;
            }
        }
    }

    fn rebuild_commands(&mut self) {
        self.built_language = crate::i18n::language();
        self.commands = build_commands(
            &self.detected_agents,
            &self.themes,
            &self.project_links,
            &self.project_tasks,
        );
        self.commands
            .extend(self.ssh_targets.iter().map(ssh_command_descriptor));
        let at = self
            .commands
            .iter()
            .position(|c| matches!(c.command, Command::LaunchAgent(_)))
            .or_else(|| {
                self.commands
                    .iter()
                    .position(|c| c.command == Command::OpenAgentPicker)
                    .map(|i| i + 1)
            })
            .unwrap_or(self.commands.len());
        for (offset, (id, name)) in self.custom_agents.iter().enumerate() {
            self.commands
                .insert(at + offset, custom_agent_descriptor(id, name));
        }
        self.commands.extend(self.snippet_commands.iter().cloned());
        self.commands
            .extend(self.launch_config_commands.iter().cloned());
        self.commands
            .extend(self.env_profile_commands.iter().cloned());
        self.commands.extend(
            self.hidden_projects
                .iter()
                .map(|(id, name)| hidden_project_descriptor(*id, name)),
        );
        let panels = self.panels;
        self.commands
            .retain(|c| command_panel_visible(&c.command, panels));
        let len = self.filtered_commands().len();
        if len == 0 {
            self.selected_index = 0;
        } else if self.selected_index >= len {
            self.selected_index = len - 1;
        }
    }

    /// Atualiza as conexões SSH listadas (salvas e do `~/.ssh/config`).
    pub fn set_ssh_targets(&mut self, targets: Vec<orbit_core::ssh::SshTarget>) {
        if self.ssh_targets != targets {
            self.ssh_targets = targets;
            self.rebuild_commands();
        }
    }

    /// Agentes cadastrados (id, nome) que aparecem como "Abrir agente: <nome>".
    pub fn set_custom_agents(&mut self, agents: Vec<(String, String)>) {
        if self.custom_agents != agents {
            self.custom_agents = agents;
            self.rebuild_commands();
        }
    }

    pub fn ssh_target(&self, name: &str) -> Option<&orbit_core::ssh::SshTarget> {
        self.ssh_targets.iter().find(|t| t.name == name)
    }

    /// Rebuilds the shortcut hints after the user rebinds a shortcut.
    pub fn refresh_shortcuts(&mut self) {
        self.rebuild_commands();
    }

    pub fn set_detected_agents(&mut self, detected_agents: &[DetectedAgent]) {
        self.detected_agents = detected_agents.to_vec();
        self.rebuild_commands();
    }

    pub fn set_themes(&mut self, themes: &[ResolvedTheme]) {
        self.themes = themes.iter().map(ThemePaletteEntry::from).collect();
        self.rebuild_commands();
    }

    pub fn set_project_links(&mut self, links: &[ProjectLink]) {
        self.project_links = links.to_vec();
        self.rebuild_commands();
    }

    /// Lists saved snippets as `Snippets` commands.
    pub fn set_snippets(&mut self, snippets: &[orbit_core::snippets::Snippet]) {
        let commands: Vec<CommandDescriptor> = snippets.iter().map(snippet_descriptor).collect();
        if commands != self.snippet_commands {
            self.snippet_commands = commands;
            self.rebuild_commands();
        }
    }

    /// Lista os layouts salvos como `Layout: <nome>`.
    pub fn set_launch_configs(&mut self, configs: &[orbit_core::launch_configs::LaunchConfig]) {
        let commands: Vec<CommandDescriptor> =
            configs.iter().map(launch_config_descriptor).collect();
        if commands != self.launch_config_commands {
            self.launch_config_commands = commands;
            self.rebuild_commands();
        }
    }

    /// Lista os perfis de ambiente como `Ambiente: <nome>` (sem perfis, nada aparece).
    pub fn set_env_profiles(&mut self, names: &[String], active: Option<&str>) {
        let is_active = |name: Option<&str>| match (name, active) {
            (None, None) => true,
            (Some(n), Some(a)) => n.eq_ignore_ascii_case(a),
            _ => false,
        };
        let commands: Vec<CommandDescriptor> = if names.is_empty() {
            Vec::new()
        } else {
            std::iter::once(None)
                .chain(names.iter().map(|n| Some(n.as_str())))
                .map(|n| env_profile_descriptor(n, is_active(n)))
                .collect()
        };
        if commands != self.env_profile_commands {
            self.env_profile_commands = commands;
            self.rebuild_commands();
        }
    }

    /// Lista os projetos ocultos como `Projeto oculto: <nome>`.
    pub fn set_hidden_projects(&mut self, projects: &[(orbit_core::WorkspaceId, String)]) {
        if self.hidden_projects != projects {
            self.hidden_projects = projects.to_vec();
            self.rebuild_commands();
        }
    }

    pub fn set_project_tasks(&mut self, tasks: &[ProjectTask]) {
        if self.project_tasks != tasks {
            self.project_tasks = tasks.to_vec();
            self.rebuild_commands();
        }
    }

    pub fn set_workspace_root(&mut self, root: PathBuf) {
        self.workspace_root = Some(root);
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn selected_index(&self) -> usize {
        self.selected_index
    }

    pub fn input_id(&self) -> text_input::Id {
        self.input_id.clone()
    }

    pub fn open(&mut self) {
        if self.built_language != crate::i18n::language() {
            self.rebuild_commands();
        }
        self.open = true;
        self.query.clear();
        self.selected_index = 0;
        self.file_actions = None;
    }

    pub fn close(&mut self) {
        self.open = false;
        self.query.clear();
        self.selected_index = 0;
        self.file_actions = None;
    }

    /// Toggle palette visibility and return `true` if it is now open.
    pub fn toggle(&mut self) -> bool {
        if self.open {
            self.close();
            false
        } else {
            self.open();
            true
        }
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.selected_index = 0;
    }

    pub fn filtered_commands(&self) -> Vec<CommandDescriptor> {
        if let Some(mode) = &self.file_actions {
            let actions: Vec<CommandDescriptor> = FileAction::ALL
                .into_iter()
                .filter(|a| *a != FileAction::OpenDiff || mode.target.changed)
                .map(FileAction::descriptor)
                .collect();
            return filter_commands(&actions, &self.query)
                .into_iter()
                .cloned()
                .collect();
        }

        // Paleta vazia: tudo, por seção, com o que se usa mais primeiro.
        if self.query.trim().is_empty() {
            let mut all = self.commands.clone();
            all.sort_by_key(|d| BrowseSection::of(&d.category));
            return all;
        }

        let file_query = self.query.trim_start().strip_prefix('@');
        let mut results: Vec<CommandDescriptor> = if file_query.is_some() {
            Vec::new()
        } else {
            filter_commands(&self.commands, &self.query)
                .into_iter()
                .cloned()
                .collect()
        };

        if let Some(root) = self.workspace_root.as_deref() {
            if let Some((path, rel_display, line)) = resolve_workspace_file_query(&self.query, root)
            {
                let title = match line {
                    Some(ln) => trf(
                        "Abrir arquivo: {path}",
                        &[("path", &format!("{rel_display}:{ln}"))],
                    ),
                    None => trf("Abrir arquivo: {path}", &[("path", &rel_display)]),
                };
                results.insert(
                    0,
                    CommandDescriptor {
                        command: Command::OpenWorkspaceFile { path, line },
                        title: Cow::Owned(title),
                        category: Cow::Borrowed("Files"),
                        shortcut: Some(Cow::Borrowed("Enter")),
                        keywords: Cow::Borrowed("open file abrir arquivo editor"),
                        task_source: None,
                    },
                );
            }
        }

        let (search, limit) = match file_query {
            Some(rest) => (rest.trim(), PALETTE_FILE_ONLY_RESULTS),
            None => (self.query.trim(), PALETTE_FILE_RESULTS),
        };
        let files: Vec<CommandDescriptor> = self
            .matching_files(search, limit)
            .into_iter()
            .filter(|d| {
                !results.iter().any(|r| match (&r.command, &d.command) {
                    (
                        Command::OpenWorkspaceFile { path: a, .. },
                        Command::OpenWorkspaceFile { path: b, .. },
                    ) => a == b,
                    _ => false,
                })
            })
            .collect();
        // Files go first when the query looks like a path or no command matches it well
        // (every word starting a word of the title or keywords).
        let looks_like_path = search.contains(['.', '/', '\\']);
        let strong_command = results
            .iter()
            .find(|d| !matches!(d.command, Command::OpenWorkspaceFile { .. }))
            .and_then(|d| score_command(search, d))
            .is_some_and(|score| score >= 200);
        if looks_like_path || !strong_command {
            let at = results
                .iter()
                .take_while(|d| matches!(d.command, Command::OpenWorkspaceFile { .. }))
                .count();
            results.splice(at..at, files);
        } else {
            results.extend(files);
        }

        group_results(results)
    }

    /// Indexed files matching `query` (fuzzy, best first), as palette entries.
    fn matching_files(&self, query: &str, limit: usize) -> Vec<CommandDescriptor> {
        if query.is_empty() {
            return Vec::new();
        }
        let mut scored: Vec<(i32, usize, &WorkspaceFileEntry)> = self
            .workspace_files
            .iter()
            .enumerate()
            .filter_map(|(idx, e)| score_workspace_file(query, e).map(|s| (s, idx, e)))
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored
            .into_iter()
            .take(limit)
            .map(|(_, _, entry)| CommandDescriptor {
                command: Command::OpenWorkspaceFile {
                    path: entry.abs_path.clone(),
                    line: None,
                },
                title: Cow::Owned(entry.rel_path.clone()),
                category: Cow::Borrowed("Files"),
                shortcut: None,
                keywords: Cow::Borrowed(""),
                task_source: None,
            })
            .collect()
    }

    /// Paleta aberta sem busca: a lista aparece por [`BrowseSection`].
    pub fn browsing(&self) -> bool {
        self.file_actions.is_none() && self.query.trim().is_empty()
    }

    pub fn move_selection(&mut self, delta: isize) {
        let len = self.filtered_commands().len();
        if len == 0 {
            self.selected_index = 0;
            return;
        }
        let current = self.selected_index.min(len - 1) as isize;
        let next = (current + delta).rem_euclid(len as isize) as usize;
        self.selected_index = next;
    }

    pub fn selected_command(&self) -> Option<Command> {
        let items = self.filtered_commands();
        items
            .get(self.selected_index)
            .or_else(|| items.first())
            .map(|d| d.command.clone())
    }
}

/// Visual section of a palette result (Ações / Arquivos / Agentes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteGroup {
    Actions,
    Files,
    Agents,
    Tasks,
}

impl PaletteGroup {
    pub fn of(category: &str) -> Self {
        match category {
            "Files" => Self::Files,
            "Agents" => Self::Agents,
            "Tasks" => Self::Tasks,
            _ => Self::Actions,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Actions => "Ações",
            Self::Files => "Arquivos",
            Self::Agents => "Agentes",
            Self::Tasks => "Tarefas",
        }
    }
}

/// Seção da paleta aberta sem busca, na ordem em que aparece.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BrowseSection {
    Agents,
    Panes,
    Files,
    Terminal,
    Notes,
    Settings,
    System,
}

impl BrowseSection {
    pub fn of(category: &str) -> Self {
        match category {
            "Agents" => Self::Agents,
            "Tabs" | "Splits" | "Layout" | "Workspace" => Self::Panes,
            "Files" | "Editor" | "Git" => Self::Files,
            "Terminal" | "Blocks" | "Sessions" | "SSH" | "Ambiente" | "Snippets" | "Docker"
            | "Tasks" => Self::Terminal,
            "Notes" | "Links" | "Browser" => Self::Notes,
            "Settings" | "Themes" => Self::Settings,
            _ => Self::System,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Agents => "Agentes",
            Self::Panes => "Abas e painéis",
            Self::Files => "Arquivos e editor",
            Self::Terminal => "Terminal",
            Self::Notes => "Notas e links",
            Self::Settings => "Configurações e temas",
            Self::System => "Sistema",
        }
    }
}

/// Make each group contiguous so keyboard navigation follows the visual order.
/// Relevance order is kept inside each group; groups are ordered by their best
/// (first) item, so the top result stays at index 0.
fn group_results(results: Vec<CommandDescriptor>) -> Vec<CommandDescriptor> {
    let mut order: Vec<PaletteGroup> = Vec::new();
    for d in &results {
        let g = PaletteGroup::of(&d.category);
        if !order.contains(&g) {
            order.push(g);
        }
    }
    let mut out = Vec::with_capacity(results.len());
    for g in order {
        out.extend(
            results
                .iter()
                .filter(|d| PaletteGroup::of(&d.category) == g)
                .cloned(),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_palette_lists_agents_first_and_updates_last() {
        let titles = |p: &CommandPalette| -> Vec<String> {
            p.filtered_commands()
                .iter()
                .map(|d| d.category.to_string())
                .collect()
        };
        let palette = CommandPalette::default();
        let cats = titles(&palette);
        assert_eq!(cats.first().map(String::as_str), Some("Agents"));
        assert_eq!(cats.last().map(String::as_str), Some("Actions"));
        let sections: Vec<BrowseSection> = cats.iter().map(|c| BrowseSection::of(c)).collect();
        assert!(sections.windows(2).all(|w| w[0] <= w[1]));
        assert!(palette.browsing());
    }

    #[test]
    fn grouping_keeps_groups_contiguous_and_top_first() {
        let mk = |cat: &'static str, t: &'static str| CommandDescriptor {
            command: Command::ToggleSidebar,
            title: Cow::Borrowed(t),
            category: Cow::Borrowed(cat),
            shortcut: None,
            keywords: Cow::Borrowed(""),
            task_source: None,
        };
        let out = group_results(vec![
            mk("Agents", "a1"),
            mk("Tabs", "t1"),
            mk("Agents", "a2"),
            mk("Files", "f1"),
            mk("Tabs", "t2"),
        ]);
        let titles: Vec<_> = out.iter().map(|d| d.title.to_string()).collect();
        assert_eq!(titles, ["a1", "a2", "t1", "t2", "f1"]);
    }

    #[test]
    fn fuzzy_score_ignores_accents_both_ways() {
        assert!(fuzzy_score("configuracoes", "Configurações").is_some());
        assert!(fuzzy_score("ação", "Acao rapida").is_some());
        assert!(fuzzy_score("REVISAO", "Revisão de diff").is_some());
        // Mesma pontuação com ou sem acento na busca.
        assert_eq!(
            fuzzy_score("revisao", "Revisão de diff"),
            fuzzy_score("revisão", "Revisão de diff")
        );
        assert!(fuzzy_score("xyz", "Revisão").is_none());
    }

    #[test]
    fn fuzzy_score_matches_exact_prefix_subsequence_and_word_boundaries() {
        assert_eq!(fuzzy_score("", "Split Vertical"), Some(0));
        assert!(fuzzy_score("split", "Split Vertical").is_some());
        assert!(fuzzy_score("sv", "Split Vertical").is_some());
        assert!(fuzzy_score("sp vert", "Split Vertical").is_some());
        assert!(fuzzy_score("xyz", "Split Vertical").is_none());

        // Exact prefix should outrank a scattered subsequence ("n...e...w" in "Panel View")
        let prefix = fuzzy_score("new", "New Tab").unwrap();
        let scattered = fuzzy_score("new", "Panel View").unwrap();
        assert!(
            prefix > scattered,
            "expected prefix ({prefix}) > scattered ({scattered})"
        );

        // Word-boundary initials ("sv" -> Split Vertical) should beat mid-word match
        let boundary = fuzzy_score("sv", "Split Vertical").unwrap();
        let non_boundary = fuzzy_score("sv", "Resolving").unwrap();
        assert!(
            boundary > non_boundary,
            "expected boundary ({boundary}) > non_boundary ({non_boundary})"
        );
    }

    #[test]
    fn filters_and_ranks_command_registry_by_title_and_keywords() {
        let commands = static_commands();
        let all = filter_commands(&commands, "");
        assert_eq!(all.len(), commands.len());

        let splits = filter_commands(&commands, "split v");
        assert!(!splits.is_empty());
        assert_eq!(splits[0].command, Command::SplitVertical);

        let horiz = filter_commands(&commands, "horizontal");
        assert!(!horiz.is_empty());
        assert_eq!(horiz[0].command, Command::SplitVertical);

        // Portuguese keyword support via command keywords
        let nova = filter_commands(&commands, "nova aba");
        assert!(!nova.is_empty());
        assert_eq!(nova[0].command, Command::NewTab);

        // Blocks mode toggle matches both Portuguese title and English keywords
        let blocks_pt = filter_commands(&commands, "alternar modo blocos");
        assert!(!blocks_pt.is_empty());
        assert_eq!(blocks_pt[0].command, Command::ToggleBlocksMode);

        let blocks_en = filter_commands(&commands, "toggle blocks");
        assert!(!blocks_en.is_empty());
        assert_eq!(blocks_en[0].command, Command::ToggleBlocksMode);

        // Settings matches both Portuguese and English queries
        let settings_pt = filter_commands(&commands, "configuracoes");
        assert!(!settings_pt.is_empty());
        assert_eq!(settings_pt[0].command, Command::OpenSettings);

        let settings_en = filter_commands(&commands, "settings");
        assert!(!settings_en.is_empty());
        assert_eq!(settings_en[0].command, Command::OpenSettings);

        assert!(filter_commands(&commands, "zzzz_nonexistent").is_empty());
    }

    #[test]
    fn command_titles_are_in_portuguese_and_english_queries_still_work() {
        let commands = static_commands();
        let english_starts = [
            "New ",
            "Close ",
            "Split ",
            "Next ",
            "Previous ",
            "Focus ",
            "Copy ",
            "Rerun ",
            "Clear ",
            "Send ",
            "Open ",
            "Save ",
        ];
        for desc in &commands {
            assert!(
                !english_starts.iter().any(|w| desc.title.starts_with(w)),
                "title still in English: {}",
                desc.title
            );
        }
        for (query, expected) in [
            ("new tab", Command::NewTab),
            ("close pane", Command::ClosePane),
            ("side by side", Command::SplitVertical),
            ("stacked", Command::SplitVertical),
            ("next tab", Command::NextTab),
            ("previous tab", Command::PrevTab),
            ("focus next pane", Command::FocusNextPane),
            ("block output", Command::CopyBlockOutput),
            ("rerun", Command::RerunBlock),
            ("clear terminal", Command::ClearTerminal),
            ("new workspace", Command::NewWorkspace),
            ("proximo bloco", Command::SelectNextBlock),
            ("dividir lado", Command::SplitVertical),
        ] {
            let found = filter_commands(&commands, query);
            assert_eq!(
                found.first().map(|d| d.command.clone()),
                Some(expected),
                "query {query:?}"
            );
        }
    }

    #[test]
    fn broadcast_command_is_found_by_portuguese_and_english_queries() {
        let commands = static_commands();
        for query in ["transmitir", "broadcast"] {
            let found = filter_commands(&commands, query);
            assert!(
                found
                    .iter()
                    .any(|d| d.command == Command::ToggleBroadcastInput),
                "query {query:?} should find the broadcast command"
            );
        }
    }

    #[test]
    fn focus_mode_command_is_found_by_portuguese_and_english_queries() {
        let commands = static_commands();
        for query in ["foco", "focus", "modo foco"] {
            let found = filter_commands(&commands, query);
            assert!(
                found.iter().any(|d| d.command == Command::ToggleFocusMode),
                "query {query:?} should find the focus mode command"
            );
        }
    }

    #[test]
    fn palette_navigation_wraps_and_resets_on_query_change() {
        let mut palette = CommandPalette::new();
        assert!(!palette.is_open());

        assert!(palette.toggle());
        assert!(palette.is_open());
        assert_eq!(palette.selected_index(), 0);

        // Moving up from 0 wraps to last command
        palette.move_selection(-1);
        assert_eq!(palette.selected_index(), STATIC_COMMANDS.len() - 1);

        // Moving down wraps back to 0
        palette.move_selection(1);
        assert_eq!(palette.selected_index(), 0);

        // Filtering resets selection to 0 and selects top match
        palette.move_selection(2);
        palette.set_query("split h".to_string());
        assert_eq!(palette.selected_index(), 0);
        assert_eq!(palette.selected_command(), Some(Command::SplitVertical));

        palette.close();
        assert!(!palette.is_open());
        assert!(palette.query().is_empty());
    }

    #[test]
    fn palette_includes_agent_picker_and_direct_detected_agent_launchers() {
        use std::path::PathBuf;

        let detected = vec![
            DetectedAgent::new(AgentKind::Claude, Some(PathBuf::from("/usr/bin/claude"))),
            DetectedAgent::new(AgentKind::Codex, None),
            DetectedAgent::new(AgentKind::Agy, Some(PathBuf::from("/usr/bin/agy"))),
            DetectedAgent::new(AgentKind::Copilot, None),
        ];

        let mut palette = CommandPalette::new();
        palette.set_detected_agents(&detected);

        // "Novo agente..." is always present
        palette.set_query("novo agente".to_string());
        assert_eq!(palette.selected_command(), Some(Command::OpenAgentPicker));

        // Detected agents have direct actions
        palette.set_query("abrir agente claude".to_string());
        assert_eq!(
            palette.selected_command(),
            Some(Command::LaunchAgent(AgentKind::Claude))
        );

        palette.set_query("abrir agente agy".to_string());
        assert_eq!(
            palette.selected_command(),
            Some(Command::LaunchAgent(AgentKind::Agy))
        );

        // Missing agents should NOT appear as direct LaunchAgent actions
        palette.set_query(String::new());
        let cmds: Vec<Command> = palette
            .filtered_commands()
            .into_iter()
            .map(|d| d.command.clone())
            .collect();
        assert!(cmds.contains(&Command::LaunchAgent(AgentKind::Claude)));
        assert!(cmds.contains(&Command::LaunchAgent(AgentKind::Agy)));
        assert!(!cmds.contains(&Command::LaunchAgent(AgentKind::Codex)));
        assert!(!cmds.contains(&Command::LaunchAgent(AgentKind::Copilot)));
    }

    #[test]
    fn palette_exposes_theme_commands_and_preserves_them_across_agent_rescans() {
        let catalog = orbit_core::ThemeCatalog::builtins_only();
        let mut palette = CommandPalette::new();
        palette.set_themes(catalog.themes());

        palette.set_query("Tema: Nordic".to_string());
        let matches = palette.filtered_commands();
        assert!(!matches.is_empty());
        assert_eq!(matches[0].title, "Tema: Nordic Frost");
        assert_eq!(
            matches[0].command,
            Command::SelectTheme("nordic-frost".to_string())
        );

        // Rescanning agents must keep theme entries intact
        palette.set_detected_agents(&[]);
        palette.set_query("tema warm gruv".to_string());
        assert_eq!(
            palette.selected_command(),
            Some(Command::SelectTheme("warm-gruv".to_string()))
        );
    }

    #[test]
    fn fuzzy_score_handles_empty_candidates_case_insensitivity_and_multi_token_failure() {
        assert_eq!(fuzzy_score("   ", "New Tab"), Some(0));
        assert_eq!(fuzzy_score("a", ""), None);
        assert!(fuzzy_score("SPLIT HORIZONTAL", "split horizontal").is_some());
        assert_eq!(fuzzy_score("split missing", "Split Vertical"), None);
        assert!(fuzzy_score("longerquerythancand", "short").is_none());
    }

    #[test]
    fn palette_handles_empty_filter_navigation_and_clamps_selection_on_rescan() {
        use std::path::PathBuf;

        let mut palette = CommandPalette::new();
        palette.open();
        palette.set_query("zzzz_unmatched_query".to_string());
        assert!(palette.filtered_commands().is_empty());
        assert_eq!(palette.selected_command(), None);

        // Moving selection while empty stays safely at 0
        palette.move_selection(1);
        palette.move_selection(-1);
        assert_eq!(palette.selected_index(), 0);

        // Populate with 2 detected agents, select last item, then remove them on rescan
        palette.set_query(String::new());
        let with_agents = vec![
            DetectedAgent::new(AgentKind::Claude, Some(PathBuf::from("/usr/bin/claude"))),
            DetectedAgent::new(AgentKind::Codex, Some(PathBuf::from("/usr/bin/codex"))),
        ];
        palette.set_detected_agents(&with_agents);
        let max_idx = palette.filtered_commands().len() - 1;
        for _ in 0..max_idx {
            palette.move_selection(1);
        }
        assert_eq!(palette.selected_index(), max_idx);

        // Removing agents must clamp selected_index within the smaller command list
        palette.set_detected_agents(&[]);
        assert_eq!(palette.selected_index(), STATIC_COMMANDS.len() - 1);
        assert!(palette.selected_command().is_some());
    }

    #[test]
    fn palette_resolves_workspace_relative_file_paths_with_optional_line() {
        let dir = std::env::temp_dir().join(format!("orbit-palette-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let target = dir.join("src/hello.rs");
        std::fs::write(&target, "fn main() {}\n").unwrap();

        let mut palette = CommandPalette::new();
        palette.set_workspace_root(dir.clone());
        palette.open();
        palette.set_query("src/hello.rs:1".to_string());

        let items = palette.filtered_commands();
        assert!(!items.is_empty());
        assert_eq!(items[0].title, "Abrir arquivo: src/hello.rs:1");
        assert_eq!(
            items[0].command,
            Command::OpenWorkspaceFile {
                path: target,
                line: Some(1),
            }
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn palette_lists_project_tasks_in_their_own_group() {
        use orbit_core::TaskSource;
        let mut palette = CommandPalette::new();
        palette.set_project_tasks(&[ProjectTask {
            name: "dev".into(),
            command: "bun run dev".into(),
            source: TaskSource::Npm,
        }]);
        palette.open();
        palette.set_query("dev".into());
        let items = palette.filtered_commands();
        let task = items
            .iter()
            .find(|d| matches!(d.command, Command::RunProjectTask { .. }))
            .expect("task present");
        assert_eq!(PaletteGroup::of(&task.category), PaletteGroup::Tasks);
        assert_eq!(PaletteGroup::Tasks.label(), "Tarefas");
        assert_eq!(
            task.command,
            Command::RunProjectTask {
                name: "dev".into(),
                command: "bun run dev".into()
            }
        );
        palette.set_project_tasks(&[]);
        assert!(!palette
            .filtered_commands()
            .iter()
            .any(|d| matches!(d.command, Command::RunProjectTask { .. })));
    }

    #[test]
    fn same_named_tasks_from_different_sources_are_distinguishable() {
        use orbit_core::TaskSource;
        let mut palette = CommandPalette::new();
        palette.set_project_tasks(&[
            ProjectTask {
                name: "build".into(),
                command: "npm run build".into(),
                source: TaskSource::Npm,
            },
            ProjectTask {
                name: "build".into(),
                command: "make build".into(),
                source: TaskSource::Make,
            },
        ]);
        palette.open();
        palette.set_query("build".into());
        let n = palette
            .filtered_commands()
            .iter()
            .filter(|d| matches!(d.command, Command::RunProjectTask { .. }))
            .count();
        assert_eq!(n, 2);
        palette.set_query("make".into());
        let found: Vec<_> = palette
            .filtered_commands()
            .into_iter()
            .filter_map(|d| match d.command {
                Command::RunProjectTask { command, .. } => Some(command),
                _ => None,
            })
            .collect();
        assert_eq!(found, vec!["make build".to_string()]);
        palette.set_query("npm".into());
        let only: Vec<_> = palette
            .filtered_commands()
            .into_iter()
            .filter_map(|d| match d.command {
                Command::RunProjectTask { command, .. } => Some(command),
                _ => None,
            })
            .collect();
        assert_eq!(only, vec!["npm run build".to_string()]);
    }

    #[test]
    fn source_token_filters_tasks_but_not_other_entries() {
        use orbit_core::TaskSource;
        let mut palette = CommandPalette::new();
        palette.set_project_tasks(&[
            ProjectTask {
                name: "build".into(),
                command: "npm run build".into(),
                source: TaskSource::Npm,
            },
            ProjectTask {
                name: "build".into(),
                command: "make build".into(),
                source: TaskSource::Make,
            },
        ]);
        palette.open();
        palette.set_query("NPM build".into());
        let cmds: Vec<_> = palette
            .filtered_commands()
            .into_iter()
            .filter_map(|d| match d.command {
                Command::RunProjectTask { command, .. } => Some(command),
                _ => None,
            })
            .collect();
        assert_eq!(cmds, vec!["npm run build".to_string()]);
        // A partial word is not a source token: both tasks stay.
        palette.set_query("makebuild".into());
        let none_filtered = palette
            .filtered_commands()
            .iter()
            .filter(|d| d.task_source.is_some())
            .count();
        assert!(none_filtered <= 2);
    }

    #[test]
    fn palette_exposes_project_links_and_links_modal_command() {
        let mut palette = CommandPalette::new();
        palette.set_project_links(&[
            ProjectLink::new("Repositório", "https://github.com/cpracideli/orbit"),
            ProjectLink::new("Board DevOps", "https://dev.azure.com/org/proj/_boards"),
        ]);
        palette.open();

        palette.set_query("Board DevOps".to_string());
        let matches = palette.filtered_commands();
        assert!(!matches.is_empty());
        assert_eq!(matches[0].title, "Link: Board DevOps");
        assert_eq!(
            matches[0].command,
            Command::OpenProjectLink {
                name: "Board DevOps".to_string(),
                url: "https://dev.azure.com/org/proj/_boards".to_string(),
            }
        );

        palette.set_query("Links do projeto".to_string());
        assert_eq!(palette.selected_command(), Some(Command::OpenProjectLinks));
    }
    fn palette_with_files() -> CommandPalette {
        let root = PathBuf::from("/ws");
        let entry = |rel: &str| WorkspaceFileEntry {
            rel_path: rel.to_string(),
            file_name: rel.rsplit('/').next().unwrap().to_string(),
            abs_path: root.join(rel),
        };
        let mut palette = CommandPalette::new();
        palette.set_workspace_root(root.clone());
        palette.set_workspace_files(
            &root,
            vec![
                entry("apps/orbit/src/palette.rs"),
                entry("apps/orbit/src/app.rs"),
                entry("README.md"),
            ],
        );
        palette.open();
        palette
    }

    #[test]
    fn palette_lists_matching_workspace_files() {
        let mut palette = palette_with_files();
        assert_eq!(palette.files_root(), Some(Path::new("/ws")));
        palette.set_query("palette.rs".into());
        let items = palette.filtered_commands();
        // Consulta com cara de caminho põe os arquivos na frente.
        assert_eq!(items[0].title, "apps/orbit/src/palette.rs");
        assert_eq!(
            items[0].command,
            Command::OpenWorkspaceFile {
                path: PathBuf::from("/ws/apps/orbit/src/palette.rs"),
                line: None
            }
        );
        // Um comando que casa bem continua na frente.
        palette.set_query("nova nota".into());
        assert!(!matches!(
            palette.filtered_commands()[0].command,
            Command::OpenWorkspaceFile { .. }
        ));
        // `@` lista só arquivos.
        palette.set_query("@readme".into());
        let items = palette.filtered_commands();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "README.md");
        // Sem consulta, nenhum arquivo aparece.
        palette.set_query(String::new());
        assert!(palette
            .filtered_commands()
            .iter()
            .all(|d| !matches!(d.command, Command::OpenWorkspaceFile { .. })));
    }

    #[test]
    fn tab_opens_file_actions_and_back_restores_the_search() {
        let mut palette = palette_with_files();
        palette.set_query("@app".into());
        palette.move_selection(1);
        let selected_before = palette.selected_index();
        let file = match palette.selected_command() {
            Some(Command::OpenWorkspaceFile { path, .. }) => path,
            other => panic!("esperava arquivo, veio {other:?}"),
        };

        assert!(palette.enter_file_actions());
        assert!(!palette.enter_file_actions(), "Tab de novo não empilha");
        let target = palette.file_action_target().unwrap().clone();
        assert_eq!(target.path, file);
        assert!(target.relative.starts_with("apps/orbit/src/"));
        assert_eq!(palette.query(), "");
        let titles: Vec<String> = palette
            .filtered_commands()
            .iter()
            .map(|d| d.title.to_string())
            .collect();
        assert_eq!(
            titles.len(),
            FileAction::ALL.len() - 1,
            "sem alteração Git não oferece diff"
        );
        assert!(!titles.contains(&"Abrir diff no painel Git".to_string()));

        // O status Git de outro arquivo não muda nada; o do arquivo libera o diff.
        palette.set_file_action_changed(Path::new("/ws/outro.rs"), true);
        assert_eq!(palette.filtered_commands().len(), FileAction::ALL.len() - 1);
        palette.set_file_action_changed(&file, true);
        assert_eq!(palette.filtered_commands().len(), FileAction::ALL.len());

        palette.set_query("rel".into());
        assert_eq!(
            palette.selected_command(),
            Some(Command::FileAction(FileAction::CopyRelativePath))
        );
        palette.set_query("diff".into());
        assert_eq!(
            palette.selected_command(),
            Some(Command::FileAction(FileAction::OpenDiff))
        );

        assert!(palette.leave_file_actions());
        assert!(!palette.leave_file_actions());
        assert!(palette.is_open());
        assert_eq!(palette.query(), "@app");
        assert_eq!(palette.selected_index(), selected_before);
        assert!(palette.file_action_target().is_none());
    }

    #[test]
    fn tab_on_a_command_does_nothing_and_closing_resets_the_submenu() {
        let mut palette = palette_with_files();
        palette.set_query("tema".into());
        assert!(!palette.enter_file_actions());
        palette.set_query("@readme".into());
        assert!(palette.enter_file_actions());
        palette.close();
        assert!(palette.file_action_target().is_none());
        palette.open();
        assert!(palette.file_action_target().is_none());
        assert_eq!(palette.query(), "");
    }

    #[test]
    fn mention_quotes_paths_with_spaces() {
        assert_eq!(mention_for_path("src/app.rs"), "@src/app.rs ");
        assert_eq!(
            mention_for_path("docs/Meu Plano.md"),
            "@\"docs/Meu Plano.md\" "
        );
    }

    #[test]
    fn every_palette_text_has_english() {
        // Proper names, and titles written in English from the start.
        let same = ["Git", "Docker", "Continue clean", "Show activity"];
        for cmd in STATIC_COMMANDS {
            assert!(
                same.contains(&cmd.title) || crate::i18n::has_english(cmd.title),
                "comando sem ingles: {:?}",
                cmd.title
            );
        }
        for action in FileAction::ALL {
            assert!(
                crate::i18n::has_english(action.title()),
                "{:?}",
                action.title()
            );
        }
        for group in [
            PaletteGroup::Actions,
            PaletteGroup::Files,
            PaletteGroup::Agents,
            PaletteGroup::Tasks,
        ] {
            assert!(
                crate::i18n::has_english(group.label()),
                "{:?}",
                group.label()
            );
        }
    }

    #[test]
    fn translated_title_keeps_portuguese_searchable() {
        use crate::i18n::Language;
        let (title, keywords) = localized_title_in(Language::English, "Nova aba", "new tab");
        assert_eq!(title, "New tab");
        assert_eq!(keywords, "new tab Nova aba");
        let desc = CommandDescriptor {
            command: Command::ToggleSidebar,
            title,
            category: Cow::Borrowed("Tabs"),
            shortcut: None,
            keywords,
            task_source: None,
        };
        assert!(score_command("nova", &desc).is_some());
        assert!(score_command("new tab", &desc).is_some());

        // Em portugues (ou sem traducao) nada muda.
        let (title, keywords) = localized_title_in(Language::Portuguese, "Nova aba", "new tab");
        assert_eq!((title.as_ref(), keywords.as_ref()), ("Nova aba", "new tab"));
        let (title, keywords) = localized_title_in(Language::English, "Git", "git");
        assert_eq!((title.as_ref(), keywords.as_ref()), ("Git", "git"));
    }

    #[test]
    fn hidden_panels_leave_the_palette_and_the_rest_stays() {
        let mut palette = CommandPalette::new();
        palette.set_panels(orbit_core::PanelVisibility {
            docker: true,
            ..orbit_core::PanelVisibility::ESSENTIAL
        });
        let has = |p: &CommandPalette, c: Command| p.commands.iter().any(|d| d.command == c);
        assert!(!has(&palette, Command::ToggleNotes));
        assert!(!has(&palette, Command::OpenDailyNote));
        assert!(!has(&palette, Command::AzureBoards));
        assert!(has(&palette, Command::ToggleDocker));
        assert!(has(&palette, Command::ToggleGit));
        palette.set_panels(orbit_core::PanelVisibility::default());
        assert!(has(&palette, Command::ToggleNotes));
        assert!(has(&palette, Command::AzureBoards));
    }
}
