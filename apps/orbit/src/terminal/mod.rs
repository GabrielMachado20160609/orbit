pub mod fix_prompt;
pub mod input;
pub mod perf;
pub mod search;
pub mod widget;

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use iced::font::{Family, Stretch, Style, Weight};
use iced::widget::canvas;
use iced::{Color, Font};
use orbit_core::{
    AppConfig, BlockId, CommandBlock, SessionId, TerminalCursorStyle, DEFAULT_FONT_FAMILY,
};
use orbit_term::{
    BlockFeedResult, BlockTracker, CommandProgress, GridSize, ProgressState, Scroll, SelectionType,
    Side, TerminalEmulator, TerminalPalette,
};

use crate::density::DensityMetrics;
use crate::theme::{self, ThemeTokens};

pub use fix_prompt::{bracketed_paste_submit, build_fix_prompt};
pub use search::TerminalSearch;
pub use widget::{BlockAction, TerminalEvent, TerminalWidget};

/// Embedded JetBrains Mono font weights (OFL-1.1, license in `assets/fonts/OFL.txt`).
pub const JETBRAINS_MONO_REGULAR: &[u8] =
    include_bytes!("../../../../assets/fonts/JetBrainsMono-Regular.ttf");
pub const JETBRAINS_MONO_BOLD: &[u8] =
    include_bytes!("../../../../assets/fonts/JetBrainsMono-Bold.ttf");
pub const JETBRAINS_MONO_ITALIC: &[u8] =
    include_bytes!("../../../../assets/fonts/JetBrainsMono-Italic.ttf");
pub const JETBRAINS_MONO_BOLD_ITALIC: &[u8] =
    include_bytes!("../../../../assets/fonts/JetBrainsMono-BoldItalic.ttf");

pub const FONT_FAMILY: &str = DEFAULT_FONT_FAMILY;
/// Fixed share of the track used by the indeterminate indicator.
const PROGRESS_INDETERMINATE_FRACTION: f32 = 0.25;

/// Visual of an `OSC 9;4` report: filled fraction of the track (0..=1), colour and alpha.
/// Indeterminate is a discreet fixed stretch at reduced opacity, paused is dimmed and error
/// uses the danger colour; a missing percentage counts as 0 (normal) or full (error/paused).
pub fn progress_visual(tokens: &ThemeTokens, progress: CommandProgress) -> (f32, Color) {
    let known = progress.percent.map(|p| f32::from(p.min(100)) / 100.0);
    let (fraction, base, alpha) = match progress.state {
        ProgressState::Normal | ProgressState::Hidden => (known.unwrap_or(0.0), tokens.accent, 1.0),
        ProgressState::Error => (known.unwrap_or(1.0), tokens.danger, 1.0),
        ProgressState::Paused => (known.unwrap_or(1.0), tokens.accent, 0.45),
        ProgressState::Indeterminate => (PROGRESS_INDETERMINATE_FRACTION, tokens.accent, 0.55),
    };
    (
        fraction,
        Color {
            a: base.a * alpha,
            ..base
        },
    )
}

#[cfg(test)]
pub const FONT_SIZE: f32 = 14.0;
pub const TERMINAL_PADDING: f32 = 40.0;
pub const TERMINAL_LEFT_PADDING: f32 = 44.0;
pub const DEFAULT_SCROLLBACK: usize = 10_000;
/// Sessão sem saída por este tempo, fora da aba visível, tem o histórico antigo compactado.
pub const COMPACT_IDLE_AFTER: Duration = Duration::from_secs(10 * 60);
/// Tempo de ociosidade antes de compactar. Em builds de depuração,
/// `ORBIT_COMPACT_IDLE_SECS` encurta a espera para testes manuais.
fn compact_idle_after() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(secs) = std::env::var("ORBIT_COMPACT_IDLE_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    {
        return Duration::from_secs(secs);
    }
    COMPACT_IDLE_AFTER
}

/// Linhas mais recentes que continuam na grade depois da compactação.
pub const COMPACT_KEEP_LINES: usize = 1_000;
/// Compacta só quando sobram pelo menos estas linhas para arquivar.
pub const COMPACT_MIN_LINES: usize = 2_000;

