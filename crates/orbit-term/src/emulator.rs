use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event as AlacrittyEvent, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Grid, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::{Cell, Flags as CellFlags};
use alacritty_terminal::term::{
    viewport_to_point, Config as TermConfig, RenderableContent, Term, TermMode, MIN_COLUMNS,
    MIN_SCREEN_LINES,
};
use alacritty_terminal::vte::ansi::{
    ClearMode, Color as AnsiColor, Handler, NamedColor, Processor, Rgb,
};

use crate::archive::{CompactReport, ScrollbackArchive};
use crate::palette::TerminalPalette;
use crate::reflow::{Anchors, GridPos};

/// Hyperlink explícito (OSC 8) em uma linha visível do terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalHyperlink {
    /// Destino real do link, como o programa o enviou.
    pub uri: String,
    /// Linha do viewport (0 = topo).
    pub row: usize,
    /// Colunas contíguas que mostram o link na linha.
    pub cols: std::ops::Range<usize>,
    /// Texto exibido nessas colunas (sem espaços nas pontas).
    pub text: String,
}

/// Logical grid dimensions (columns x visible rows).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridSize {
    pub cols: u16,
    pub rows: u16,
}

impl GridSize {
    pub const DEFAULT: Self = Self { cols: 80, rows: 24 };

    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols: cols.max(MIN_COLUMNS as u16),
            rows: rows.max(MIN_SCREEN_LINES as u16),
        }
    }

    /// Compute terminal grid dimensions from a viewport pixel area and monospace cell metrics.
    pub fn from_pixels(width: f32, height: f32, cell_width: f32, cell_height: f32) -> Self {
        if !width.is_finite()
            || !height.is_finite()
            || !cell_width.is_finite()
            || !cell_height.is_finite()
            || cell_width <= 0.0
            || cell_height <= 0.0
            || width <= 0.0
            || height <= 0.0
        {
            return Self::new(MIN_COLUMNS as u16, MIN_SCREEN_LINES as u16);
        }

        let cols = (width / cell_width).floor() as u32;
        let rows = (height / cell_height).floor() as u32;
        Self::new(
            cols.min(u16::MAX as u32) as u16,
            rows.min(u16::MAX as u32) as u16,
        )
    }
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        usize::from(self.rows)
    }

    fn screen_lines(&self) -> usize {
        usize::from(self.rows)
    }

    fn columns(&self) -> usize {
        usize::from(self.cols)
    }
}

/// Outbound events produced by the terminal emulator that the host app should handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermEvent {
    /// Bytes to write back into the PTY (e.g. DSR cursor query, DA, OSC 10/11 color response).
    PtyWrite(Vec<u8>),
    /// OSC 52 request to store text in the system clipboard.
    ClipboardStore(String),
    /// Window / session title updated via OSC 0/2.
    Title(String),
    /// Title reset to default.
    ResetTitle,
    /// Terminal bell (BEL).
    Bell,
}

