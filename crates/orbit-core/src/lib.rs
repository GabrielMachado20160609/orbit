pub mod activity_metrics;
pub mod agent;
pub mod agent_conversations;
pub mod agent_costs;
pub mod agent_hooks;
pub mod agent_library;
pub mod agent_options;
pub mod agent_queue;
pub mod agent_race;
pub mod agent_resume;
pub mod agent_trace;
pub mod agent_usage;
pub mod agent_worktree;
pub mod autonomy;
pub mod azure_boards;
pub mod background;
pub mod background_save;
pub mod codebase_map;
pub mod codex_usage;
pub mod command_history;
pub mod config_reload;
pub mod context_guard;
pub mod copilot_hooks;
pub mod credential_prompt;
pub mod custom_agents;
pub mod env_profiles;
pub mod flow;
pub mod git;
pub mod git_conflict;
pub mod git_extras;
pub mod git_files;
pub mod git_history;
pub mod git_rebase;
pub mod github_cli;
pub mod i18n;
pub mod launch_configs;
pub mod link_peek;
pub mod links;
pub mod look;
pub mod lsp;
pub mod notes;
pub mod opencode_hooks;
pub mod orchestrator;
pub mod orchestrator_advisor;
pub mod orchestrator_history;
pub mod orchestrator_manual;
pub mod orchestrator_outcome;
pub mod orchestrator_plan;
pub mod orchestrator_run;
pub mod os_theme;
pub mod output_cards;
pub mod pr_watch;
pub mod project_config;
pub mod project_tasks;
pub mod quick_select;
pub mod remote;
pub mod remote_conversations;
pub mod remote_library;
pub mod request_undo;
pub mod secrets;
pub mod snippets;
pub mod spend_alert;
pub mod squad;
pub mod ssh;
pub mod storage;
pub mod text_fold;
pub mod theme;
pub mod theme_editor;
pub mod theme_from_image;
pub mod theme_import;
pub mod ui_language;
pub mod usage_stop;
pub mod vault_exposure;
pub mod vault_links;
pub mod worktree_close;
pub mod worktree_setup;