/// Known font family presets shown in Settings and resolved without leaking heap memory.
pub const FONT_PRESETS: &[&str] = &[
    "JetBrains Mono",
    "Cascadia Mono",
    "Consolas",
    "Fira Code",
    "DejaVu Sans Mono",
    "monospace",
];

pub const FONT_REGULAR: Font = Font {
    family: Family::Name(FONT_FAMILY),
    weight: Weight::Normal,
    stretch: Stretch::Normal,
    style: Style::Normal,
};

/// Compute monospace cell width and line height for a given font size.
///
/// Uses JetBrains Mono's 0.6 em horizontal advance and ~1.36 em line height.
pub fn cell_metrics_for_font_size(font_size: f32) -> (f32, f32) {
    let clamped = AppConfig::clamp_font_size(font_size);
    let cell_width = (clamped * 0.6).max(4.0);
    let cell_height = (clamped * 1.36).round().max(12.0);
    (cell_width, cell_height)
}

/// Resolve a configured font family name into an Iced [`Family`].
///
/// Built-in presets return static references with zero allocation; custom user names
/// are cached in a small bounded interner so Iced's `Family::Name(&'static str)` never
/// leaks unbounded memory during typing.
pub fn resolve_font_family(name: &str) -> Family {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Family::Name(FONT_FAMILY);
    }
    if trimmed.eq_ignore_ascii_case("monospace") {
        return Family::Monospace;
    }
    for &preset in FONT_PRESETS {
        if trimmed.eq_ignore_ascii_case(preset) {
            return Family::Name(preset);
        }
    }

    static INTERNED_FAMILIES: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let map = INTERNED_FAMILIES.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut guard) = map.lock() {
        if let Some(&existing) = guard.get(trimmed) {
            return Family::Name(existing);
        }
        if guard.len() < 64 {
            let leaked: &'static str = Box::leak(trimmed.to_string().into_boxed_str());
            guard.insert(trimmed.to_string(), leaked);
            return Family::Name(leaked);
        }
    }

    Family::Monospace
}

/// Dynamic visual appearance shared between the terminal canvas widget and PTY sizing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerminalAppearance {
    pub font_family: Family,
    pub font_size: f32,
    pub cell_width: f32,
    pub cell_height: f32,
    pub tokens: ThemeTokens,
    pub density: DensityMetrics,
    /// Keep the block action bar on the latest block without hovering it.
    pub always_show_block_actions: bool,
    /// Preferred cursor shape; a program may override it via DECSCUSR.
    pub cursor_style: TerminalCursorStyle,
    /// Blink the cursor while the pane is focused.
    pub cursor_blink: bool,
    /// Current blink phase (`true` = visible half of the cycle). The app
    /// flips it on a timer; only meaningful when `cursor_blink` is on.
    pub cursor_blink_visible: bool,
}

impl TerminalAppearance {
    pub fn from_config_and_tokens(config: &AppConfig, tokens: ThemeTokens) -> Self {
        let font_size = AppConfig::clamp_font_size(config.font_size);
        let (cell_width, cell_height) = cell_metrics_for_font_size(font_size);
        Self {
            font_family: resolve_font_family(&config.font_family),
            font_size,
            cell_width,
            cell_height,
            tokens,
            density: DensityMetrics::for_density(config.block_density),
            always_show_block_actions: config.always_show_block_actions,
            cursor_style: config.cursor_style,
            cursor_blink: config.cursor_blink,
            cursor_blink_visible: true,
        }
    }

    #[cfg(test)]
    pub fn from_config(config: &AppConfig) -> Self {
        let tokens = if config.theme.as_str() == orbit_core::LIGHT_THEME_ID {
            theme::LIGHT
        } else {
            theme::DARK
        };
        Self::from_config_and_tokens(config, tokens)
    }

    pub fn font_for_style(self, bold: bool, italic: bool) -> Font {
        Font {
            family: self.font_family,
            weight: if bold { Weight::Bold } else { Weight::Normal },
            stretch: Stretch::Normal,
            style: if italic { Style::Italic } else { Style::Normal },
        }
    }

    pub fn palette(self) -> TerminalPalette {
        self.tokens.terminal_palette
    }
}