enum PendingEvent {
    PtyWrite(String),
    ColorRequest(usize, Arc<dyn Fn(Rgb) -> String + Sync + Send + 'static>),
    TextAreaSizeRequest(Arc<dyn Fn(WindowSize) -> String + Sync + Send + 'static>),
    ClipboardStore(String),
    Title(String),
    ResetTitle,
    Bell,
}

#[derive(Clone, Default)]
struct TermEventProxy {
    queue: Arc<Mutex<Vec<PendingEvent>>>,
}

impl EventListener for TermEventProxy {
    fn send_event(&self, event: AlacrittyEvent) {
        let pending = match event {
            AlacrittyEvent::PtyWrite(text) => PendingEvent::PtyWrite(text),
            AlacrittyEvent::ColorRequest(index, formatter) => {
                PendingEvent::ColorRequest(index, formatter)
            }
            AlacrittyEvent::TextAreaSizeRequest(formatter) => {
                PendingEvent::TextAreaSizeRequest(formatter)
            }
            AlacrittyEvent::ClipboardStore(_, text) => PendingEvent::ClipboardStore(text),
            AlacrittyEvent::Title(title) => PendingEvent::Title(title),
            AlacrittyEvent::ResetTitle => PendingEvent::ResetTitle,
            AlacrittyEvent::Bell => PendingEvent::Bell,
            _ => return,
        };

        if let Ok(mut queue) = self.queue.lock() {
            queue.push(pending);
        }
    }
}

/// Stateful terminal emulator wrapping `alacritty_terminal::Term` and `vte::ansi::Processor`.
pub struct TerminalEmulator {
    term: Term<TermEventProxy>,
    processor: Processor,
    events: Arc<Mutex<Vec<PendingEvent>>>,
    size: GridSize,
    cell_width: f32,
    cell_height: f32,
    palette: TerminalPalette,
    title: Option<String>,
    /// Limite de linhas do histórico configurado na criação.
    scrollback_limit: usize,
    /// Linhas antigas tiradas da grade por [`Self::compact_history`].
    archive: ScrollbackArchive,
    /// Honra o protocolo de teclado Kitty (`CSI > u`, `CSI ? u`) pedido pelos programas.
    kitty_keyboard: bool,
}

impl TerminalEmulator {
    pub fn new(cols: u16, rows: u16, scrollback: usize) -> Self {
        let size = GridSize::new(cols, rows);
        let config = TermConfig {
            scrolling_history: scrollback,
            kitty_keyboard: true,
            ..TermConfig::default()
        };
        let proxy = TermEventProxy::default();
        let events = Arc::clone(&proxy.queue);
        let mut term = Term::new(config, &size, proxy);
        term.is_focused = true;

        Self {
            term,
            processor: Processor::new(),
            events,
            size,
            cell_width: 8.4,
            cell_height: 19.0,
            palette: TerminalPalette::dark(),
            title: None,
            scrollback_limit: scrollback,
            archive: ScrollbackArchive::default(),
            kitty_keyboard: true,
        }
    }

    /// Liga ou desliga o protocolo de teclado Kitty. Desligado, os pedidos de modo
    /// do programa são ignorados e as teclas seguem a codificação tradicional;
    /// ao desligar, os modos já ativos são descartados.
    pub fn set_kitty_keyboard(&mut self, enabled: bool) {
        if self.kitty_keyboard == enabled {
            return;
        }
        self.kitty_keyboard = enabled;
        self.term.set_options(TermConfig {
            scrolling_history: self.scrollback_limit,
            kitty_keyboard: enabled,
            ..TermConfig::default()
        });
    }

    pub fn kitty_keyboard(&self) -> bool {
        self.kitty_keyboard
    }

    pub fn set_palette(&mut self, palette: TerminalPalette) {
        self.palette = palette;
    }

    /// Feed raw PTY bytes into the ANSI parser and update the terminal grid.
    pub fn feed(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.processor.advance(&mut self.term, bytes);
    }

    /// Drain all pending outbound events generated during `feed`.
    pub fn drain_events(&mut self) -> Vec<TermEvent> {
        let raw = match self.events.lock() {
            Ok(mut q) => std::mem::take(&mut *q),
            Err(_) => Vec::new(),
        };

        let mut resolved = Vec::with_capacity(raw.len());
        for ev in raw {
            match ev {
                PendingEvent::PtyWrite(text) => {
                    resolved.push(TermEvent::PtyWrite(text.into_bytes()));
                }
                PendingEvent::ColorRequest(index, formatter) => {
                    let rgb = self.palette.resolve_index(index, self.term.colors());
                    resolved.push(TermEvent::PtyWrite(formatter(rgb).into_bytes()));
                }
                PendingEvent::TextAreaSizeRequest(formatter) => {
                    let ws = WindowSize {
                        num_lines: self.size.rows,
                        num_cols: self.size.cols,
                        cell_width: self.cell_width.round().max(1.0) as u16,
                        cell_height: self.cell_height.round().max(1.0) as u16,
                    };
                    resolved.push(TermEvent::PtyWrite(formatter(ws).into_bytes()));
                }
                PendingEvent::ClipboardStore(text) => {
                    resolved.push(TermEvent::ClipboardStore(text));
                }
                PendingEvent::Title(title) => {
                    self.title = Some(title.clone());
                    resolved.push(TermEvent::Title(title));
                }
                PendingEvent::ResetTitle => {
                    self.title = None;
                    resolved.push(TermEvent::ResetTitle);
                }
                PendingEvent::Bell => {
                    resolved.push(TermEvent::Bell);
                }
            }
        }

        resolved
    }

    /// Resize the terminal grid. Returns `true` if dimensions actually changed.
    pub fn resize(&mut self, cols: u16, rows: u16) -> bool {
        let next = GridSize::new(cols, rows);
        if next == self.size {
            return false;
        }
        self.size = next;
        self.term.resize(next);
        true
    }

    /// [`Self::resize`] que também diz para onde foi cada posição da tela principal: com outra
    /// largura as linhas quebram em outros pontos. `None` no resultado de um ponto quando o texto
    /// dele saiu do histórico; `None` no total quando o tamanho não mudou.
    pub fn resize_keeping(
        &mut self,
        cols: u16,
        rows: u16,
        points: &[GridPos],
    ) -> Option<Vec<Option<GridPos>>> {
        if GridSize::new(cols, rows) == self.size {
            return None;
        }
        let anchors = self.on_main_screen(|grid| Anchors::take(grid, points));
        self.resize(cols, rows);
        Some(self.on_main_screen(|grid| anchors.place(grid)))
    }

    /// Lê a grade principal mesmo com um programa de tela cheia (vim, less) aberto. O
    /// `alacritty_terminal` só dá acesso à grade em uso, então as duas trocam de lugar por um
    /// instante; a da tela cheia volta como estava, porque a troca a apaga.
    pub(crate) fn on_main_screen<R>(&mut self, read: impl FnOnce(&Grid<Cell>) -> R) -> R {
        if !self.is_alt_screen() {
            return read(self.term.grid());
        }
        let full_screen = self.term.grid().clone();
        let selection = self.term.selection.clone();
        self.term.swap_alt();
        let out = read(self.term.grid());
        self.term.swap_alt();
        *self.term.grid_mut() = full_screen;
        self.term.selection = selection;
        out
    }

    pub fn set_cell_metrics(&mut self, cell_width: f32, cell_height: f32) {
        if cell_width > 0.0 && cell_height > 0.0 {
            self.cell_width = cell_width;
            self.cell_height = cell_height;
        }
    }

    /// Cell size in logical pixels, as last set by [`Self::set_cell_metrics`].
    pub fn cell_size(&self) -> (f32, f32) {
        (self.cell_width, self.cell_height)
    }

    /// Hash of the characters of one absolute line (`None` when evicted or out of range).
    /// History lines never change, so equal hashes let callers find how far the grid scrolled
    /// once the scrollback is full and absolute line numbers stop growing.
    pub fn line_hash(&self, abs_line: i64) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        let grid_line = self.abs_line_to_grid_line(abs_line)?;
        let grid = self.term.grid();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for col in 0..grid.columns() {
            grid[Point::new(grid_line, Column(col))].c.hash(&mut hasher);
        }
        Some(hasher.finish())
    }

    pub fn size(&self) -> GridSize {
        self.size
    }

    pub fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    pub fn is_focused(&self) -> bool {
        self.term.is_focused
    }

    /// Set terminal focus state (affects cursor rendering). Returns `true` if focus changed.
    pub fn set_focused(&mut self, focused: bool) -> bool {
        if self.term.is_focused == focused {
            return false;
        }
        self.term.is_focused = focused;
        true
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    pub fn display_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    pub fn history_size(&self) -> usize {
        self.term.grid().history_size()
    }

    pub fn is_alt_screen(&self) -> bool {
        self.mode().contains(TermMode::ALT_SCREEN)
    }

    /// Monotonic absolute line coordinate of the terminal cursor (`history_size + cursor.line`).
    pub fn cursor_abs_line(&self) -> i64 {
        let grid = self.term.grid();
        grid.history_size() as i64 + i64::from(grid.cursor.point.line.0)
    }

    /// Current 0-based cursor column.
    pub fn cursor_column(&self) -> usize {
        self.term.grid().cursor.point.column.0
    }

    /// Convert an absolute line coordinate back to an `alacritty_terminal` grid [`Line`]
    /// if the line is still present in scrollback or the active screen.
    pub fn abs_line_to_grid_line(&self, abs_line: i64) -> Option<Line> {
        let grid = self.term.grid();
        let history = grid.history_size() as i64;
        let line_idx = abs_line - history;
        let topmost = -history;
        let bottommost = grid.screen_lines() as i64 - 1;
        if line_idx < topmost || line_idx > bottommost {
            None
        } else {
            Some(Line(line_idx as i32))
        }
    }

    /// Inclusive top and exclusive bottom absolute line range currently visible in the viewport.
    pub fn viewport_abs_line_range(&self) -> (i64, i64) {
        let grid = self.term.grid();
        let top = grid.history_size() as i64 - grid.display_offset() as i64;
        let bottom_exclusive = top + grid.screen_lines() as i64;
        (top, bottom_exclusive)
    }

    /// Map a visible 0-based viewport row to its absolute line coordinate.
    pub fn viewport_row_to_abs_line(&self, row: usize) -> i64 {
        let (top, _) = self.viewport_abs_line_range();
        top + row as i64
    }

    /// Scroll the viewport so `abs_line` is comfortably visible (with a 1-row top margin when possible).
    pub fn scroll_to_abs_line(&mut self, abs_line: i64) -> bool {
        let grid = self.term.grid();
        let history = grid.history_size() as i64;
        let current_offset = grid.display_offset() as i64;
        let screen_lines = grid.screen_lines() as i64;

        let vp_top = history - current_offset;
        let vp_bot = vp_top + screen_lines;
        if abs_line >= vp_top && abs_line < vp_bot {
            return false;
        }

        let target_top = (abs_line - 1).max(0);
        let desired_offset = (history - target_top).clamp(0, history);
        let delta = (desired_offset - current_offset) as i32;
        if delta == 0 {
            false
        } else {
            self.scroll_display(Scroll::Delta(delta))
        }
    }

    /// Rola o viewport para que `abs_line` fique centralizada; nao mexe se ja estiver visivel
    /// com folga de uma linha nas bordas.
    pub fn scroll_to_abs_line_centered(&mut self, abs_line: i64) -> bool {
        let grid = self.term.grid();
        let history = grid.history_size() as i64;
        let current_offset = grid.display_offset() as i64;
        let screen = grid.screen_lines() as i64;
        let vp_top = history - current_offset;
        if abs_line >= vp_top && abs_line < vp_top + screen {
            return false;
        }
        let target_top = (abs_line - screen / 2).clamp(0, history);
        let desired_offset = (history - target_top).clamp(0, history);
        let delta = (desired_offset - current_offset) as i32;
        delta != 0 && self.scroll_display(Scroll::Delta(delta))
    }

    /// Texto de todas as linhas (scrollback + tela) para busca, com um `char` por celula
    /// (indice de `char` == coluna). Na tela alternativa so existe a propria tela.
    pub fn searchable_rows(&self) -> Vec<(i64, String)> {
        let grid = self.term.grid();
        let cols = grid.columns();
        let history = grid.history_size() as i64;
        let total = history + grid.screen_lines() as i64;
        let mut out = Vec::with_capacity(total as usize);
        for abs in 0..total {
            let line = Line((abs - history) as i32);
            let mut s = String::with_capacity(cols);
            for col in 0..cols {
                let cell = &grid[Point::new(line, Column(col))];
                if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER)
                    || cell.flags.contains(CellFlags::LEADING_WIDE_CHAR_SPACER)
                {
                    s.push(' ');
                } else {
                    s.push(if cell.c == '\0' { ' ' } else { cell.c });
                }
            }
            s.truncate(s.trim_end().len());
            out.push((abs, s));
        }
        out
    }

    /// Hyperlinks OSC 8 de uma linha visível, cada um como o trecho contíguo de
    /// células que compartilham o mesmo link.
    pub fn row_hyperlinks(&self, row: usize) -> Vec<TerminalHyperlink> {
        let grid = self.term.grid();
        let cols = grid.columns();
        if row >= grid.screen_lines() {
            return Vec::new();
        }
        let Some(line) = self.abs_line_to_grid_line(self.viewport_row_to_abs_line(row)) else {
            return Vec::new();
        };
        let mut out: Vec<TerminalHyperlink> = Vec::new();
        let mut current: Option<(alacritty_terminal::term::cell::Hyperlink, usize, String)> = None;
        let mut flush = |current: &mut Option<(_, usize, String)>, end: usize| {
            if let Some((link, start, text)) = current.take() {
                let link: alacritty_terminal::term::cell::Hyperlink = link;
                out.push(TerminalHyperlink {
                    uri: link.uri().to_string(),
                    row,
                    cols: start..end,
                    text: text.trim().to_string(),
                });
            }
        };
        for col in 0..cols {
            let cell = &grid[Point::new(line, Column(col))];
            let link = if cell.extra.is_some() {
                cell.hyperlink()
            } else {
                None
            };
            let spacer = cell.flags.contains(CellFlags::WIDE_CHAR_SPACER);
            match (&mut current, link) {
                (Some((open, _, text)), Some(link)) if *open == link => {
                    if !spacer {
                        text.push(if cell.c == '\0' { ' ' } else { cell.c });
                    }
                }
                (Some(_), None) if spacer => {}
                (_, link) => {
                    flush(&mut current, col);
                    if let Some(link) = link {
                        let mut text = String::new();
                        text.push(if cell.c == '\0' { ' ' } else { cell.c });
                        current = Some((link, col, text));
                    }
                }
            }
        }
        flush(&mut current, cols);
        out
    }

    /// Hyperlink OSC 8 sob a célula `(col, row)` do viewport, com o trecho inteiro.
    pub fn hyperlink_at(&self, col: usize, row: usize) -> Option<TerminalHyperlink> {
        self.row_hyperlinks(row)
            .into_iter()
            .find(|link| link.cols.contains(&col))
    }

    /// Scrollback + tela como texto puro (sem escapes ANSI), uma linha por linha da grade,
    /// sem espacos finais e sem linhas vazias no fim.
    pub fn scrollback_text(&self) -> String {
        let mut rows = self.searchable_rows();
        while rows.last().is_some_and(|(_, s)| s.is_empty()) {
            rows.pop();
        }
        let mut out = String::new();
        for (_, line) in rows {
            out.push_str(&line);
            out.push('\n');
        }
        out
    }

    /// [`Self::scrollback_text`] with soft-wrapped rows joined back into one line, so a word
    /// split by the width of the terminal reads whole.
    pub fn unwrapped_text(&self) -> String {
        let grid = self.term.grid();
        let last = Column(grid.columns() - 1);
        let history = grid.history_size() as i64;
        let mut out = String::new();
        let mut line_start = 0;
        for abs in 0..history + grid.screen_lines() as i64 {
            let row = &grid[Line((abs - history) as i32)];
            for cell in (0..=last.0).map(|col| &row[Column(col)]) {
                if !cell.flags.contains(CellFlags::WIDE_CHAR_SPACER)
                    && !cell.flags.contains(CellFlags::LEADING_WIDE_CHAR_SPACER)
                {
                    out.push(if cell.c == '\0' { ' ' } else { cell.c });
                }
            }
            if !row[last].flags.contains(CellFlags::WRAPLINE) {
                out.truncate(line_start + out[line_start..].trim_end().len());
                out.push('\n');
                line_start = out.len();
            }
        }
        out.truncate(out.trim_end().len());
        if !out.is_empty() {
            out.push('\n');
        }
        out
    }

    /// Saved form of the main screen for restoring a session later: every line above
    /// the cursor (the current prompt line is left out), the newest `max_lines` only,
    /// with colors and text styles as SGR escapes. Soft-wrapped lines stay joined so
    /// they rewrap to the new width. `None` on the alternate screen or when empty.
    pub fn scrollback_ansi(&self, max_lines: usize) -> Option<String> {
        if self.is_alt_screen() || max_lines == 0 {
            return None;
        }
        let grid = self.term.grid();
        let cols = grid.columns();
        let history = grid.history_size() as i64;
        let end = self.cursor_abs_line();
        let mut start = (end - max_lines as i64).max(0);
        // Do not start in the middle of a soft-wrapped line.
        while start > 0 {
            let prev = Line((start - 1 - history) as i32);
            if grid[Point::new(prev, Column(cols - 1))]
                .flags
                .contains(CellFlags::WRAPLINE)
            {
                start -= 1;
            } else {
                break;
            }
        }
        let mut out = String::new();
        let mut style = SgrStyle::default();
        let mut has_text = false;
        for abs in start..end {
            let line = Line((abs - history) as i32);
            let wrapped = grid[Point::new(line, Column(cols - 1))]
                .flags
                .contains(CellFlags::WRAPLINE);
            // Last column that holds text or a background color.
            let mut last = 0;
            for col in 0..cols {
                let cell = &grid[Point::new(line, Column(col))];
                let blank = (cell.c == ' ' || cell.c == '\0')
                    && is_default_bg(cell.bg)
                    && !cell.flags.contains(CellFlags::INVERSE);
                if !blank {
                    last = col + 1;
                }
            }
            let width = if wrapped { cols } else { last };
            for col in 0..width {
                let cell = &grid[Point::new(line, Column(col))];
                if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER)
                    || cell.flags.contains(CellFlags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                let next = SgrStyle::of(cell.fg, cell.bg, cell.flags);
                if next != style {
                    next.write(&mut out);
                    style = next;
                }
                let c = if cell.c == '\0' { ' ' } else { cell.c };
                has_text |= c != ' ';
                out.push(c);
                if let Some(extra) = cell.zerowidth() {
                    out.extend(extra.iter());
                }
            }
            if !wrapped {
                if style != SgrStyle::default() {
                    out.push_str("\x1b[0m");
                    style = SgrStyle::default();
                }
                out.push_str("\r\n");
            }
        }
        if style != SgrStyle::default() {
            out.push_str("\x1b[0m");
        }
        has_text.then_some(out)
    }

    /// Bytes that rebuild what this terminal shows on a fresh terminal of the same size:
    /// a size report (`CSI 8 ; rows ; cols t`), the newest `max_history` lines of scrollback
    /// and every screen row as plain text, then the cursor back where it is. Programs that
    /// redraw with relative cursor moves (agent TUIs) keep drawing correctly on top of it.
    /// On the alternate screen only that screen is sent.
    pub fn screen_snapshot(&self, max_history: usize) -> String {
        let grid = self.term.grid();
        let cols = grid.columns();
        let rows = grid.screen_lines();
        let alt = self.is_alt_screen();
        let history = if alt {
            0
        } else {
            grid.history_size().min(max_history)
        };
        let mut out = format!("\x1b[8;{rows};{cols}t");
        if alt {
            out.push_str("\x1b[?1049h");
        }
        let first = -(history as i32);
        for line in first..rows as i32 {
            if line > first {
                out.push_str("\r\n");
            }
            let mut text = String::new();
            for col in 0..cols {
                let cell = &grid[Point::new(Line(line), Column(col))];
                if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER)
                    || cell.flags.contains(CellFlags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                text.push(match cell.c {
                    '\0' | '\t' => ' ',
                    c => c,
                });
                if let Some(extra) = cell.zerowidth() {
                    text.extend(extra.iter());
                }
            }
            out.push_str(text.trim_end_matches(' '));
        }
        let goto =
            |point: Point| format!("\x1b[{};{}H", point.line.0.max(0) + 1, point.column.0 + 1);
        // The saved cursor (`ESC 7`), so a later `ESC 8` lands where it does here.
        out.push_str(&goto(grid.saved_cursor.point));
        out.push_str("\x1b7");
        let cursor = grid.cursor.point;
        if grid.cursor.input_needs_wrap {
            // The cursor waits past the last column: reprint the last character so the
            // next one wraps to a new line here too.
            let mut col = cursor.column;
            if grid[Point::new(cursor.line, col)]
                .flags
                .contains(CellFlags::WIDE_CHAR_SPACER)
                && col.0 > 0
            {
                col = Column(col.0 - 1);
            }
            let cell = &grid[Point::new(cursor.line, col)];
            out.push_str(&goto(Point::new(cursor.line, col)));
            out.push(match cell.c {
                '\0' | '\t' => ' ',
                c => c,
            });
            if let Some(extra) = cell.zerowidth() {
                out.extend(extra.iter());
            }
        } else {
            out.push_str(&goto(cursor));
        }
        out
    }

    /// Check whether `abs_line` has any non-space characters at or after `start_col`.
    pub fn line_has_content_from(&self, abs_line: i64, start_col: usize) -> bool {
        let Some(grid_line) = self.abs_line_to_grid_line(abs_line) else {
            return false;
        };
        let grid = self.term.grid();
        let cols = grid.columns();
        for col in start_col.min(cols)..cols {
            let cell = &grid[Point::new(grid_line, Column(col))];
            if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER)
                || cell.flags.contains(CellFlags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            if cell.c != ' ' && cell.c != '\0' {
                return true;
            }
        }
        false
    }

    /// Text of the row `abs_line`, and whether the line goes on in the next one.
    pub(crate) fn row_text(&self, abs_line: i64) -> Option<(String, bool)> {
        let grid = self.term.grid();
        let row = &grid[self.abs_line_to_grid_line(abs_line)?];
        let spacers = CellFlags::WIDE_CHAR_SPACER | CellFlags::LEADING_WIDE_CHAR_SPACER;
        let last = Column(grid.columns().checked_sub(1)?);
        let wrapped = row[last].flags.contains(CellFlags::WRAPLINE);
        let mut text: String = row[..]
            .iter()
            .filter(|cell| !cell.flags.intersects(spacers))
            .map(|cell| cell.c)
            .collect();
        if !wrapped {
            text.truncate(text.trim_end().len());
        }
        Some((text, wrapped))
    }

    /// Extract clean text from `[start_abs, end_abs_exclusive)` in the terminal grid/scrollback,
    /// joining soft-wrapped rows (`CellFlags::WRAPLINE`).
    ///
    /// Returns `None` if all requested lines have been evicted from scrollback history.
    pub fn extract_lines_text(
        &self,
        start_abs: i64,
        start_col: usize,
        end_abs_exclusive: i64,
    ) -> Option<String> {
        if end_abs_exclusive <= start_abs {
            return Some(String::new());
        }

        let grid = self.term.grid();
        let cols = grid.columns();
        if cols == 0 {
            return Some(String::new());
        }

        let mut any_in_grid = false;
        let mut out = String::new();
        let mut pending_newline = false;

        for abs_line in start_abs..end_abs_exclusive {
            let Some(grid_line) = self.abs_line_to_grid_line(abs_line) else {
                continue;
            };
            any_in_grid = true;

            if pending_newline {
                out.push('\n');
                pending_newline = false;
            }

            let col_from = if abs_line == start_abs {
                start_col.min(cols)
            } else {
                0
            };

            let mut row_str = String::new();
            for col in col_from..cols {
                let cell = &grid[Point::new(grid_line, Column(col))];
                if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER)
                    || cell.flags.contains(CellFlags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                row_str.push(cell.c);
                if let Some(zw) = cell.zerowidth() {
                    for &extra in zw {
                        row_str.push(extra);
                    }
                }
            }

            let wrapped = grid[Point::new(grid_line, Column(cols - 1))]
                .flags
                .contains(CellFlags::WRAPLINE);

            if wrapped {
                out.push_str(&row_str);
            } else {
                out.push_str(row_str.trim_end());
                pending_newline = true;
            }
        }

        if !any_in_grid {
            return None;
        }

        while out.ends_with('\n') {
            out.pop();
        }
        Some(out)
    }

    /// Extract text between two absolute cursor points (inclusive start, exclusive end).
    pub fn extract_inline_range(
        &self,
        start_abs: i64,
        start_col: usize,
        end_abs: i64,
        end_col: usize,
    ) -> String {
        if end_abs < start_abs || (end_abs == start_abs && end_col <= start_col) {
            return String::new();
        }

        let grid = self.term.grid();
        let cols = grid.columns();
        let mut out = String::new();

        for abs_line in start_abs..=end_abs {
            let Some(grid_line) = self.abs_line_to_grid_line(abs_line) else {
                continue;
            };
            let from = if abs_line == start_abs {
                start_col.min(cols)
            } else {
                0
            };
            let to = if abs_line == end_abs {
                end_col.min(cols)
            } else {
                cols
            };

            let mut row_str = String::new();
            for col in from..to {
                let cell = &grid[Point::new(grid_line, Column(col))];
                if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER)
                    || cell.flags.contains(CellFlags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                row_str.push(cell.c);
            }
            if abs_line > start_abs {
                out.push('\n');
            }
            out.push_str(row_str.trim_end());
        }

        out.trim().to_string()
    }

    /// Scroll the viewport through scrollback history. Returns `true` if offset changed.
    pub fn scroll_display(&mut self, scroll: Scroll) -> bool {
        let before = self.term.grid().display_offset();
        self.term.scroll_display(scroll);
        self.term.grid().display_offset() != before
    }

    /// Jump back to the bottom of the terminal viewport. Returns `true` if offset changed.
    pub fn scroll_to_bottom(&mut self) -> bool {
        self.scroll_display(Scroll::Bottom)
    }

    /// Start a new mouse selection at viewport `(col, row)`.
    pub fn start_selection(&mut self, col: usize, row: usize, side: Side, ty: SelectionType) {
        let point = self.viewport_cell_to_point(col, row);
        self.term.selection = Some(Selection::new(ty, point, side));
    }

    /// Update the active mouse selection to viewport `(col, row)`. Returns `true` if active.
    pub fn update_selection(&mut self, col: usize, row: usize, side: Side) -> bool {
        let point = self.viewport_cell_to_point(col, row);
        if let Some(ref mut sel) = self.term.selection {
            sel.update(point, side);
            true
        } else {
            false
        }
    }

    /// Clear any active selection. Returns `true` if a selection was cleared.
    pub fn clear_selection(&mut self) -> bool {
        self.term.selection.take().is_some()
    }

    /// Extract currently selected text (if non-empty).
    pub fn selection_text(&self) -> Option<String> {
        self.term.selection_to_string().filter(|s| !s.is_empty())
    }

    /// Move as linhas mais antigas do histórico para o arquivo comprimido e
    /// libera a memória delas na grade, mantendo as `keep` linhas mais novas.
    /// Não faz nada na tela alternativa (vim, less) nem com pouco histórico.
    ///
    /// As linhas absolutas restantes caem `lines` posições; quem guarda
    /// âncoras (blocos, seleção, busca) precisa ajustá-las.
    pub fn compact_history(&mut self, keep: usize) -> Option<CompactReport> {
        if self.is_alt_screen() {
            return None;
        }
        let history = self.term.grid().history_size();
        if history <= keep {
            return None;
        }
        let lines = history - keep;
        let cols = self.term.grid().columns();
        let text = self.extract_rows_text(0, lines as i64);
        let before = self.archive.compressed_bytes();
        self.archive.push(&text, lines);

        self.term.selection = None;
        let limit = self.scrollback_limit;
        let grid = self.term.grid_mut();
        grid.update_history(keep);
        grid.update_history(limit);
        grid.truncate();

        Some(CompactReport {
            lines,
            freed_bytes: lines * cols * std::mem::size_of::<alacritty_terminal::term::cell::Cell>(),
            archived_bytes: self.archive.compressed_bytes() - before,
        })
    }

    /// Arquivo comprimido seguido do scrollback e da tela atuais.
    pub fn full_scrollback_text(&self) -> String {
        if self.archive.is_empty() {
            return self.scrollback_text();
        }
        let mut out = self.archive.text();
        out.push_str(&self.scrollback_text());
        out
    }

    /// Linhas antigas guardadas no arquivo comprimido.
    pub fn archive(&self) -> &ScrollbackArchive {
        &self.archive
    }

    /// Descarta o arquivo (o histórico foi limpo, por exemplo com `clear`).
    pub fn clear_archive(&mut self) {
        self.archive.clear();
    }

    /// Texto de `[start_abs, end_abs)` com uma linha da grade por linha, sem
    /// juntar linhas quebradas e sem espaços finais.
    fn extract_rows_text(&self, start_abs: i64, end_abs: i64) -> String {
        let grid = self.term.grid();
        let cols = grid.columns();
        let mut out = String::new();
        for abs in start_abs..end_abs {
            let Some(line) = self.abs_line_to_grid_line(abs) else {
                continue;
            };
            let mut row = String::with_capacity(cols);
            for col in 0..cols {
                let cell = &grid[Point::new(line, Column(col))];
                if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER)
                    || cell.flags.contains(CellFlags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                row.push(if cell.c == '\0' { ' ' } else { cell.c });
                if let Some(extra) = cell.zerowidth() {
                    row.extend(extra.iter());
                }
            }
            out.push_str(row.trim_end());
            out.push('\n');
        }
        out
    }

    /// Clear scrollback history and visible screen.
    pub fn clear_screen_and_scrollback(&mut self) {
        self.archive.clear();
        self.term.selection = None;
        self.term.scroll_display(Scroll::Bottom);
        self.term.clear_screen(ClearMode::Saved);
        self.term.clear_screen(ClearMode::All);
        self.term.goto(0, 0);
    }

    /// Access renderable grid content (cells, cursor, selection, colors, mode).
    pub fn renderable_content(&self) -> RenderableContent<'_> {
        self.term.renderable_content()
    }