pub use agent::{
    detect_agents, detect_agents_from_env, detect_agents_in_dirs, fallback_agent_dirs,
    is_meaningful_agent_output, nvm_bin_dirs, parse_windows_pathext, path_with_agent_dir,
    split_path_entries, AgentKind, AgentStateMachine, AgentStatus, DetectedAgent, WaitReason,
    DEFAULT_WAITING_INPUT_MS,
};
pub use autonomy::{AutonomyConfig, AutonomyLevel, AutonomyRules};
pub use background::{
    assess_background_contrast, average_rgba_color, blend_background_color,
    compute_background_rects, compute_target_decode_size, should_redecode_for_resize,
    window_panel_alpha_for_overlay, BackgroundContrastAssessment, BackgroundFitMode,
    BackgroundImageConfig, BackgroundRect, BackgroundScope, ALL_BACKGROUND_FIT_MODES,
    ALL_BACKGROUND_SCOPES, DEFAULT_BACKGROUND_BLUR, DEFAULT_BACKGROUND_OPACITY,
    DEFAULT_BACKGROUND_OVERLAY, MAX_BACKGROUND_BLUR, MAX_BACKGROUND_DECODE_DIM,
    MAX_BACKGROUND_TILES_PER_AXIS, RESIZE_REDECODE_MIN_DELTA_PX, RESIZE_REDECODE_RATIO_THRESHOLD,
    SUPPORTED_BACKGROUND_EXTENSIONS,
};
pub use codebase_map::{codebase_map, CODEBASE_MAP_MAX_CHARS};
pub use credential_prompt::{
    detect_credential_prompt, ActiveCredentialPrompt, CredentialPromptKind, CredentialPromptTracker,
};
pub use flow::{
    usd_to_micros, ContextAlertLevel, FlowAgentSummary, FlowAttentionItem, FlowAttentionKind,
    FlowNodeState, FlowNodeSummary, FlowQueueItem, FlowQueueState, FlowRunStatus, FlowRunSummary,
    FlowView, SessionMetrics, MAX_FLOW_STATE_BYTES,
};
pub use links::{
    default_links_toml_template, detect_git_remote_in_dir, extract_path_link_at_col,
    load_links_config, parse_git_remote_url, parse_path_link_token, seed_links_config_if_missing,
    suggested_github_links, AzureDevOpsConfig, CompiledLinkRule, DetectedLink, GitRemoteInfo,
    LinkDetector, LinkRuleConfig, LinkTarget, LinksConfigFile, ParsedPathLink, ProjectLink,
    WorkspaceLinkContext, LINKS_FILE_NAME,
};
pub use look::{
    AgentShape, LookConfig, PlanetColor, PlanetLook, PlanetTexture, ProjectShape, ProviderLook,
    ProviderPicture,
};
pub use lsp::{
    LspDiagnostic, LspLanguage, LspManager, LspServerCommand, LspServerRegistry, LspServerState,
    LspSeverity, DEFAULT_LSP_DEBOUNCE,
};
pub use notes::{
    apply_tag_rename, build_ai_vault_context, clean_tag_name, create_note_in_vault,
    decode_orbit_note_url, ensure_daily_note, ensure_project_note, extract_frontmatter_and_body,
    extract_tags, extract_wikilinks, initial_note_content, notes_with_tag, obsidian_open_url,
    parse_wikilink_inner, preprocess_markdown_for_render, read_note_template,
    rename_tag_in_content, render_note_template, split_wikilink_target_and_heading,
    vault_paths_equal, Backlink, NoteMeta, TagRenameOutcome, VaultIndex, VaultTreeKind,
    VaultTreeRow, WikiLink, ORBIT_NOTE_SCHEME,
};
pub use orchestrator::{orchestrator_providers, resolve_active_provider, OrchestratorProvider};
pub use orchestrator_history::{
    history_dir, load_run, load_runs, prune_runs, relative_time, save_run, AdvisorCallRecord,
    AdvisorRunRecord, OrchestratorRunRecord, RunOutcome, SubtaskRecord,
};
pub use orchestrator_manual::{
    model_options, resolve_subtask_model, ManualEntry, ManualProfile, OrchestratorMode,
};
pub use orchestrator_outcome::{node_prompt, FileStat, NodeOutcome, TestResult, Verdict};
pub use orchestrator_plan::{
    headless_command, model_for, parse_plan, planning_prompt, squad_planning_prompt,
    with_codebase_map, with_vault_context, AgentRole, HeadlessAccess, ModelChoice, Plan, PlanError,
    PlanSubtask, TaskTier,
};
pub use orchestrator_run::{
    can_rerun, consolidate_results, dependency_commits, dependency_levels, dependency_outcomes,
    display_output_line, format_duration, headless_result_text, initial_runs, is_finished,
    mark_skips, overall_status, ready_batch, reset_for_rerun, tail_lines, worktree_plan,
    PlanStatus, SubtaskRun, SubtaskState, WorktreePlan, MAX_PARALLEL_SUBTASKS, OUTPUT_TAIL_LINES,
};
pub use os_theme::system_prefers_dark;
pub use project_tasks::{detect_tasks, ProjectTask, TaskSource, MAX_PROJECT_TASKS};
pub use remote::{
    CreditWindow, RemoteAgentStatus, RemoteMessage, RemoteOrchestratorRun, RemoteSessionKind,
    RemoteSessionSummary, RemoteSubtask, RemoteSubtaskState, RemoteWorkspaceSummary,
    SequencedChunk, DEFAULT_TERMINAL_WINDOW, PROTOCOL_VERSION,
};
pub use squad::{
    depends_on, review_instructions, squad_ready_batch, with_review_feedback, FlowBudget,
    FlowSpend, RolePreference, SquadPolicy, SquadPreset, DEFAULT_MAX_REVIEW_ROUNDS,
};
pub use storage::{
    atomic_write, atomic_write_private, clamp_window_opacity, persist_blocks, resolve_config_dir,
    resolve_config_dir_with, resolve_existing_dir, truncate_output_bytes, ApiAccess, AppConfig,
    BlockDensity, DisplayMode, KeepAwakeMode, OrbitStorage, PanelVisibility, PasteConfirmMode,
    PersistedBlock, PersistedPaneNode, PersistedSession, PersistedSplitAxis, PersistedState,
    PersistedTab, PersistedTabKind, PersistedWorkspace, RailItem, RemoteConfig, SidePanelWidths,
    TerminalBell, TerminalCursorStyle, ThemeMode, CONFIG_DIR_ENV, CONFIG_FILE_NAME,
    DEFAULT_FONT_FAMILY, DEFAULT_FONT_SIZE, FONT_SIZE_STEP, MAX_FONT_SIZE,
    MAX_PERSISTED_BLOCKS_PER_SESSION, MAX_PERSISTED_BLOCK_OUTPUT_BYTES, MIN_FONT_SIZE,
    MIN_WINDOW_OPACITY, REMOTE_FILE_NAME, STATE_FILE_NAME, STATE_SCHEMA_VERSION, THEMES_DIR_NAME,
};
pub use theme::{
    accent_preset, builtin_theme_file, builtin_theme_files, is_builtin_theme_id,
    normalize_theme_id, resolve_accent, seed_builtin_themes_if_empty, AccentPreset, HexColor,
    ResolvedTheme, ThemeAccentConfig, ThemeAnsiConfig, ThemeAppearance, ThemeCatalog,
    ThemeColorsConfig, ThemeFile, ThemeLoadError, ThemeSelection, ThemeSemanticConfig,
    ThemeTerminalConfig, ThemeTextConfig, ThemeUiConfig, ThemeWatcher, ACCENT_PRESETS,
    AURORA_THEME_ID, BUILTIN_THEME_IDS, DEFAULT_THEME_ID, DEFAULT_THEME_RADIUS,
    DEFAULT_UI_FONT_FAMILY, LIGHT_THEME_ID, MAX_THEME_RADIUS, MIN_THEME_RADIUS, SYSTEM_THEME_ID,
};
pub use theme_editor::{
    collect_disk_theme_ids, delete_user_theme, duplicate_theme, load_theme_file, rename_user_theme,
    resolve_unique_theme_id, resolve_unique_theme_id_in_dir, save_as_new_theme, save_user_theme,
    suggested_copy_name, ContrastWarning, SavedTheme, ThemeColorToken, ThemeDraft,
    ThemeOperationError, ThemeTokenGroup, ALL_THEME_COLOR_TOKENS, ANSI_BRIGHT_TOKENS,
    ANSI_NORMAL_TOKENS, INTERFACE_TOKENS, TERMINAL_TOKENS, WCAG_AA_MIN_CONTRAST,
};
pub use theme_from_image::{extract_palette, theme_from_palette, ImagePalette};
pub use theme_import::{
    export_alacritty_toml, export_theme, export_windows_terminal_json, import_themes_from_path,
    import_themes_from_str, strip_jsonc, ThemeExportFormat, ThemeImportError, ThemeImportFormat,
    ThemeImportResult, ALL_EXPORT_FORMATS,
};
pub use ui_language::{system_locale, Language, UiLanguage};
pub use vault_exposure::{VaultExposure, VaultScope};
pub use vault_links::{
    VaultAccess, VaultApproval, VaultLink, VaultLinkSet, VaultName, VaultRelPath, VaultTarget,
};

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub type WorkspaceId = Uuid;
pub type SessionId = Uuid;
pub type BlockId = Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionKind {
    Shell,
    Agent,
}