impl Default for TerminalAppearance {
    fn default() -> Self {
        Self::from_config_and_tokens(&AppConfig::default(), theme::DARK)
    }
}

/// Newest lines kept when a session's scrollback is saved for the next launch.
const SAVED_SCROLLBACK_LINES: usize = 3000;

/// Per-session terminal state combining the `alacritty_terminal` emulator, semantic
/// OSC 133 [`BlockTracker`], and a cached canvas layer.
pub struct TerminalSession {
    pub session_id: SessionId,
    emulator: TerminalEmulator,
    blocks: BlockTracker,
    expanded_blocks: HashSet<BlockId>,
    /// Block focused by explicit navigation (Ctrl+Up/Down, gutter click, "Mais"). New blocks
    /// are auto-selected by the tracker, so selection alone does not show block actions.
    focused_block: Option<BlockId>,
    search: Option<TerminalSearch>,
    cache: canvas::Cache,
    /// Última vez que a sessão recebeu saída do PTY.
    last_output: Instant,
}

impl TerminalSession {
    pub fn new(
        session_id: SessionId,
        cols: u16,
        rows: u16,
        appearance: &TerminalAppearance,
    ) -> Self {
        let mut emulator = TerminalEmulator::new(cols, rows, DEFAULT_SCROLLBACK);
        emulator.set_cell_metrics(appearance.cell_width, appearance.cell_height);
        emulator.set_palette(appearance.palette());
        Self {
            session_id,
            emulator,
            blocks: BlockTracker::new(),
            expanded_blocks: HashSet::new(),
            focused_block: None,
            search: None,
            cache: canvas::Cache::new(),
            last_output: Instant::now(),
        }
    }

    /// Compacta o histórico antigo se a sessão está parada há tempo suficiente.
    /// A busca aberta guarda posições na grade, então nada é compactado com ela.
    pub fn compact_if_idle(&mut self, now: Instant) -> Option<orbit_term::CompactReport> {
        if self.search.is_some() || now.duration_since(self.last_output) < compact_idle_after() {
            return None;
        }
        let report = self.blocks.compact_history(
            &mut self.emulator,
            COMPACT_KEEP_LINES,
            COMPACT_MIN_LINES,
        )?;
        self.cache.clear();
        Some(report)
    }

    pub fn apply_appearance(&mut self, appearance: &TerminalAppearance) {
        self.emulator
            .set_cell_metrics(appearance.cell_width, appearance.cell_height);
        self.emulator.set_palette(appearance.palette());
        self.cache.clear();
    }

    pub fn restore_blocks(&mut self, blocks: Vec<CommandBlock>) {
        self.blocks.restore_blocks(blocks);
        self.expanded_blocks.clear();
        self.cache.clear();
    }

    /// Screen and history above the prompt, ready to save (see `restore_scrollback`).
    pub fn saved_scrollback(&self) -> Option<String> {
        self.emulator.scrollback_ansi(SAVED_SCROLLBACK_LINES)
    }

    /// Shows a session's saved screen above the new shell, followed by a dim divider.
    pub fn restore_scrollback(&mut self, saved: &str, divider: &str) {
        let _ = self.feed(saved.as_bytes());
        let _ = self.feed(format!("\x1b[0;2m{divider}\x1b[0m\r\n").as_bytes());
    }

    pub fn emulator(&self) -> &TerminalEmulator {
        &self.emulator
    }

    pub fn blocks(&self) -> &BlockTracker {
        &self.blocks
    }

    /// Current `OSC 9;4` command progress, if the running program reported one.
    pub fn progress(&self) -> Option<CommandProgress> {
        self.blocks.progress()
    }

    pub fn is_block_expanded(&self, block_id: BlockId) -> bool {
        self.expanded_blocks.contains(&block_id)
    }

    pub fn toggle_block_expanded(&mut self, block_id: BlockId) -> bool {
        if self.expanded_blocks.contains(&block_id) {
            self.expanded_blocks.remove(&block_id);
            self.cache.clear();
            false
        } else {
            self.expanded_blocks.insert(block_id);
            self.cache.clear();
            true
        }
    }

    pub fn cache(&self) -> &canvas::Cache {
        &self.cache
    }

    pub fn is_alt_screen(&self) -> bool {
        self.emulator.is_alt_screen()
    }