    fn viewport_cell_to_point(&self, col: usize, row: usize) -> Point {
        let max_col = usize::from(self.size.cols).saturating_sub(1);
        let max_row = usize::from(self.size.rows).saturating_sub(1);
        let clamped = Point::new(row.min(max_row), Column(col.min(max_col)));
        viewport_to_point(self.term.grid().display_offset(), clamped)
    }

    /// Helper to read visible line text (useful for tests and inspection).
    pub fn visible_line_text(&self, row: usize) -> String {
        let line = Line(row as i32 - self.display_offset() as i32);
        let grid = self.term.grid();
        let mut s = String::new();
        for col in 0..grid.columns() {
            let cell = &grid[Point::new(line, Column(col))];
            s.push(cell.c);
        }
        s.trim_end().to_string()
    }

    /// Reconstruct the complete logical line containing viewport cell `(row, col)`,
    /// joining contiguous soft-wrapped rows (`CellFlags::WRAPLINE`), and return
    /// `(logical_line_text, char_offset_at_col)`.
    pub fn viewport_logical_line_with_col(
        &self,
        row: usize,
        col: usize,
    ) -> Option<(String, usize)> {
        let grid = self.term.grid();
        let cols = grid.columns();
        let screen_lines = grid.screen_lines();
        if cols == 0 || row >= screen_lines {
            return None;
        }

        let target_abs = self.viewport_row_to_abs_line(row);
        self.abs_line_to_grid_line(target_abs)?;

        // Walk backward across soft-wrapped predecessor rows (bounded to avoid pathological loops).
        let mut start_abs = target_abs;
        let mut steps_back = 0usize;
        while steps_back < 16 {
            let prev_abs = start_abs - 1;
            let Some(prev_grid) = self.abs_line_to_grid_line(prev_abs) else {
                break;
            };
            let prev_wrapped = grid[Point::new(prev_grid, Column(cols - 1))]
                .flags
                .contains(CellFlags::WRAPLINE);
            if prev_wrapped {
                start_abs = prev_abs;
                steps_back += 1;
            } else {
                break;
            }
        }

        // Walk forward across soft-wrapped continuation rows.
        let mut end_abs = target_abs;
        let mut steps_fwd = 0usize;
        while steps_fwd < 16 {
            let Some(curr_grid) = self.abs_line_to_grid_line(end_abs) else {
                break;
            };
            let curr_wrapped = grid[Point::new(curr_grid, Column(cols - 1))]
                .flags
                .contains(CellFlags::WRAPLINE);
            if curr_wrapped {
                let next_abs = end_abs + 1;
                if self.abs_line_to_grid_line(next_abs).is_some() {
                    end_abs = next_abs;
                    steps_fwd += 1;
                } else {
                    break;
                }
            } else {
                break;
            }
        }

        let target_col = col.min(cols.saturating_sub(1));
        let mut out = String::new();
        let mut char_count = 0usize;
        let mut click_char_offset = 0usize;

        for abs_line in start_abs..=end_abs {
            let Some(grid_line) = self.abs_line_to_grid_line(abs_line) else {
                continue;
            };
            for c_idx in 0..cols {
                if abs_line == target_abs && c_idx == target_col {
                    click_char_offset = char_count;
                }
                let cell = &grid[Point::new(grid_line, Column(c_idx))];
                if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER)
                    || cell.flags.contains(CellFlags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                out.push(cell.c);
                char_count += 1;
                if let Some(zw) = cell.zerowidth() {
                    for &extra in zw {
                        out.push(extra);
                        char_count += 1;
                    }
                }
            }
        }

        let trimmed = out.trim_end().to_string();
        let trimmed_chars = trimmed.chars().count();
        let clamped_offset = click_char_offset.min(trimmed_chars.saturating_sub(1));
        Some((trimmed, clamped_offset))
    }
}