impl SessionKind {
    pub fn badge(self) -> &'static str {
        match self {
            Self::Shell => "SH",
            Self::Agent => "AG",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlockStatus {
    Pending,
    Running,
    Succeeded,
    Failed(i32),
}

impl BlockStatus {
    pub fn label(self) -> String {
        match self {
            Self::Pending => "PENDING".to_string(),
            Self::Running => "RUNNING".to_string(),
            Self::Succeeded => "OK".to_string(),
            Self::Failed(code) => format!("EXIT {code}"),
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandBlock {
    pub id: BlockId,
    pub command: String,
    pub output: String,
    pub status: BlockStatus,
    pub exit_code: Option<i32>,
    pub cwd: Option<String>,
    /// Absolute grid line where the prompt (`OSC 133;A`) started.
    pub prompt_start_line: Option<i64>,
    /// Absolute grid line where command input (`OSC 133;B`) started.
    pub command_start_line: Option<i64>,
    /// Absolute grid line where command execution (`OSC 133;C`) began.
    pub output_start_line: Option<i64>,
    /// Cursor column at `OSC 133;C` (used to skip pre-newline prompt tails).
    pub output_start_col: usize,
    /// Exclusive absolute grid line where command execution (`OSC 133;D`) finished.
    pub output_end_line: Option<i64>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    /// High-resolution command duration in microseconds measured by shell integration
    /// (e.g. `OSC 133;D;<exit>;dur_us=<micros>`), when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_us: Option<u64>,
    /// Marked as favorite by the user, to find it again later.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bookmarked: bool,
}

impl CommandBlock {
    pub fn new(command: impl Into<String>) -> Self {
        Self::new_at(command, Utc::now())
    }

    pub fn new_at(command: impl Into<String>, started_at: DateTime<Utc>) -> Self {
        Self {
            id: Uuid::new_v4(),
            command: command.into(),
            output: String::new(),
            status: BlockStatus::Running,
            exit_code: None,
            cwd: None,
            prompt_start_line: None,
            command_start_line: None,
            output_start_line: None,
            output_start_col: 0,
            output_end_line: None,
            started_at,
            finished_at: None,
            bookmarked: false,
            duration_us: None,
        }
    }

    pub fn pending(command: impl Into<String>) -> Self {
        let mut block = Self::new(command);
        block.status = BlockStatus::Pending;
        block
    }

    pub fn append_output(&mut self, chunk: &str) {
        self.output.push_str(chunk);
    }

    pub fn mark_running(&mut self) {
        self.status = BlockStatus::Running;
    }

    pub fn finish(&mut self, exit_code: Option<i32>) {
        self.finish_at(exit_code, Utc::now());
    }

    pub fn finish_at(&mut self, exit_code: Option<i32>, finished_at: DateTime<Utc>) {
        self.finish_at_with_duration(exit_code, finished_at, None);
    }

    pub fn finish_at_with_duration(
        &mut self,
        exit_code: Option<i32>,
        finished_at: DateTime<Utc>,
        duration_us: Option<u64>,
    ) {
        self.exit_code = exit_code;
        self.status = match exit_code {
            Some(0) | None => BlockStatus::Succeeded,
            Some(code) => BlockStatus::Failed(code),
        };
        self.finished_at = Some(finished_at);
        self.duration_us = duration_us;
    }

    /// Elapsed duration between `started_at` and `finished_at` (or `now` if still running),
    /// preferring high-resolution shell-measured `duration_us` when present.
    pub fn duration_at(&self, now: DateTime<Utc>) -> Duration {
        if let Some(us) = self.duration_us {
            return Duration::microseconds(us.min(i64::MAX as u64) as i64);
        }
        let end = self.finished_at.unwrap_or(now);
        let delta = end.signed_duration_since(self.started_at);
        if delta < Duration::zero() {
            Duration::zero()
        } else {
            delta
        }
    }

    /// Human-readable compact duration string (e.g. `<1ms`, `12ms`, `1.4s`, `2m 05s`).
    ///
    /// Displays `<1ms` when a real sub-millisecond duration was measured (either via shell
    /// integration `duration_us` or sub-millisecond wall/monotonic delta > 0), while keeping
    /// `0ms` when no duration could be distinguished (e.g. legacy markers without timestamps
    /// arriving in the exact same read, or a freshly started running block).
    pub fn format_duration(&self, now: DateTime<Utc>) -> String {
        if let Some(us) = self.duration_us {
            return format_duration_us(us);
        }
        let delta = self.duration_at(now);
        if delta > Duration::zero() && delta < Duration::milliseconds(1) {
            return "<1ms".to_string();
        }
        format_duration_ms(delta.num_milliseconds())
    }
}

/// Format a measured duration in microseconds. Real sub-millisecond durations format as `<1ms`.
pub fn format_duration_us(us: u64) -> String {
    if us < 1_000 {
        "<1ms".to_string()
    } else {
        format_duration_ms((us / 1_000).min(i64::MAX as u64) as i64)
    }
}

pub fn format_duration_ms(ms: i64) -> String {
    let ms = ms.max(0);
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms < 10_000 {
        let tenths = ms / 100;
        format!("{}.{}s", tenths / 10, tenths % 10)
    } else if ms < 60_000 {
        format!("{}s", ms / 1_000)
    } else if ms < 3_600_000 {
        let total_secs = ms / 1_000;
        let mins = total_secs / 60;
        let secs = total_secs % 60;
        format!("{mins}m {secs:02}s")
    } else {
        let total_mins = ms / 60_000;
        let hours = total_mins / 60;
        let mins = total_mins % 60;
        format!("{hours}h {mins:02}m")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub id: SessionId,
    pub workspace_id: WorkspaceId,
    pub title: String,
    pub kind: SessionKind,
    #[serde(default, deserialize_with = "agent::deserialize_optional_agent_kind")]
    pub agent_kind: Option<AgentKind>,
    /// Model and effort picked for this agent tab; default = CLI default.
    #[serde(default)]
    pub agent_options: agent_options::AgentRunOptions,
    /// Id do agente cadastrado em Configurações > Agentes que esta aba roda.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_agent: Option<String>,
    /// Id da conversa da CLI nesta aba, quando não é o próprio id da aba
    /// ([`agent_conversations`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    pub cwd: PathBuf,
    pub blocks: Vec<CommandBlock>,
    pub active_block_id: Option<BlockId>,
    pub created_at: DateTime<Utc>,
}

impl Session {
    pub fn new(
        workspace_id: WorkspaceId,
        title: impl Into<String>,
        kind: SessionKind,
        cwd: impl Into<PathBuf>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            workspace_id,
            title: title.into(),
            kind,
            agent_kind: None,
            agent_options: Default::default(),
            custom_agent: None,
            conversation: None,
            cwd: cwd.into(),
            blocks: Vec::new(),
            active_block_id: None,
            created_at: Utc::now(),
        }
    }

    pub fn new_agent(
        workspace_id: WorkspaceId,
        agent_kind: AgentKind,
        cwd: impl Into<PathBuf>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            workspace_id,
            title: agent_kind.tab_title().to_string(),
            kind: SessionKind::Agent,
            agent_kind: Some(agent_kind),
            agent_options: Default::default(),
            custom_agent: None,
            conversation: None,
            cwd: cwd.into(),
            blocks: Vec::new(),
            active_block_id: None,
            created_at: Utc::now(),
        }
    }

    pub fn start_block(&mut self, command: impl Into<String>) -> BlockId {
        let block = CommandBlock::new(command);
        let id = block.id;
        self.blocks.push(block);
        self.active_block_id = Some(id);
        id
    }

    pub fn active_block_mut(&mut self) -> Option<&mut CommandBlock> {
        let active_id = self.active_block_id?;
        self.blocks.iter_mut().find(|b| b.id == active_id)
    }

    pub fn append_output(&mut self, chunk: &str) {
        if chunk.is_empty() {
            return;
        }

        if let Some(block) = self.active_block_mut() {
            block.append_output(chunk);
            return;
        }

        let id = self.start_block("Session output");
        if let Some(block) = self.blocks.iter_mut().find(|b| b.id == id) {
            block.append_output(chunk);
        }
    }

    pub fn finish_active_block(&mut self, exit_code: Option<i32>) {
        self.finish_active_block_with_duration(exit_code, None);
    }

    pub fn finish_active_block_with_duration(
        &mut self,
        exit_code: Option<i32>,
        duration_us: Option<u64>,
    ) {
        if let Some(block) = self.active_block_mut() {
            block.finish_at_with_duration(exit_code, Utc::now(), duration_us);
        }
        self.active_block_id = None;
    }

    pub fn clear_blocks(&mut self) {
        self.blocks.clear();
        self.active_block_id = None;
    }

    pub fn apply_event(&mut self, event: &OrbitEvent) {
        match event {
            OrbitEvent::PromptStarted { session_id } if *session_id == self.id => {
                if let Some(block) = self.active_block_mut() {
                    if !block.status.is_terminal() && !block.output.is_empty() {
                        block.finish(None);
                    }
                }
            }
            OrbitEvent::CommandStarted {
                session_id,
                block_id,
                command,
            } if *session_id == self.id => {
                let mut block = CommandBlock::new(command.clone());
                block.id = *block_id;
                self.blocks.push(block);
                self.active_block_id = Some(*block_id);
            }
            OrbitEvent::CommandOutput {
                session_id,
                block_id,
                text,
            } if *session_id == self.id => {
                if let Some(target_id) = block_id {
                    if let Some(block) = self.blocks.iter_mut().find(|b| b.id == *target_id) {
                        block.append_output(text);
                        return;
                    }
                }
                self.append_output(text);
            }
            OrbitEvent::CommandFinished {
                session_id,
                block_id,
                exit_code,
            } if *session_id == self.id => {
                if let Some(target_id) = block_id {
                    if let Some(block) = self.blocks.iter_mut().find(|b| b.id == *target_id) {
                        block.finish(*exit_code);
                    }
                    if self.active_block_id == Some(*target_id) {
                        self.active_block_id = None;
                    }
                } else {
                    self.finish_active_block(*exit_code);
                }
            }
            OrbitEvent::SessionExited {
                session_id,
                exit_code,
            } if *session_id == self.id => {
                self.finish_active_block(*exit_code);
            }
            OrbitEvent::SessionError {
                session_id,
                message,
            } if *session_id == self.id => {
                self.append_output(&format!("\n[error] {message}\n"));
                self.finish_active_block(Some(1));
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub name: String,
    pub cwd: PathBuf,
    pub sessions: Vec<Session>,
    #[serde(default)]
    pub project_links: Vec<ProjectLink>,
    #[serde(default)]
    pub azure_devops: AzureDevOpsConfig,
    pub created_at: DateTime<Utc>,
    /// Last time the workspace was opened; drives the welcome screen's recents order and age.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_opened_at: Option<DateTime<Utc>>,
    /// Obsidian vaults the user mapped to this project as AI reference (opt-in).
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
    /// Perfil de ambiente do projeto ([`env_profiles::EnvSettings::profile_for`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_profile: Option<String>,
    /// Ícone do projeto: `icon:<nome>` ou `image:<arquivo>`; sem valor, a pasta.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Kept out of the project list, with everything it has, until it is opened again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

impl Workspace {
    pub fn new(name: impl Into<String>, cwd: impl Into<PathBuf>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            cwd: cwd.into(),
            sessions: Vec::new(),
            project_links: Vec::new(),
            azure_devops: AzureDevOpsConfig::default(),
            created_at: Utc::now(),
            last_opened_at: Some(Utc::now()),
            linked_vaults: Vec::new(),
            local_vault_links: Vec::new(),
            approved_vault_links: Vec::new(),
            vault_choices: Default::default(),
            env_profile: None,
            icon: None,
            hidden: false,
        }
    }

    /// Whether `path` is mapped as a reference vault (case-insensitive on Windows).
    pub fn has_linked_vault(&self, path: &Path) -> bool {
        self.linked_vaults
            .iter()
            .any(|v| vault_paths_equal(v, path))
    }

    /// Map `path` to this project. Returns `false` when it was already mapped.
    pub fn link_vault(&mut self, path: &Path) -> bool {
        if self.has_linked_vault(path) {
            return false;
        }
        self.linked_vaults.push(path.to_path_buf());
        true
    }

    /// Remove the mapping for `path`. Returns `true` when something was removed.
    pub fn unlink_vault(&mut self, path: &Path) -> bool {
        let before = self.linked_vaults.len();
        self.linked_vaults.retain(|v| !vault_paths_equal(v, path));
        self.linked_vaults.len() != before
    }

    /// Resolve the vault links of this project. `repository` and `repo_root` come from
    /// `.orbit/project.toml`.
    pub fn resolve_vaults(
        &self,
        configured: &[PathBuf],
        repository: &[VaultLink],
        repo_root: Option<&Path>,
    ) -> vault_links::Resolution {
        vault_links::resolve(&VaultLinkSet {
            configured,
            whole: &self.linked_vaults,
            local: &self.local_vault_links,
            repository,
            repo_root,
            approvals: &self.approved_vault_links,
            choices: Some(&self.vault_choices),
        })
    }

    pub fn add_session(&mut self, title: impl Into<String>, kind: SessionKind) -> SessionId {
        let session = Session::new(self.id, title, kind, self.cwd.clone());
        let id = session.id;
        self.sessions.push(session);
        id
    }

    pub fn add_agent_session(&mut self, agent_kind: AgentKind) -> SessionId {
        let session = Session::new_agent(self.id, agent_kind, self.cwd.clone());
        let id = session.id;
        self.sessions.push(session);
        id
    }

    /// Aba de um agente cadastrado pelo usuário (`custom_agents`).
    pub fn add_custom_agent_session(&mut self, agent_id: &str, name: &str) -> SessionId {
        let mut session = Session::new(self.id, name, SessionKind::Agent, self.cwd.clone());
        session.custom_agent = Some(agent_id.to_string());
        let id = session.id;
        self.sessions.push(session);
        id
    }

    pub fn session(&self, id: SessionId) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn session_mut(&mut self, id: SessionId) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    pub fn remove_session(&mut self, id: SessionId) -> Option<Session> {
        let pos = self.sessions.iter().position(|s| s.id == id)?;
        Some(self.sessions.remove(pos))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum OrbitEvent {
    PromptStarted {
        session_id: SessionId,
    },
    CommandStarted {
        session_id: SessionId,
        block_id: BlockId,
        command: String,
    },
    CommandOutput {
        session_id: SessionId,
        block_id: Option<BlockId>,
        text: String,
    },
    CommandFinished {
        session_id: SessionId,
        block_id: Option<BlockId>,
        exit_code: Option<i32>,
    },
    SessionExited {
        session_id: SessionId,
        exit_code: Option<i32>,
    },
    SessionError {
        session_id: SessionId,
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_creates_and_tracks_sessions() {
        let mut ws = Workspace::new("orbit", "/tmp/orbit");
        let shell_id = ws.add_session("Main Shell", SessionKind::Shell);
        let agent_id = ws.add_session("Code Agent", SessionKind::Agent);

        assert_eq!(ws.sessions.len(), 2);
        assert_eq!(ws.session(shell_id).unwrap().kind, SessionKind::Shell);
        assert_eq!(ws.session(agent_id).unwrap().kind, SessionKind::Agent);
        assert_eq!(
            ws.session(shell_id).unwrap().cwd,
            PathBuf::from("/tmp/orbit")
        );

        let removed = ws.remove_session(shell_id);
        assert!(removed.is_some());
        assert_eq!(ws.sessions.len(), 1);
        assert!(ws.session(shell_id).is_none());
        assert!(ws.remove_session(shell_id).is_none());
    }

    #[test]
    fn command_block_status_transitions() {
        let mut block = CommandBlock::pending("cargo test");
        assert_eq!(block.status, BlockStatus::Pending);
        assert!(!block.status.is_terminal());

        block.mark_running();
        assert_eq!(block.status, BlockStatus::Running);
        block.append_output("running 3 tests\n");
        assert_eq!(block.output, "running 3 tests\n");

        block.finish(Some(0));
        assert_eq!(block.status, BlockStatus::Succeeded);
        assert_eq!(block.exit_code, Some(0));
        assert!(block.finished_at.is_some());

        let mut failed = CommandBlock::new("false");
        failed.finish(Some(1));
        assert_eq!(failed.status, BlockStatus::Failed(1));
        assert_eq!(failed.status.label(), "EXIT 1");
    }

    #[test]
    fn session_applies_orbit_events_in_order() {
        let ws_id = Uuid::new_v4();
        let mut session = Session::new(ws_id, "Shell 1", SessionKind::Shell, "/tmp");
        let block_id = Uuid::new_v4();

        session.apply_event(&OrbitEvent::CommandStarted {
            session_id: session.id,
            block_id,
            command: "echo hello".to_string(),
        });
        session.apply_event(&OrbitEvent::CommandOutput {
            session_id: session.id,
            block_id: Some(block_id),
            text: "hello\n".to_string(),
        });
        session.apply_event(&OrbitEvent::CommandFinished {
            session_id: session.id,
            block_id: Some(block_id),
            exit_code: Some(0),
        });

        assert_eq!(session.blocks.len(), 1);
        assert_eq!(session.blocks[0].command, "echo hello");
        assert_eq!(session.blocks[0].output, "hello\n");
        assert_eq!(session.blocks[0].status, BlockStatus::Succeeded);
        assert_eq!(session.active_block_id, None);
    }

    #[test]
    fn session_ignores_events_for_other_sessions() {
        let mut session = Session::new(Uuid::new_v4(), "Shell 1", SessionKind::Shell, "/tmp");
        let other_session_id = Uuid::new_v4();

        session.apply_event(&OrbitEvent::CommandOutput {
            session_id: other_session_id,
            block_id: None,
            text: "should not appear".to_string(),
        });

        assert!(session.blocks.is_empty());
    }

    #[test]
    fn session_creates_implicit_block_for_unscoped_output() {
        let mut session = Session::new(Uuid::new_v4(), "Shell 1", SessionKind::Shell, "/tmp");
        session.append_output("Welcome to shell\n");

        assert_eq!(session.blocks.len(), 1);
        assert_eq!(session.blocks[0].command, "Session output");
        assert_eq!(session.blocks[0].output, "Welcome to shell\n");
    }

    #[test]
    fn formats_block_durations_across_scales() {
        let start = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let mut block = CommandBlock::new_at("cargo build", start);

        assert_eq!(
            block.format_duration(start + Duration::milliseconds(42)),
            "42ms"
        );
        assert_eq!(
            block.format_duration(start + Duration::milliseconds(1_450)),
            "1.4s"
        );
        block.finish_at(Some(0), start + Duration::seconds(125));
        assert_eq!(
            block.format_duration(start + Duration::seconds(999)),
            "2m 05s"
        );
        block.finish_at_with_duration(Some(0), start, Some(999));
        assert_eq!(block.format_duration(start), "<1ms");
        block.finish_at_with_duration(Some(0), start, Some(1_000));
        assert_eq!(block.format_duration(start), "1ms");
        assert_eq!(format_duration_ms(3_720_000), "1h 02m");
    }

    #[test]
    fn workspace_linked_vaults_are_deduplicated_and_removable() {
        let mut ws = Workspace::new("Orbit", "/tmp/orbit");
        assert!(ws.linked_vaults.is_empty());
        let vault = PathBuf::from("/notes/Vault");
        assert!(ws.link_vault(&vault));
        assert!(!ws.link_vault(&vault));
        assert!(ws.has_linked_vault(&vault));
        assert!(!ws.has_linked_vault(Path::new("/notes/Outro")));
        assert_eq!(ws.linked_vaults.len(), 1);
        #[cfg(windows)]
        {
            assert!(ws.has_linked_vault(Path::new("/NOTES/vault")));
            assert!(!ws.link_vault(Path::new("/NOTES/vault")));
        }
        assert!(ws.unlink_vault(&vault));
        assert!(!ws.unlink_vault(&vault));
        assert!(ws.linked_vaults.is_empty());
    }

    #[test]
    fn workspace_linked_vaults_serde_is_backward_compatible() {
        let mut ws = Workspace::new("Orbit", "/tmp/orbit");
        let json = serde_json::to_string(&ws).unwrap();
        assert!(!json.contains("linked_vaults"), "empty list is not written");

        // state.json written before the field existed still loads.
        let old: Workspace = serde_json::from_str(&json).unwrap();
        assert!(old.linked_vaults.is_empty());

        ws.link_vault(Path::new("/notes/Vault"));
        let json = serde_json::to_string(&ws).unwrap();
        assert!(json.contains("linked_vaults"));
        let back: Workspace = serde_json::from_str(&json).unwrap();
        assert_eq!(back.linked_vaults, vec![PathBuf::from("/notes/Vault")]);
    }
}