    pub fn invalidate_cache(&mut self) {
        self.cache.clear();
    }

    /// Feed raw PTY bytes in exact lockstep with OSC 133 block tracking and invalidate the render cache.
    pub fn feed(&mut self, bytes: &[u8]) -> BlockFeedResult {
        if bytes.is_empty() {
            return BlockFeedResult::default();
        }
        let result = self.blocks.feed(&mut self.emulator, bytes);
        self.last_output = Instant::now();
        self.search_on_output();
        self.cache.clear();
        result
    }

    /// Feed a batch of PTY chunks, stamping each OSC 133 marker with the time its chunk was
    /// read from the PTY (not the time the UI got around to draining the batch).
    pub fn feed_chunks(&mut self, chunks: &[(DateTime<Utc>, Vec<u8>)]) -> BlockFeedResult {
        let mut merged = BlockFeedResult::default();
        for (at, bytes) in chunks {
            if bytes.is_empty() {
                continue;
            }
            let r = self.blocks.feed_at(&mut self.emulator, bytes, *at);
            merged.term_events.extend(r.term_events);
            merged.blocks_changed |= r.blocks_changed;
            merged.block_finished |= r.block_finished;
            if r.cwd_changed.is_some() {
                merged.cwd_changed = r.cwd_changed;
            }
        }
        self.last_output = Instant::now();
        self.search_on_output();
        self.cache.clear();
        merged
    }

    // --- Busca no scrollback -------------------------------------------------------------

    pub fn search(&self) -> Option<&TerminalSearch> {
        self.search.as_ref()
    }

    /// Abre a barra de busca (ou so devolve `false` se ja estava aberta).
    pub fn open_search(&mut self) -> bool {
        if self.search.is_some() {
            return false;
        }
        self.search = Some(TerminalSearch::open(&self.emulator));
        self.cache.clear();
        true
    }

    /// Fecha a barra e devolve o viewport a posicao de scroll de quando foi aberta.
    pub fn close_search(&mut self) {
        if let Some(search) = self.search.take() {
            for block_id in &search.auto_expanded {
                self.expanded_blocks.remove(block_id);
            }
            let saved = search.saved_offset();
            if saved == 0 {
                self.emulator.scroll_to_bottom();
            } else {
                let target = saved.min(self.emulator.history_size()) as i32;
                let delta = target - self.emulator.display_offset() as i32;
                if delta != 0 {
                    self.emulator.scroll_display(Scroll::Delta(delta));
                }
            }
            self.cache.clear();
        }
    }

    pub fn set_search_query(&mut self, query: String) {
        if let Some(search) = self.search.as_mut() {
            search.query = query;
            search.rescan(&self.emulator, false);
        }
        self.reveal_current_hit();
    }

    pub fn toggle_search_regex(&mut self) {
        if let Some(search) = self.search.as_mut() {
            search.options.regex = !search.options.regex;
            search.rescan(&self.emulator, false);
        }
        self.reveal_current_hit();
    }

    pub fn search_step(&mut self, forward: bool) {
        if let Some(search) = self.search.as_mut() {
            if search.is_stale() {
                search.rescan(&self.emulator, true);
            }
            search.step(forward);
        }
        self.reveal_current_hit();
    }

    /// Rola ate a ocorrencia atual e invalida o desenho. Se ela estiver dentro de uma saida
    /// recolhida no modo blocos, expande o bloco antes (e recolhe de novo ao fechar a busca).
    fn reveal_current_hit(&mut self) {
        if let Some(hit) = self.search.as_ref().and_then(|s| s.index.current()) {
            if let Some(block_id) = widget::collapsed_block_hiding(self, hit.abs_line) {
                self.expanded_blocks.insert(block_id);
                if let Some(search) = self.search.as_mut() {
                    search.auto_expanded.push(block_id);
                }
            }
            self.emulator.scroll_to_abs_line_centered(hit.abs_line);
        }
        self.cache.clear();
    }

    fn search_on_output(&mut self) {
        if let Some(search) = self.search.as_mut() {
            search.on_output(&self.emulator);
        }
    }