fn is_default_bg(color: AnsiColor) -> bool {
    matches!(color, AnsiColor::Named(NamedColor::Background))
}

/// Text style of one cell, as written to a saved scrollback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct SgrStyle {
    fg: Option<AnsiColor>,
    bg: Option<AnsiColor>,
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
    inverse: bool,
    strike: bool,
}

impl SgrStyle {
    fn of(fg: AnsiColor, bg: AnsiColor, flags: CellFlags) -> Self {
        let fg = match fg {
            AnsiColor::Named(NamedColor::Foreground) => None,
            other => Some(other),
        };
        let bg = (!is_default_bg(bg)).then_some(bg);
        Self {
            fg,
            bg,
            bold: flags.contains(CellFlags::BOLD),
            dim: flags.contains(CellFlags::DIM),
            italic: flags.contains(CellFlags::ITALIC),
            underline: flags.intersects(CellFlags::ALL_UNDERLINES),
            inverse: flags.contains(CellFlags::INVERSE),
            strike: flags.contains(CellFlags::STRIKEOUT),
        }
    }

    fn write(&self, out: &mut String) {
        use std::fmt::Write as _;
        out.push_str("\x1b[0");
        for (on, code) in [
            (self.bold, 1),
            (self.dim, 2),
            (self.italic, 3),
            (self.underline, 4),
            (self.inverse, 7),
            (self.strike, 9),
        ] {
            if on {
                let _ = write!(out, ";{code}");
            }
        }
        if let Some(fg) = self.fg {
            write_color(out, fg, 30, 90, 38);
        }
        if let Some(bg) = self.bg {
            write_color(out, bg, 40, 100, 48);
        }
        out.push('m');
    }
}

