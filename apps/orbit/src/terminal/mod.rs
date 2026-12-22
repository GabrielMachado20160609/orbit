pub mod fix_prompt;
pub mod input;
pub mod kitty;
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
use orbit_core::quick_select::{QuickMatch, QuickSelectPlan};
use orbit_core::LinkDetector;
use orbit_core::{
    AppConfig, BlockId, CommandBlock, SessionId, TerminalCursorStyle, DEFAULT_FONT_FAMILY,
};
use orbit_term::{encode_key, TermKey, TermMode, TermModifiers};
use orbit_term::{
    BlockFeedResult, BlockTracker, CommandProgress, GridSize, ProgressState, Scroll, SelectionType,
    Side, TermEvent, TerminalEmulator, TerminalPalette,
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
    /// Pin the command of the block at the top of the viewport while its output scrolls.
    pub sticky_command_header: bool,
    /// Draw the context chips (folder and Git branch) at the right of the prompt.
    pub prompt_chips: bool,
    /// Draw dots over tokens, passwords and URL credentials found in the visible rows.
    pub hide_secrets: bool,
    /// Preferred cursor shape; a program may override it via DECSCUSR.
    pub cursor_style: TerminalCursorStyle,
    /// Blink the cursor while the pane is focused.
    pub cursor_blink: bool,
    /// Current blink phase (`true` = visible half of the cycle). The app
    /// flips it on a timer; only meaningful when `cursor_blink` is on.
    pub cursor_blink_visible: bool,
    /// Honor the Kitty keyboard protocol when a program asks for it.
    pub kitty_keyboard: bool,
    /// Desenha as ligaduras da fonte (`=>`, `!=`, `->`) nas linhas do terminal.
    pub ligatures: bool,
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
            sticky_command_header: config.sticky_command_header,
            prompt_chips: config.prompt_chips,
            hide_secrets: config.hide_secrets_on_screen,
            cursor_style: config.cursor_style,
            cursor_blink: config.cursor_blink,
            cursor_blink_visible: true,
            kitty_keyboard: config.kitty_keyboard,
            ligatures: config.font_ligatures,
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
struct GraphicsSnapshot {
    alt: bool,
    history: usize,
    fingerprint: Option<Vec<(i64, u64)>>,
}

fn merge_feed_result(into: &mut BlockFeedResult, r: BlockFeedResult) {
    into.term_events.extend(r.term_events);
    into.blocks_changed |= r.blocks_changed;
    into.block_finished |= r.block_finished;
    if r.cwd_changed.is_some() {
        into.cwd_changed = r.cwd_changed;
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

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
    /// Pedido de senha/confirmacao parado na linha do cursor ("aguardando você").
    credential_prompt: orbit_core::CredentialPromptTracker,
    cache: canvas::Cache,
    /// Última vez que a sessão recebeu saída do PTY.
    last_output: Instant,
    apc: kitty::ApcFilter,
    graphics: kitty::KittyGraphics,
    /// Seleção rápida por teclado aberta (Ctrl+Shift+Space): rótulos sobre os alvos visíveis.
    quick_select: Option<QuickSelectState>,
    /// Gray text drawn after the cursor at the prompt; `→` types it.
    ghost_suggestion: Option<String>,
    /// Chips de contexto (pasta e branch do Git) à direita do prompt.
    prompt_chips: Vec<PromptChip>,
}

/// Um chip de contexto desenhado na linha do prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptChip {
    pub text: String,
}

/// Rótulos da seleção rápida e as letras já digitadas.
#[derive(Debug, Clone, Default)]
pub struct QuickSelectState {
    pub plan: QuickSelectPlan,
    pub typed: String,
}

/// O que uma letra digitada na seleção rápida decidiu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickSelectStep {
    /// Rótulo completo: texto escolhido (a seleção já fechou).
    Picked(String),
    /// Começo de um rótulo de duas letras: espera a próxima.
    Pending,
    /// Nenhum rótulo começa assim: a letra é ignorada.
    Ignored,
}