    /// Resize the emulator grid and invalidate cache only when size actually changed.
    pub fn resize(&mut self, cols: u16, rows: u16) -> bool {
        if self.emulator.resize(cols, rows) {
            self.cache.clear();
            true
        } else {
            false
        }
    }

    pub fn size(&self) -> GridSize {
        self.emulator.size()
    }

    pub fn set_focused(&mut self, focused: bool) {
        if self.emulator.set_focused(focused) {
            self.cache.clear();
        }
    }

    pub fn scroll_display(&mut self, scroll: Scroll) {
        if self.emulator.scroll_display(scroll) {
            self.cache.clear();
        }
    }

    pub fn scroll_to_bottom(&mut self) {
        if self.emulator.scroll_to_bottom() {
            self.cache.clear();
        }
    }

    /// Block that shows its actions without hover (keyboard focus).
    pub fn focused_block(&self) -> Option<BlockId> {
        self.focused_block
    }

    /// Drops keyboard block focus (e.g. when the user types into the shell).
    pub fn clear_block_focus(&mut self) {
        if self.focused_block.take().is_some() {
            self.cache.clear();
        }
    }

    fn focus_selected_block(&mut self) {
        self.focused_block = self.blocks.selected_block().map(|block| block.id);
    }

    pub fn select_prev_block(&mut self) -> bool {
        let Some(block) = self.blocks.select_prev() else {
            return false;
        };
        let id = block.id;
        self.focused_block = Some(id);
        if let Some(line) = block.prompt_start_line.or(block.output_start_line) {
            self.emulator.scroll_to_abs_line(line);
        }
        self.cache.clear();
        true
    }

    pub fn select_next_block(&mut self) -> bool {
        let Some(block) = self.blocks.select_next() else {
            return false;
        };
        let id = block.id;
        self.focused_block = Some(id);
        if let Some(line) = block.prompt_start_line.or(block.output_start_line) {
            self.emulator.scroll_to_abs_line(line);
        }
        self.cache.clear();
        true
    }

    pub fn select_block_at_abs_line(&mut self, abs_line: i64) -> bool {
        let cursor_abs = self.emulator.cursor_abs_line();
        let changed = self.blocks.select_at_abs_line(abs_line, cursor_abs);
        self.focus_selected_block();
        self.cache.clear();
        changed
    }

    pub fn has_running_block(&self) -> bool {
        self.blocks
            .blocks()
            .iter()
            .any(|block| block.status == orbit_core::BlockStatus::Running)
    }

    pub fn select_block_by_id(&mut self, block_id: BlockId) -> bool {
        let cursor_abs = self.emulator.cursor_abs_line();
        let Some(block) = self.blocks.block_by_id(block_id) else {
            return false;
        };
        let (start, _) = orbit_term::block_visual_span(block, cursor_abs);
        self.select_block_at_abs_line(start)
    }

    pub fn block_command(&self, block_id: BlockId) -> Option<String> {
        self.blocks.block_by_id(block_id).map(|b| b.command.clone())
    }

    /// Markdown do bloco (legenda + cerca console); devolve também quantos segredos foram mascarados.
    pub fn block_markdown(&self, block_id: BlockId, mask: bool) -> Option<(String, usize)> {
        let block = self.blocks.block_by_id(block_id)?;
        let output = self.blocks.extract_block_output(&self.emulator, block);
        Some(crate::block_markdown::block_markdown(
            &block.command,
            block.cwd.as_deref(),
            &block.format_duration(chrono::Utc::now()),
            block.exit_code,
            &output,
            mask,
        ))
    }

    pub fn extract_block_output(&self, block_id: BlockId) -> Option<String> {
        let block = self.blocks.block_by_id(block_id)?;
        Some(self.blocks.extract_block_output(&self.emulator, block))
    }

    pub fn start_selection(&mut self, col: usize, row: usize, side: Side, ty: SelectionType) {
        self.emulator.start_selection(col, row, side, ty);
        self.cache.clear();
    }

    pub fn update_selection(&mut self, col: usize, row: usize, side: Side) {
        if self.emulator.update_selection(col, row, side) {
            self.cache.clear();
        }
    }

    pub fn clear_selection(&mut self) {
        if self.emulator.clear_selection() {
            self.cache.clear();
        }
    }