fn write_color(out: &mut String, color: AnsiColor, base: u8, bright: u8, extended: u8) {
    use std::fmt::Write as _;
    match color {
        AnsiColor::Named(named) => {
            let index = named as usize;
            if index < 8 {
                let _ = write!(out, ";{}", base as usize + index);
            } else if index < 16 {
                let _ = write!(out, ";{}", bright as usize + index - 8);
            } else if let Some(dim) = dim_index(named) {
                let _ = write!(out, ";{}", base as usize + dim);
            }
        }
        AnsiColor::Indexed(n) => {
            let _ = write!(out, ";{extended};5;{n}");
        }
        AnsiColor::Spec(Rgb { r, g, b }) => {
            let _ = write!(out, ";{extended};2;{r};{g};{b}");
        }
    }
}

/// The normal color behind a `Dim*` named color (the DIM flag carries the dimming).
fn dim_index(named: NamedColor) -> Option<usize> {
    let all = [
        NamedColor::DimBlack,
        NamedColor::DimRed,
        NamedColor::DimGreen,
        NamedColor::DimYellow,
        NamedColor::DimBlue,
        NamedColor::DimMagenta,
        NamedColor::DimCyan,
        NamedColor::DimWhite,
    ];
    all.iter().position(|c| *c == named)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_grid_size_from_pixel_bounds_and_clamps_minimums() {
        assert_eq!(
            GridSize::from_pixels(840.0, 380.0, 8.4, 19.0),
            GridSize {
                cols: 100,
                rows: 20
            }
        );
        assert_eq!(
            GridSize::from_pixels(5.0, 5.0, 8.4, 19.0),
            GridSize { cols: 2, rows: 1 }
        );
        assert_eq!(
            GridSize::from_pixels(0.0, -10.0, 8.4, 19.0),
            GridSize { cols: 2, rows: 1 }
        );
        assert_eq!(
            GridSize::from_pixels(f32::NAN, 500.0, 8.4, 19.0),
            GridSize { cols: 2, rows: 1 }
        );
    }

    #[test]
    fn resizes_emulator_and_reports_only_real_changes() {
        let mut emu = TerminalEmulator::new(80, 24, 1000);
        assert_eq!(emu.size(), GridSize { cols: 80, rows: 24 });
        assert!(!emu.resize(80, 24));
        assert!(emu.resize(132, 40));
        assert_eq!(
            emu.size(),
            GridSize {
                cols: 132,
                rows: 40
            }
        );
        assert!(!emu.resize(132, 40));
    }

    #[test]
    fn scrollback_ansi_round_trips_text_colors_and_soft_wraps() {
        let mut emu = TerminalEmulator::new(20, 4, 100);
        for i in 1..=6 {
            emu.feed(format!("\x1b[1;32mok\x1b[0m linha {i}\r\n").as_bytes());
        }
        // 30 chars on a 20-column grid: one soft-wrapped line.
        emu.feed(b"abcdefghijklmnopqrstuvwxyz0123\r\n");
        emu.feed(b"$ prompt atual");

        let saved = emu.scrollback_ansi(1000).expect("saved");
        assert!(saved.contains("\x1b[0;1;32mok"));
        assert!(!saved.contains("prompt atual"));

        // Restore into a wider terminal: the wrapped line rejoins.
        let mut restored = TerminalEmulator::new(40, 4, 100);
        restored.feed(saved.as_bytes());
        let text = restored.scrollback_text();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.first(), Some(&"ok linha 1"));
        assert!(lines.contains(&"abcdefghijklmnopqrstuvwxyz0123"));
        assert_eq!(lines.len(), 7);

        let limited = emu.scrollback_ansi(2).expect("limited");
        let mut small = TerminalEmulator::new(40, 4, 100);
        small.feed(limited.as_bytes());
        assert_eq!(small.scrollback_text(), "abcdefghijklmnopqrstuvwxyz0123\n");
    }

    #[test]
    fn screen_snapshot_rebuilds_history_screen_and_cursor() {
        let mut emu = TerminalEmulator::new(20, 4, 100);
        for i in 1..=6 {
            emu.feed(format!("\x1b[32mlinha {i}\x1b[0m\r\n").as_bytes());
        }
        emu.feed("> oi 日本".as_bytes());
        emu.feed(b"\x1b[3D");

        let snap = emu.screen_snapshot(100);
        assert!(snap.starts_with("\x1b[8;4;20t"));
        assert!(!snap.contains("\x1b[32m"));

        let mut copy = TerminalEmulator::new(20, 4, 100);
        copy.feed(snap.as_bytes());
        assert_eq!(copy.scrollback_text(), emu.scrollback_text());
        assert_eq!(copy.cursor_column(), emu.cursor_column());
        assert_eq!(copy.cursor_abs_line(), emu.cursor_abs_line());

        // A relative redraw after the snapshot lands on the same cells.
        for target in [&mut emu, &mut copy] {
            target.feed(b"\x1b[2K\r> enviado\x1b[1A\x1b[2K\rmudou");
        }
        assert_eq!(copy.scrollback_text(), emu.scrollback_text());

        let limited = emu.screen_snapshot(1);
        let mut small = TerminalEmulator::new(20, 4, 100);
        small.feed(limited.as_bytes());
        assert_eq!(small.history_size(), 1);
    }

    #[test]
    fn screen_snapshot_on_alt_screen_sends_only_that_screen() {
        let mut emu = TerminalEmulator::new(20, 4, 100);
        emu.feed(b"antes\r\n\x1b[?1049h\x1b[Htela cheia");
        let snap = emu.screen_snapshot(100);
        assert!(snap.contains("\x1b[?1049h"));
        assert!(!snap.contains("antes"));
        let mut copy = TerminalEmulator::new(20, 4, 100);
        copy.feed(snap.as_bytes());
        assert!(copy.is_alt_screen());
        assert_eq!(copy.visible_line_text(0), "tela cheia");
    }

    #[test]
    fn scrollback_ansi_is_none_when_empty_or_on_alt_screen() {
        let mut emu = TerminalEmulator::new(20, 4, 100);
        emu.feed(b"$ ");
        assert!(emu.scrollback_ansi(100).is_none());
        emu.feed(b"x\r\n\x1b[?1049h");
        assert!(emu.scrollback_ansi(100).is_none());
    }

    #[test]
    fn unwrapped_text_joins_soft_wrapped_rows() {
        let mut emu = TerminalEmulator::new(10, 4, 100);
        emu.feed(b"abcdefghijklmnopqrstuvwxy\r\nnext \xe6\x97\xa5\r\n");
        assert_eq!(
            emu.unwrapped_text(),
            "abcdefghijklmnopqrstuvwxy\nnext \u{65e5}\n"
        );
        assert_eq!(TerminalEmulator::new(10, 4, 100).unwrapped_text(), "");
    }

    #[test]
    fn scrollback_text_has_history_and_screen_without_escapes() {
        let mut emu = TerminalEmulator::new(40, 4, 100);
        for i in 1..=10 {
            emu.feed(format!("\x1b[31mlinha {i}\x1b[0m\r\n").as_bytes());
        }
        let text = emu.scrollback_text();
        assert!(!text.contains('\x1b'));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.first(), Some(&"linha 1"));
        assert_eq!(lines.last(), Some(&"linha 10"));
        assert_eq!(lines.len(), 10);
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn feeds_ansi_alt_screen_scrollback_and_dsr_response() {
        let mut emu = TerminalEmulator::new(40, 4, 100);
        emu.feed(b"line1\r\nline2\r\nline3\r\nline4\r\nline5\r\nline6");
        assert!(emu.history_size() >= 2);
        assert!(emu.scroll_display(Scroll::Delta(2)));
        assert_eq!(emu.display_offset(), 2);
        assert!(emu.scroll_to_bottom());
        assert_eq!(emu.display_offset(), 0);

        // Enter alt-screen (vim / htop / claude TUI)
        emu.feed(b"\x1b[?1049h\x1b[2J\x1b[Hvim-screen");
        assert!(emu.mode().contains(TermMode::ALT_SCREEN));
        assert_eq!(emu.visible_line_text(0), "vim-screen");

        // Query cursor position (DSR) & foreground color (OSC 10)
        emu.feed(b"\x1b[6n\x1b]10;?\x07");
        let events = emu.drain_events();
        assert!(events
            .iter()
            .any(|e| matches!(e, TermEvent::PtyWrite(b) if b.starts_with(b"\x1b["))));
        assert!(events
            .iter()
            .any(|e| matches!(e, TermEvent::PtyWrite(b) if b.starts_with(b"\x1b]10;rgb:"))));

        // Leave alt-screen
        emu.feed(b"\x1b[?1049l");
        assert!(!emu.mode().contains(TermMode::ALT_SCREEN));
    }

    #[test]
    fn finds_osc8_hyperlinks_with_their_cell_ranges() {
        let mut emu = TerminalEmulator::new(40, 4, 100);
        emu.feed(b"ver \x1b]8;;https://dev.azure.com\x1b\\Azure\x1b]8;;\x1b\\ fim\r\n");
        let link = emu.hyperlink_at(5, 0).expect("link under Azure");
        assert_eq!(link.uri, "https://dev.azure.com");
        assert_eq!(link.cols, 4..9);
        assert_eq!(link.text, "Azure");
        assert_eq!(link.row, 0);
        assert!(emu.hyperlink_at(3, 0).is_none());
        assert!(emu.hyperlink_at(9, 0).is_none());
        assert!(emu.hyperlink_at(0, 1).is_none());
        assert!(emu.hyperlink_at(0, 99).is_none());

        // Dois links colados com destinos diferentes viram dois trechos.
        emu.feed(
            b"\x1b]8;;https://a.example\x1b\\aa\x1b]8;;https://b.example\x1b\\bb\x1b]8;;\x1b\\\r\n",
        );
        let links = emu.row_hyperlinks(1);
        assert_eq!(links.len(), 2);
        assert_eq!(
            (links[0].uri.as_str(), links[0].cols.clone()),
            ("https://a.example", 0..2)
        );
        assert_eq!(
            (links[1].uri.as_str(), links[1].cols.clone()),
            ("https://b.example", 2..4)
        );

        // Caracteres largos ocupam duas colunas e continuam no mesmo link.
        emu.feed("\x1b]8;;file:///tmp/x\x1b\\日本\x1b]8;;\x1b\\\r\n".as_bytes());
        let wide = emu.hyperlink_at(3, 2).expect("wide link");
        assert_eq!(wide.cols, 0..4);
        assert_eq!(wide.text, "日本");
    }

    #[test]
    fn kitty_keyboard_modes_follow_the_toggle() {
        let mut emu = TerminalEmulator::new(40, 6, 100);
        assert!(emu.kitty_keyboard());
        emu.feed(b"\x1b[>1u");
        assert!(emu.mode().contains(TermMode::DISAMBIGUATE_ESC_CODES));
        emu.feed(b"\x1b[?u");
        assert!(emu
            .drain_events()
            .iter()
            .any(|e| matches!(e, TermEvent::PtyWrite(b) if b == b"\x1b[?1u")));

        // Desligar descarta o modo ativo e ignora novos pedidos.
        emu.set_kitty_keyboard(false);
        assert!(!emu.mode().contains(TermMode::DISAMBIGUATE_ESC_CODES));
        emu.feed(b"\x1b[>1u");
        assert!(!emu.mode().contains(TermMode::DISAMBIGUATE_ESC_CODES));

        emu.set_kitty_keyboard(true);
        emu.feed(b"\x1b[>1u");
        assert!(emu.mode().contains(TermMode::DISAMBIGUATE_ESC_CODES));
    }

    #[test]
    fn selects_text_from_grid() {
        let mut emu = TerminalEmulator::new(40, 6, 100);
        emu.feed(b"hello orbit terminal");
        emu.start_selection(6, 0, Side::Left, SelectionType::Simple);
        emu.update_selection(10, 0, Side::Right);
        assert_eq!(emu.selection_text().as_deref(), Some("orbit"));
        assert!(emu.clear_selection());
        assert_eq!(emu.selection_text(), None);
    }

    #[test]
    fn reads_viewport_logical_line_across_soft_wraps_and_scrollback() {
        let mut emu = TerminalEmulator::new(20, 4, 100);
        // Line 0 wraps across 2 rows (20 cols + remainder)
        emu.feed(b"err: apps/orbit/src/app.rs:42:5\r\n");
        emu.feed(b"second\r\nthird\r\nfourth\r\nfifth");

        // Scroll back to see the wrapped path at viewport row 0 & 1
        assert!(emu.scroll_display(Scroll::Delta(2)));
        let (line_from_first, col_first) = emu
            .viewport_logical_line_with_col(0, 6)
            .expect("first wrapped row");
        assert_eq!(line_from_first, "err: apps/orbit/src/app.rs:42:5");
        assert_eq!(col_first, 6);

        let (line_from_second, col_second) = emu
            .viewport_logical_line_with_col(1, 3)
            .expect("second wrapped row");
        assert_eq!(line_from_second, "err: apps/orbit/src/app.rs:42:5");
        assert_eq!(col_second, 23);

        // Out-of-range viewport row returns None
        assert!(emu.viewport_logical_line_with_col(99, 0).is_none());
    }
}