/// Linhas de historico (nao vazias) usadas para medir quanto o grid rolou com o historico cheio.
const SCROLL_FINGERPRINT_LINES: usize = 8;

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
        emulator.set_kitty_keyboard(appearance.kitty_keyboard);
        Self {
            session_id,
            emulator,
            blocks: BlockTracker::new(),
            expanded_blocks: HashSet::new(),
            focused_block: None,
            search: None,
            credential_prompt: orbit_core::CredentialPromptTracker::default(),
            cache: canvas::Cache::new(),
            last_output: Instant::now(),
            apc: kitty::ApcFilter::default(),
            graphics: kitty::KittyGraphics::default(),
            quick_select: None,
            ghost_suggestion: None,
            prompt_chips: Vec::new(),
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
        // As linhas mais antigas saíram da grade: as imagens do histórico sobem junto.
        self.graphics.shift_placements(report.lines as i64);
        self.cache.clear();
        Some(report)
    }

    pub fn apply_appearance(&mut self, appearance: &TerminalAppearance) {
        self.emulator
            .set_cell_metrics(appearance.cell_width, appearance.cell_height);
        self.emulator.set_palette(appearance.palette());
        self.emulator.set_kitty_keyboard(appearance.kitty_keyboard);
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
        let result = self.feed_filtered(bytes, None);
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
            let r = self.feed_filtered(bytes, Some(*at));
            merge_feed_result(&mut merged, r);
        }
        self.last_output = Instant::now();
        self.search_on_output();
        self.cache.clear();
        merged
    }

    /// Reavalia a linha do cursor depois de uma saida. Devolve `true` quando um pedido de
    /// senha ou confirmacao acabou de aparecer. Na tela alternativa (TUIs) nada e detectado.
    pub fn observe_credential_prompt(&mut self, now: DateTime<Utc>) -> bool {
        if self.emulator.is_alt_screen() {
            self.credential_prompt.clear();
            return false;
        }
        let line = self.emulator.cursor_abs_line();
        let text = self.cursor_line_text();
        self.credential_prompt.observe(line, &text, now)
    }

    /// Texto da linha do cursor, inteira mesmo quando quebrou por largura.
    fn cursor_line_text(&self) -> String {
        let line = self.emulator.cursor_abs_line();
        let own = self
            .emulator
            .extract_lines_text(line, 0, line + 1)
            .unwrap_or_default();
        if own.trim().is_empty() {
            return String::new();
        }
        // Junta a linha anterior quando o prompt quebrou por largura (soft wrap).
        self.emulator
            .extract_lines_text(line - 1, 0, line + 1)
            .map(|t| t.rsplit('\n').next().unwrap_or_default().to_string())
            .unwrap_or(own)
    }

    /// O usuario digitou nesta sessao: o pedido ativo deixa de aguardar.
    pub fn acknowledge_credential_prompt(&mut self) {
        self.credential_prompt.on_user_input();
    }

    /// Pedido de senha/confirmacao que aguarda o usuario, se houver.
    pub fn credential_prompt(&self) -> Option<&orbit_core::ActiveCredentialPrompt> {
        self.credential_prompt.active()
    }

    /// Imagens inline (protocolo Kitty graphics) desta sessao.
    pub fn graphics(&self) -> &kitty::KittyGraphics {
        &self.graphics
    }

    /// Alimenta o emulador (com o rastreio de blocos) e ajusta as imagens ao que mudou.
    fn feed_raw(&mut self, bytes: &[u8], at: Option<DateTime<Utc>>) -> BlockFeedResult {
        let before = self.graphics_snapshot();
        let result = match at {
            Some(at) => self.blocks.feed_at(&mut self.emulator, bytes, at),
            None => self.blocks.feed(&mut self.emulator, bytes),
        };
        self.sync_graphics(before, bytes);
        result
    }

    /// Separa os comandos de imagem (APC `G`) e alimenta o resto em ordem, para que cada
    /// imagem caia na posicao do cursor no ponto exato da saida.
    fn feed_filtered(&mut self, bytes: &[u8], at: Option<DateTime<Utc>>) -> BlockFeedResult {
        if self.apc.is_plain(bytes) {
            self.feed_raw(bytes, at)
        } else {
            let mut result = BlockFeedResult::default();
            for piece in self.apc.split(bytes) {
                match piece {
                    kitty::Piece::Bytes(chunk) => {
                        let r = self.feed_raw(&chunk, at);
                        merge_feed_result(&mut result, r);
                    }
                    kitty::Piece::Graphics(body) => self.handle_graphics(&body, at, &mut result),
                }
            }
            result
        }
    }

    fn handle_graphics(
        &mut self,
        body: &[u8],
        at: Option<DateTime<Utc>>,
        result: &mut BlockFeedResult,
    ) {
        let outcome = self.graphics.handle(body, self.emulator.cell_size());
        if let Some(reply) = outcome.reply {
            result.term_events.push(TermEvent::PtyWrite(reply));
        }
        let alt = self.emulator.is_alt_screen();
        let cursor = (
            self.emulator.cursor_abs_line(),
            self.emulator.cursor_column(),
        );
        if let Some(request) = outcome.delete {
            self.graphics.apply_delete(request, cursor, alt);
        }
        if let Some(place) = outcome.place {
            self.graphics.add_placement(kitty::Placement {
                image_id: place.image_id,
                placement_id: place.placement_id,
                abs_line: cursor.0,
                col: cursor.1,
                cols: place.cols,
                rows: place.rows,
                width: place.width,
                height: place.height,
                alt_screen: alt,
            });
            if place.move_cursor {
                // Como no kitty: o cursor vai para depois da imagem, na ultima linha dela.
                let mut seq = "\n".repeat(place.rows.saturating_sub(1) as usize);
                seq.push_str(&format!("\x1b[{}C", place.cols));
                let r = self.feed_raw(seq.as_bytes(), at);
                merge_feed_result(result, r);
            }
        }
    }

    fn graphics_snapshot(&self) -> Option<GraphicsSnapshot> {
        if self.graphics.placements().is_empty() {
            return None;
        }
        let alt = self.emulator.is_alt_screen();
        let history = self.emulator.history_size();
        // Com o historico cheio as linhas absolutas param de crescer: guarda algumas linhas do
        // fim do historico para medir quanto o grid rolou.
        let fingerprint = if !alt && history >= DEFAULT_SCROLLBACK {
            let mut lines = Vec::new();
            let mut abs = history as i64 - 1;
            while abs >= 0 && lines.len() < SCROLL_FINGERPRINT_LINES {
                if self.emulator.line_has_content_from(abs, 0) {
                    if let Some(hash) = self.emulator.line_hash(abs) {
                        lines.push((abs, hash));
                    }
                }
                abs -= 1;
                if history as i64 - abs > 256 {
                    break;
                }
            }
            Some(lines)
        } else {
            None
        };
        Some(GraphicsSnapshot {
            alt,
            history,
            fingerprint,
        })
    }

    /// Mantem os posicionamentos coerentes depois de alimentar o emulador: limpeza de tela,
    /// historico apagado, troca de tela alternativa e rolagem com o historico cheio.
    fn sync_graphics(&mut self, before: Option<GraphicsSnapshot>, bytes: &[u8]) {
        let Some(before) = before else {
            return;
        };
        let alt = self.emulator.is_alt_screen();
        let history = self.emulator.history_size();
        let mut changed = false;
        if before.alt != alt {
            changed |= self.graphics.retain_placements(|p| !p.alt_screen);
        }
        if !alt && !before.alt {
            if history < before.history || contains(bytes, b"\x1b[3J") {
                changed |= self.graphics.retain_placements(|p| p.alt_screen);
            } else if let Some(fingerprint) = before.fingerprint {
                let max_shift = bytes.iter().filter(|&&b| b == b'\n').count()
                    + bytes.len() / usize::from(self.emulator.size().cols).max(1)
                    + 1;
                match self.scroll_shift(&fingerprint, max_shift) {
                    Some(0) => {}
                    Some(shift) => {
                        let shift = shift as i64;
                        self.graphics.shift_placements(shift);
                        changed = true;
                    }
                    None => changed |= self.graphics.retain_placements(|p| p.alt_screen),
                }
            }
        }
        if contains(bytes, b"\x1b[2J") {
            // Limpar a tela apaga as imagens que estavam nela.
            let top = self.emulator.history_size() as i64;
            changed |= self.graphics.retain_placements(|p| {
                p.alt_screen != alt || p.abs_line + i64::from(p.rows) <= top
            });
        }
        if changed {
            self.cache.clear();
        }
    }

    /// Quantas linhas o conteudo subiu desde `fingerprint` (historico cheio). `None` quando
    /// nao da para saber com seguranca.
    fn scroll_shift(&self, fingerprint: &[(i64, u64)], max_shift: usize) -> Option<usize> {
        if fingerprint.is_empty() {
            return None;
        }
        (0..=max_shift).find(|&k| {
            fingerprint
                .iter()
                .all(|(abs, hash)| self.emulator.line_hash(abs - k as i64) == Some(*hash))
        })
    }

    // --- Seleção rápida por teclado -------------------------------------------------------

    pub fn quick_select(&self) -> Option<&QuickSelectState> {
        self.quick_select.as_ref()
    }

    /// Abre a seleção rápida com os alvos das linhas visíveis (`hidden[row]` marca linhas que
    /// não aparecem, como saídas recolhidas no modo blocos). Devolve `false` sem alvos.
    pub fn open_quick_select(&mut self, detector: &LinkDetector, hidden: &[bool]) -> bool {
        let rows: Vec<(i64, String)> = (0..usize::from(self.emulator.size().rows))
            .filter(|row| !hidden.get(*row).copied().unwrap_or(false))
            .map(|row| {
                let text = self.emulator.visible_line_text(row).replace('\0', " ");
                (self.emulator.viewport_row_to_abs_line(row), text)
            })
            .collect();
        let plan = QuickSelectPlan::build(&rows, detector);
        if plan.is_empty() {
            return false;
        }
        self.quick_select = Some(QuickSelectState {
            plan,
            typed: String::new(),
        });
        self.cache.clear();
        true
    }

    pub fn close_quick_select(&mut self) {
        if self.quick_select.take().is_some() {
            self.cache.clear();
        }
    }

    /// Recebe uma letra do rótulo. Fecha a seleção quando um rótulo é completado.
    pub fn quick_select_type(&mut self, c: char) -> QuickSelectStep {
        let Some(state) = self.quick_select.as_mut() else {
            return QuickSelectStep::Ignored;
        };
        let mut typed = state.typed.clone();
        typed.push(c.to_ascii_lowercase());
        match state.plan.resolve(&typed) {
            QuickMatch::Exact(i) => {
                let text = state.plan.entries[i].text.clone();
                self.close_quick_select();
                QuickSelectStep::Picked(text)
            }
            QuickMatch::Prefix => {
                state.typed = typed;
                self.cache.clear();
                QuickSelectStep::Pending
            }
            QuickMatch::None => QuickSelectStep::Ignored,
        }
    }

    /// Apaga a última letra digitada; devolve `false` se não havia nenhuma.
    pub fn quick_select_backspace(&mut self) -> bool {
        let Some(state) = self.quick_select.as_mut() else {
            return false;
        };
        if state.typed.pop().is_none() {
            return false;
        }
        self.cache.clear();
        true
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
            // As colunas mudam com o reflow; os rótulos deixariam de cair nos alvos.
            self.quick_select = None;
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

    /// Marca ou desmarca o bloco como favorito. Devolve o novo estado.
    pub fn toggle_block_bookmark(&mut self, block_id: BlockId) -> Option<bool> {
        let state = self.blocks.toggle_bookmark(block_id)?;
        self.cache.clear();
        Some(state)
    }

    /// Seleciona o proximo bloco favorito (`older` = para cima) e rola ate ele.
    pub fn select_bookmarked_block(&mut self, older: bool) -> bool {
        let Some(block) = self.blocks.select_bookmarked(older) else {
            return false;
        };
        let id = block.id;
        let line = block
            .prompt_start_line
            .or(block.command_start_line)
            .or(block.output_start_line);
        self.focused_block = Some(id);
        if let Some(line) = line {
            self.emulator.scroll_to_abs_line(line);
        }
        self.cache.clear();
        true
    }

    /// Scroll back so the header of `block_id` shows again (sticky command header click).
    pub fn scroll_to_block_start(&mut self, block_id: BlockId) -> bool {
        let Some(block) = self.blocks.block_by_id(block_id) else {
            return false;
        };
        let Some(line) = block
            .prompt_start_line
            .or(block.command_start_line)
            .or(block.output_start_line)
        else {
            return false;
        };
        let moved = self.emulator.scroll_to_abs_line(line);
        if moved {
            self.cache.clear();
        }
        moved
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

    /// Text typed at the active prompt (OSC 133 `B` seen, nothing running), or `None`
    /// when there is no prompt waiting for input (alternate screen, command running).
    pub fn prompt_input_text(&self) -> Option<String> {
        if self.is_alt_screen() || self.has_running_block() {
            return None;
        }
        let start = self.blocks.prompt_input_start()?;
        let cursor_line = self.emulator.cursor_abs_line();
        if cursor_line < start.0 {
            return None;
        }
        let text = self.emulator.extract_inline_range(
            start.0,
            start.1,
            cursor_line,
            usize::from(self.size().cols),
        );
        Some(text.trim_end().to_string())
    }

    /// What was typed at the prompt, when the cursor sits at the end of it (nothing typed
    /// after the cursor) and the view is not scrolled back. `None` otherwise.
    pub fn prompt_input_at_end(&self) -> Option<String> {
        if self.is_alt_screen() || self.has_running_block() || self.emulator.display_offset() != 0 {
            return None;
        }
        let start = self.blocks.prompt_input_start()?;
        let cursor_line = self.emulator.cursor_abs_line();
        let cursor_col = self.emulator.cursor_column();
        // Only a single-line input: wrapped input is left alone.
        if cursor_line != start.0 || cursor_col < start.1 {
            return None;
        }
        let cols = usize::from(self.size().cols);
        let after = self
            .emulator
            .extract_inline_range(cursor_line, cursor_col, cursor_line, cols);
        if !after.trim().is_empty() {
            return None;
        }
        let typed = self
            .emulator
            .extract_inline_range(start.0, start.1, cursor_line, cursor_col);
        // The grid read trims spaces; put back the ones typed before the cursor.
        let width = cursor_col - start.1;
        let trailing = width.saturating_sub(typed.chars().count());
        Some(format!("{typed}{}", " ".repeat(trailing)))
    }

    /// What was typed at the prompt up to the cursor; a shell prediction drawn after it does
    /// not count. `None` when no prompt waits for input.
    pub fn typed_before_cursor(&self) -> Option<String> {
        if self.is_alt_screen() || self.has_running_block() {
            return None;
        }
        let start = self.blocks.prompt_input_start()?;
        Some(self.emulator.extract_inline_range(
            start.0,
            start.1,
            self.emulator.cursor_abs_line(),
            self.emulator.cursor_column(),
        ))
    }

    /// The cursor line asks for a password or passphrase, whether or not someone already
    /// started typing it.
    pub fn at_password_prompt(&self) -> bool {
        use orbit_core::credential_prompt::{detect_credential_prompt, CredentialPromptKind};
        !self.is_alt_screen()
            && matches!(
                detect_credential_prompt(&self.cursor_line_text()),
                Some(CredentialPromptKind::Password | CredentialPromptKind::Passphrase)
            )
    }

    pub fn ghost_suggestion(&self) -> Option<&str> {
        self.ghost_suggestion.as_deref()
    }

    pub fn set_ghost_suggestion(&mut self, ghost: Option<String>) {
        if self.ghost_suggestion != ghost {
            self.ghost_suggestion = ghost;
            self.cache.clear();
        }
    }

    /// Arrow-key bytes that move the shell cursor to the clicked cell of the
    /// active prompt input (OSC 133 `B` seen, command not submitted yet), or
    /// `None` when the click is not on the prompt: alternate screen (vim,
    /// less), a command running, scrolled into history, or a line outside
    /// the input region. Clicking the prompt text before the input clamps to
    /// its start; clicking past the typed text lets the shell stop at the end.
    pub fn prompt_click_bytes(&self, col: usize, row: usize) -> Option<Vec<u8>> {
        if self.is_alt_screen()
            || self.emulator.display_offset() != 0
            || self.has_running_block()
            || self.emulator.mode().intersects(TermMode::MOUSE_MODE)
        {
            return None;
        }
        let start = self.blocks.prompt_input_start()?;
        let cursor = (
            self.emulator.cursor_abs_line(),
            self.emulator.cursor_column(),
        );
        let target = (self.emulator.viewport_row_to_abs_line(row), col);
        let steps = prompt_click_steps(start, cursor, target, usize::from(self.size().cols))?;
        if steps == 0 {
            return None;
        }
        let key = if steps < 0 {
            TermKey::ArrowLeft
        } else {
            TermKey::ArrowRight
        };
        let one = encode_key(&key, TermModifiers::NONE, None, self.emulator.mode())?;
        Some(one.repeat(steps.unsigned_abs() as usize))
    }

    pub fn prompt_chips(&self) -> &[PromptChip] {
        &self.prompt_chips
    }

    /// Troca os chips do prompt; redesenha só quando mudaram.
    pub fn set_prompt_chips(&mut self, chips: Vec<PromptChip>) {
        if self.prompt_chips != chips {
            self.prompt_chips = chips;
            self.cache.clear();
        }
    }

    /// Linha da tela (viewport) onde o usuário digita o comando, enquanto o prompt está
    /// ativo: sem comando rodando, fora da tela alternativa e sem rolar para o histórico.
    pub fn prompt_cursor_row(&self) -> Option<usize> {
        if self.is_alt_screen()
            || self.emulator.display_offset() != 0
            || self.has_running_block()
            || self.blocks.prompt_input_start().is_none()
        {
            return None;
        }
        let (top, bottom) = self.emulator.viewport_abs_line_range();
        let line = self.emulator.cursor_abs_line();
        (line >= top && line < bottom).then(|| (line - top) as usize)
    }

    pub fn clear(&mut self) {
        self.ghost_suggestion = None;
        self.emulator.clear_screen_and_scrollback();
        self.blocks.clear();
        self.expanded_blocks.clear();
        self.cache.clear();
    }
}

/// Signed arrow-key steps (negative = left) from `cursor` to the clicked
/// `target` cell, both `(absolute line, column)`, for a prompt input that
/// starts at `start`. `None` when the click is above the prompt or below the
/// cursor line (old output, empty space under the prompt). The target is
/// clamped to the input start, so clicking the prompt text itself moves to
/// the beginning. Wrapped input lines count `cols` cells each; wide
/// characters count as their cells, so the shell may land a step off there.
fn prompt_click_steps(
    start: (i64, usize),
    cursor: (i64, usize),
    target: (i64, usize),
    cols: usize,
) -> Option<i32> {
    if cols == 0 || target.0 < start.0 || target.0 > cursor.0 || cursor.0 < start.0 {
        return None;
    }
    let offset =
        |pos: (i64, usize)| (pos.0 - start.0) * cols as i64 + pos.1 as i64 - start.1 as i64;
    let cursor_offset = offset(cursor).max(0);
    let target_offset = offset(target).max(0);
    let steps = (target_offset - cursor_offset).clamp(-4096, 4096);
    Some(steps as i32)
}

#[cfg(test)]
mod prompt_click_tests {
    use super::*;

    fn session_at_prompt() -> TerminalSession {
        let mut s = TerminalSession::new(SessionId::nil(), 80, 24, &TerminalAppearance::default());
        // Prompt "$ " (input starts at column 2), typed "echo orbit", cursor at the end.
        s.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07echo orbit");
        s
    }

    #[test]
    fn steps_clamp_to_input_start_and_reject_lines_outside_the_prompt() {
        // Input starts at line 10, column 2; cursor after 10 typed cells.
        let start = (10, 2);
        let cursor = (10, 12);
        assert_eq!(prompt_click_steps(start, cursor, (10, 7), 80), Some(-5));
        assert_eq!(prompt_click_steps(start, cursor, (10, 0), 80), Some(-10));
        assert_eq!(prompt_click_steps(start, cursor, (10, 20), 80), Some(8));
        assert_eq!(prompt_click_steps(start, cursor, (9, 7), 80), None);
        assert_eq!(prompt_click_steps(start, cursor, (11, 7), 80), None);
        // Wrapped input: cursor on the second row, click back on the first.
        assert_eq!(
            prompt_click_steps((10, 2), (11, 5), (10, 12), 80),
            Some(-73)
        );
    }

    #[test]
    fn click_on_active_prompt_moves_cursor_with_arrows() {
        let s = session_at_prompt();
        // Click on the "o" of "orbit" (column 7): five steps left from column 12.
        assert_eq!(s.prompt_click_bytes(7, 0), Some(b"\x1b[D".repeat(5)));
        // Click on the prompt itself: back to the input start.
        assert_eq!(s.prompt_click_bytes(0, 0), Some(b"\x1b[D".repeat(10)));
        // Click below the prompt line or exactly on the cursor: nothing.
        assert_eq!(s.prompt_click_bytes(7, 3), None);
        assert_eq!(s.prompt_click_bytes(12, 0), None);
    }

    #[test]
    fn no_cursor_move_while_command_runs_or_on_alt_screen() {
        let mut running = session_at_prompt();
        running.feed(b"\r\n\x1b]133;E;echo orbit\x07\x1b]133;C\x07orbit\r\n");
        assert_eq!(running.prompt_click_bytes(7, 0), None);

        let mut alt = session_at_prompt();
        alt.feed(b"\x1b[?1049h");
        assert!(alt.is_alt_screen());
        assert_eq!(alt.prompt_click_bytes(7, 0), None);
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

#[cfg(test)]
mod kitty_session_tests {
    use super::*;
    use base64::Engine;

    fn session() -> TerminalSession {
        let appearance = TerminalAppearance {
            cell_width: 8.0,
            cell_height: 16.0,
            ..TerminalAppearance::default()
        };
        TerminalSession::new(SessionId::nil(), 40, 10, &appearance)
    }

    fn rgba_cmd(extra: &str, w: u32, h: u32) -> Vec<u8> {
        let data =
            base64::engine::general_purpose::STANDARD.encode(vec![200u8; (w * h * 4) as usize]);
        format!("\x1b_Ga=T,f=32,s={w},v={h}{extra};{data}\x1b\\").into_bytes()
    }

    #[test]
    fn image_is_placed_at_cursor_and_cursor_moves_past_it() {
        let mut s = session();
        s.feed(b"$ ver\r\n");
        let result = s.feed(&rgba_cmd(",i=4", 20, 40));
        assert_eq!(s.graphics().placements().len(), 1);
        let p = &s.graphics().placements()[0];
        assert_eq!((p.abs_line, p.col, p.cols, p.rows), (1, 0, 3, 3));
        assert_eq!(s.emulator().cursor_abs_line(), 3);
        assert_eq!(s.emulator().cursor_column(), 3);
        assert!(result
            .term_events
            .iter()
            .any(|e| matches!(e, TermEvent::PtyWrite(r) if r == b"\x1b_Gi=4;OK\x1b\\")));
        // O texto antes e depois da sequencia continua no grid.
        assert_eq!(s.emulator().visible_line_text(0), "$ ver");
    }

    #[test]
    fn sequence_split_between_reads_still_places_image() {
        let mut s = session();
        let bytes = rgba_cmd(",C=1", 8, 16);
        let (a, b) = bytes.split_at(5);
        s.feed(a);
        assert!(s.graphics().placements().is_empty());
        s.feed(b);
        assert_eq!(s.graphics().placements().len(), 1);
        // C=1: o cursor fica onde estava.
        assert_eq!(s.emulator().cursor_column(), 0);
        assert_eq!(s.emulator().visible_line_text(0), "");
    }

    #[test]
    fn clear_and_alt_screen_drop_images() {
        let mut s = session();
        s.feed(&rgba_cmd("", 8, 16));
        assert_eq!(s.graphics().placements().len(), 1);
        // Limpar a tela leva o conteudo (e a imagem) para o historico, como o texto.
        s.feed(b"\x1b[H\x1b[2J");
        let p = &s.graphics().placements()[0];
        assert!(p.abs_line + i64::from(p.rows) <= s.emulator().history_size() as i64);
        // `clear` apaga tambem o historico: a imagem sai.
        s.feed(b"\x1b[H\x1b[2J\x1b[3J");
        assert!(s.graphics().placements().is_empty());

        s.feed(b"\x1b[?1049h");
        s.feed(&rgba_cmd("", 8, 16));
        assert!(s.graphics().placements()[0].alt_screen);
        s.feed(b"\x1b[?1049l");
        assert!(s.graphics().placements().is_empty());
    }

    #[test]
    fn full_scrollback_shifts_images_with_the_content() {
        let mut s = session();
        let mut fill = String::new();
        for i in 0..(DEFAULT_SCROLLBACK + 20) {
            fill.push_str(&format!("linha {i}\r\n"));
        }
        s.feed(fill.as_bytes());
        assert_eq!(s.emulator().history_size(), DEFAULT_SCROLLBACK);
        s.feed(&rgba_cmd(",C=1", 8, 16));
        let placed = s.graphics().placements()[0].abs_line;
        s.feed(b"a\r\nb\r\nc\r\nd\r\ne\r\nf\r\ng\r\nh\r\ni\r\nj\r\nk\r\nl\r\n");
        assert_eq!(s.emulator().history_size(), DEFAULT_SCROLLBACK);
        let after = s.graphics().placements()[0].abs_line;
        assert_eq!(placed - after, 12);
    }

    #[test]
    fn compacting_idle_history_keeps_images_on_their_lines() {
        let mut s = session();
        let mut fill = String::new();
        for i in 0..5_000 {
            fill.push_str(&format!("linha {i}\r\n"));
        }
        s.feed(fill.as_bytes());
        s.feed(&rgba_cmd(",C=1", 8, 16));
        let placed = s.graphics().placements()[0].abs_line;
        let report = s
            .compact_if_idle(Instant::now() + Duration::from_secs(24 * 60 * 60))
            .expect("historico grande e ocioso compacta");
        let after = s.graphics().placements()[0].abs_line;
        assert_eq!(placed - after, report.lines as i64);
        assert_eq!(after, s.emulator().cursor_abs_line());
    }
}

#[cfg(test)]
mod quick_select_session_tests {
    use super::*;

    fn session_with(text: &str) -> TerminalSession {
        let mut s = TerminalSession::new(SessionId::nil(), 80, 10, &TerminalAppearance::default());
        s.feed(text.as_bytes());
        s
    }

    #[test]
    fn picking_a_label_returns_the_hash_and_closes() {
        let mut s = session_with("e06d611 primeiro\r\ne1f2d72 segundo\r\n$ ");
        assert!(s.open_quick_select(&LinkDetector::default(), &[]));
        let plan = s.quick_select().expect("aberta").plan.clone();
        // O alvo mais perto do prompt ganha o primeiro rótulo.
        assert_eq!(plan.entries[0].text, "e1f2d72");
        assert_eq!(s.quick_select_type('x'), QuickSelectStep::Ignored);
        assert!(s.quick_select().is_some());
        assert_eq!(
            s.quick_select_type('A'),
            QuickSelectStep::Picked("e1f2d72".to_string())
        );
        assert!(s.quick_select().is_none());
        assert_eq!(s.quick_select_type('a'), QuickSelectStep::Ignored);
    }

    #[test]
    fn nothing_to_select_keeps_it_closed_and_hidden_rows_are_skipped() {
        let mut s = session_with("so texto comum\r\n$ ");
        assert!(!s.open_quick_select(&LinkDetector::default(), &[]));
        assert!(s.quick_select().is_none());

        let mut s = session_with("e06d611 escondido\r\n$ ");
        assert!(!s.open_quick_select(&LinkDetector::default(), &[true]));
        assert!(s.open_quick_select(&LinkDetector::default(), &[false]));
    }

    #[test]
    fn two_letter_labels_wait_and_backspace_undoes() {
        // 30 hashes diferentes: mais alvos que letras, então alguns rótulos têm duas.
        let lines: String = (0..30)
            .map(|i| format!("{:07x}a {i}\r\n", 0x100_0000 + i))
            .collect();
        let mut s = TerminalSession::new(SessionId::nil(), 80, 40, &TerminalAppearance::default());
        s.feed(lines.as_bytes());
        assert!(s.open_quick_select(&LinkDetector::default(), &[]));
        let plan = s.quick_select().unwrap().plan.clone();
        let long = plan.entries.iter().find(|e| e.label.len() == 2).unwrap();
        let mut letters = long.label.chars();
        let first = letters.next().unwrap();
        assert_eq!(s.quick_select_type(first), QuickSelectStep::Pending);
        assert!(s.quick_select_backspace());
        assert!(!s.quick_select_backspace());
        assert_eq!(s.quick_select_type(first), QuickSelectStep::Pending);
        assert_eq!(
            s.quick_select_type(letters.next().unwrap()),
            QuickSelectStep::Picked(long.text.clone())
        );
    }

    #[test]
    fn resize_drops_the_labels() {
        let mut s = session_with("e06d611 x\r\n");
        assert!(s.open_quick_select(&LinkDetector::default(), &[]));
        assert!(s.resize(60, 12));
        assert!(s.quick_select().is_none());
    }
}