    pub fn selection_text(&self) -> Option<String> {
        self.emulator.selection_text()
    }

    pub fn clear(&mut self) {
        self.emulator.clear_screen_and_scrollback();
        self.blocks.clear();
        self.expanded_blocks.clear();
        self.cache.clear();
    }
}

#[cfg(test)]
mod search_session_tests {
    use super::*;
    use std::time::Instant;

    fn session_with_long_block(lines: usize) -> TerminalSession {
        let mut s = TerminalSession::new(SessionId::nil(), 100, 30, &TerminalAppearance::default());
        let mut out =
            String::from("\x1b]133;A\x07$ \x1b]133;B\x07gera\r\n\x1b]133;E;gera\x07\x1b]133;C\x07");
        for i in 0..lines {
            if i == 40 {
                out.push_str("AGULHA escondida\r\n");
            }
            out.push_str(&format!("saida linha {i} preenchimento\r\n"));
        }
        out.push_str("\x1b]133;D;0\x07\x1b]133;A\x07$ ");
        s.feed(out.as_bytes());
        s
    }

    #[test]
    fn navigating_into_collapsed_block_expands_it_and_close_restores() {
        let mut s = session_with_long_block(6000);
        let block_id = s.blocks().blocks()[0].id;
        assert!(!s.is_block_expanded(block_id));
        let offset_before = s.emulator().display_offset();
        s.open_search();
        s.set_search_query("agulha".into());
        let hit = s
            .search()
            .and_then(|x| x.index.current())
            .expect("ocorrencia");
        assert!(
            s.is_block_expanded(block_id),
            "bloco recolhido deve expandir"
        );
        let (top, bottom) = s.emulator().viewport_abs_line_range();
        assert!(
            hit.abs_line >= top && hit.abs_line < bottom,
            "linha da ocorrencia visivel"
        );
        s.close_search();
        assert!(!s.is_block_expanded(block_id), "fechar recolhe de novo");
        assert_eq!(s.emulator().display_offset(), offset_before);
    }

    #[test]
    fn query_to_scrolled_match_5k_lines_back_is_under_100ms() {
        let mut s = session_with_long_block(5200);
        s.open_search();
        let t = Instant::now();
        s.set_search_query("agulha".into());
        s.search_step(true);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "consulta + navegacao + rolagem ({} linhas): {ms:.1} ms",
            s.emulator().history_size()
        );
        let hit = s.search().and_then(|x| x.index.current()).unwrap();
        let (top, bottom) = s.emulator().viewport_abs_line_range();
        assert!(hit.abs_line >= top && hit.abs_line < bottom);
        let limit = if cfg!(debug_assertions) { 400.0 } else { 100.0 };
        assert!(ms < limit, "demorou {ms} ms");
    }
}

#[cfg(test)]
mod progress_tests {
    use super::*;

    fn visual(state: ProgressState, percent: Option<u8>) -> (f32, Color) {
        progress_visual(&theme::DARK, CommandProgress { state, percent })
    }

    #[test]
    fn progress_visual_maps_states_to_fraction_colour_and_opacity() {
        let t = theme::DARK;
        assert_eq!(visual(ProgressState::Normal, Some(40)), (0.4, t.accent));
        assert_eq!(visual(ProgressState::Normal, None).0, 0.0);
        let (f, c) = visual(ProgressState::Error, Some(75));
        assert_eq!((f, c), (0.75, t.danger));
        let (f, c) = visual(ProgressState::Paused, Some(50));
        assert_eq!(f, 0.5);
        assert!(c.a < t.accent.a);
        let (f, c) = visual(ProgressState::Indeterminate, None);
        assert_eq!(f, PROGRESS_INDETERMINATE_FRACTION);
        assert!(c.a < t.accent.a);
    }

    #[test]
    fn session_exposes_progress_and_clears_it() {
        let mut s = TerminalSession::new(SessionId::nil(), 80, 24, &TerminalAppearance::default());
        assert!(s.progress().is_none());
        s.feed(b"\x1b]9;4;1;40\x07");
        assert_eq!(s.progress().unwrap().percent, Some(40));
        s.feed(b"\x1b]9;4;0\x07");
        assert!(s.progress().is_none());
    }
}
