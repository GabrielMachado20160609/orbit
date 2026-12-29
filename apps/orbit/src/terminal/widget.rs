use std::time::{Duration, Instant};

use chrono::Utc;
use iced::advanced::graphics::geometry::Renderer as GeometryRenderer;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::{overlay, Clipboard, Renderer as _, Shell, Widget};
use iced::alignment;
use iced::event::{self, Event};
use iced::keyboard;
use iced::mouse::{self, ScrollDelta};
use iced::widget::canvas::{Frame, Path, Stroke, Text as CanvasText};
use iced::widget::text::{LineHeight, Shaping};
use iced::window;
use iced::{Color, Element, Length, Pixels, Point, Rectangle, Renderer, Size, Theme, Vector};
use orbit_core::{
    BlockId, BlockStatus, CommandBlock, LinkDetector, SessionId, TerminalCursorStyle,
    WorkspaceLinkContext,
};
use orbit_term::{
    block_visual_span, encode_mouse_button_report, encode_mouse_wheel_alt_scroll,
    encode_mouse_wheel_report, point_to_viewport, sticky_header_block, AnsiColor, CellFlags,
    CursorShape, GridSize, MouseAction, NamedColor, Rgb, Scroll, SelectionType, Side, TermMode,
    TerminalHyperlink,
};

use super::glyph_font;
use super::input::{map_iced_key, KeyAction};
use super::output_card::{CardAction, OutputShown, PlacedCard};
use super::perf;
use super::{TerminalAppearance, TerminalSession, TERMINAL_LEFT_PADDING, TERMINAL_PADDING};
use crate::i18n::{tr, trf};

mod block_menu;

use block_menu::{BlockMenu, BlockMenuOverlay};

const DOUBLE_CLICK_MS: u64 = 400;
const WHEEL_LINES_PER_NOTCH: f32 = 3.0;

/// Wheel steps for mouse reports: one per notch, at least one per event.
fn wheel_steps(lines: i32) -> i32 {
    let notch = WHEEL_LINES_PER_NOTCH as i32;
    let steps = (lines.abs() + notch - 1) / notch;
    steps.max(1) * lines.signum()
}

/// Pausa entre dois passos da rolagem de quem arrasta a seleção para fora do terminal.
const DRAG_SCROLL_TICK: Duration = Duration::from_millis(50);
/// Linhas por passo, no máximo (200 por segundo).
const DRAG_SCROLL_MAX: i32 = 10;

/// Linhas a rolar por passo com o mouse em `y` durante uma seleção: positivo sobe, negativo
/// desce, zero dentro do texto. Quanto mais longe da borda, mais rápido.
fn drag_scroll_lines(y: f32, top: f32, bottom: f32, cell_height: f32) -> i32 {
    let speed = |past: f32| (1 + (past / cell_height) as i32).min(DRAG_SCROLL_MAX);
    if y < top {
        speed(top - y)
    } else if y > bottom {
        -speed(y - bottom)
    } else {
        0
    }
}

/// Events emitted by [`TerminalWidget`] back to [`crate::app::OrbitApp`].
#[derive(Debug, Clone)]
pub enum TerminalEvent {
    Input(Vec<u8>),
    /// Aceitou uma correção proativa no prompt (`→`): `(texto original, comando corrigido)`.
    ApplyProactiveCorrection {
        expected: String,
        fixed: String,
    },
    /// Relato de mouse para o programa que o pediu. Não é digitação: não limpa avisos nem vai
    /// para os outros painéis. `held` diz que o botão continua apertado.
    Mouse {
        bytes: Vec<u8>,
        held: bool,
    },
    Copy,
    Paste,
    ToggleBlockExpanded(BlockId),
    /// The hovered block or action button changed; the cached geometry must be redrawn.
    HoverChanged,
    /// A button or a link of a card (test run, JSON) was clicked.
    CardAction(BlockId, CardAction),
    /// Rows pushed above the canvas by gaps and cards, brought back by scrolling past the
    /// oldest line: how many pixels of them show.
    Overscroll(f32),
    /// A button of the floating block action bar was clicked.
    BlockAction(BlockId, BlockAction),
    Resize {
        cols: u16,
        rows: u16,
        inner_width: f32,
        inner_height: f32,
    },
    Scroll(Scroll),
    SelectionStart {
        col: usize,
        row: usize,
        side: Side,
        ty: SelectionType,
    },
    SelectionUpdate {
        col: usize,
        row: usize,
        side: Side,
    },
    /// Selection dragged past an edge: scroll `lines` (positive up) and extend it.
    SelectionScroll {
        lines: i32,
        col: usize,
        row: usize,
        side: Side,
    },
    SelectionClear,
    /// Simple click (no drag, no modifiers) on a cell; on the active prompt
    /// input it moves the shell cursor there.
    PromptClick {
        col: usize,
        row: usize,
    },
    SelectBlockAtLine(i64),
    /// Click on the sticky command header: scroll back to the start of that block.
    ScrollToBlock(BlockId),
    CtrlClick {
        col: usize,
        row: usize,
        shift: bool,
    },
    /// Shift+clique: prévia rápida do link sob o cursor, se houver.
    PeekClick {
        col: usize,
        row: usize,
    },
    /// Botão solto sobre o terminal durante um arrasto vindo do explorador.
    DropHere,
}

#[derive(Default)]
struct WidgetState {
    dragging: bool,
    drag_moved: bool,
    /// Where the pointer is while a selection is being dragged.
    drag_position: Point,
    /// When the next step of scrolling past an edge is due.
    drag_scroll_at: Option<Instant>,
    /// The program has the left button: last cell reported to it.
    reported_cell: Option<(usize, usize)>,
    last_click_time: Option<Instant>,
    last_click_cell: Option<(usize, usize)>,
    click_count: u8,
    last_resized: Option<(SessionId, u16, u16)>,
    scroll_accum_y: f32,
    modifiers: keyboard::Modifiers,
    hovered_block: Option<BlockId>,
    hovered_action: Option<BlockAction>,
    hovered_card: Option<(BlockId, CardAction)>,
    /// Overflow menu opened by the `…` button of a block's action bar.
    menu: Option<BlockMenu>,
    /// Hyperlink OSC 8 sob o mouse: sublinhado forte e dica com o destino real.
    hovered_hyperlink: Option<TerminalHyperlink>,
}

/// Custom Iced widget rendering a real `alacritty_terminal` grid via cached canvas geometry.
pub struct TerminalWidget<'a, Message> {
    session: &'a TerminalSession,
    appearance: TerminalAppearance,
    focused: bool,
    blocks_mode: bool,
    link_detector: &'a LinkDetector,
    link_context: &'a WorkspaceLinkContext,
    on_event: fn(SessionId, TerminalEvent) -> Message,
    drop_target: bool,
}

impl<'a, Message> TerminalWidget<'a, Message> {
    pub fn new(
        session: &'a TerminalSession,
        appearance: TerminalAppearance,
        focused: bool,
        blocks_mode: bool,
        link_detector: &'a LinkDetector,
        link_context: &'a WorkspaceLinkContext,
        on_event: fn(SessionId, TerminalEvent) -> Message,
    ) -> Self {
        Self {
            session,
            appearance,
            focused,
            blocks_mode,
            link_detector,
            link_context,
            on_event,
            drop_target: false,
        }
    }

    /// Um arquivo está sendo arrastado do explorador: soltar aqui o digita no prompt.
    pub fn drop_target(mut self, active: bool) -> Self {
        self.drop_target = active;
        self
    }

    fn effective_blocks_mode(&self) -> bool {
        self.blocks_mode && !self.session.is_alt_screen()
    }

    fn inner_dimensions(bounds: Rectangle) -> (f32, f32) {
        let inner_w = (bounds.width - TERMINAL_LEFT_PADDING - TERMINAL_PADDING).max(0.0);
        let inner_h = (bounds.height - TERMINAL_PADDING * 2.0).max(0.0);
        (inner_w, inner_h)
    }

    pub fn grid_size_for_bounds(bounds: Rectangle, appearance: &TerminalAppearance) -> GridSize {
        let (inner_w, inner_h) = Self::inner_dimensions(bounds);
        GridSize::from_pixels(
            inner_w,
            inner_h,
            appearance.cell_width,
            appearance.cell_height,
        )
    }

    fn position_to_cell(&self, bounds: Rectangle, pos: Point) -> (usize, usize, Side) {
        let grid_size = self.session.size();
        let max_col = usize::from(grid_size.cols).saturating_sub(1);
        let max_row = usize::from(grid_size.rows).saturating_sub(1);

        let local_x = (pos.x - bounds.x - TERMINAL_LEFT_PADDING).max(0.0);
        let local_y = (pos.y - bounds.y - TERMINAL_PADDING).max(0.0);

        let col_f = local_x / self.appearance.cell_width;
        let row = if self.effective_blocks_mode() {
            BlockRowLayout::for_session(self.session, &self.appearance).row_for_y(local_y)
        } else {
            (local_y / self.appearance.cell_height).floor() as usize
        };

        let col = (col_f.floor() as usize).min(max_col);
        let row = row.min(max_row);
        let side = if col_f.fract() < 0.5 {
            Side::Left
        } else {
            Side::Right
        };

        (col, row, side)
    }

    fn drag_scroll_lines(&self, bounds: Rectangle, y: f32) -> i32 {
        drag_scroll_lines(
            y,
            bounds.y + TERMINAL_PADDING,
            bounds.y + bounds.height - TERMINAL_PADDING,
            self.appearance.cell_height,
        )
    }

    /// Leva a ponta da seleção em andamento até o mouse.
    fn extend_selection(&self, bounds: Rectangle, pos: Point, shell: &mut Shell<'_, Message>) {
        let (col, row, side) = self.position_to_cell(bounds, pos);
        shell.publish((self.on_event)(
            self.session.session_id,
            TerminalEvent::SelectionUpdate { col, row, side },
        ));
    }

    /// Conta ao programa o que o botão esquerdo fez, se ele pediu o mouse.
    fn report_mouse(
        &self,
        action: MouseAction,
        (col, row): (usize, usize),
        alt: bool,
        shell: &mut Shell<'_, Message>,
    ) {
        let mode = self.session.emulator().mode();
        let seq = encode_mouse_button_report(action, col, row, alt, mode);
        if !seq.is_empty() {
            shell.publish((self.on_event)(
                self.session.session_id,
                TerminalEvent::Mouse {
                    bytes: seq,
                    held: action != MouseAction::Release,
                },
            ));
        }
    }

    fn set_hover(
        &self,
        state: &mut WidgetState,
        block: Option<BlockId>,
        action: Option<BlockAction>,
        card: Option<(BlockId, CardAction)>,
        shell: &mut Shell<'_, Message>,
    ) {
        if state.hovered_block == block
            && state.hovered_action == action
            && state.hovered_card == card
        {
            return;
        }
        state.hovered_block = block;
        state.hovered_action = action;
        state.hovered_card = card;
        shell.publish((self.on_event)(
            self.session.session_id,
            TerminalEvent::HoverChanged,
        ));
    }

    /// Atualiza o hyperlink OSC 8 sob o mouse e pede um novo quadro quando muda.
    /// A dica é desenhada fora do cache, então o terminal não é redesenhado inteiro.
    fn set_hovered_hyperlink(
        &self,
        state: &mut WidgetState,
        link: Option<TerminalHyperlink>,
        shell: &mut Shell<'_, Message>,
    ) {
        if state.hovered_hyperlink != link {
            state.hovered_hyperlink = link;
            shell.request_redraw(window::RedrawRequest::NextFrame);
        }
    }

    /// Action button under `pos` (window coordinates) for the hovered or focused block.
    fn action_at(
        &self,
        hovered: Option<BlockId>,
        bounds: Rectangle,
        pos: Point,
    ) -> Option<(BlockId, BlockAction)> {
        if !self.effective_blocks_mode() {
            return None;
        }
        let target = bar_target_block(
            self.session,
            hovered,
            self.appearance.always_show_block_actions,
        )?;
        let (block, bar) = self.action_bar(target, bounds.width)?;
        let point = Point::new(pos.x - bounds.x, pos.y - bounds.y);
        action_hit_test(bar, block_actions(block.status), point).map(|action| (target, action))
    }

    /// A visible block and its action bar (widget coordinates), when the pane has room for it.
    fn action_bar(&self, id: BlockId, width: f32) -> Option<(&CommandBlock, Rectangle)> {
        let row_layout = BlockRowLayout::for_session(self.session, &self.appearance);
        let visible = visible_blocks(self.session, &row_layout)
            .into_iter()
            .find(|visible| visible.block.id == id)?;
        let bar = action_bar_rect(
            width,
            visible.y_top,
            self.appearance.cell_height,
            block_actions(visible.block.status).len(),
        );
        (bar.x > TERMINAL_LEFT_PADDING + 80.0).then_some((visible.block, bar))
    }

    /// Card under `pos` (window coordinates): its block and the button there, if any.
    fn card_at(&self, bounds: Rectangle, pos: Point) -> Option<(BlockId, Option<CardAction>)> {
        if !self.effective_blocks_mode() || !self.session.has_cards() {
            return None;
        }
        let point = Point::new(pos.x - bounds.x, pos.y - bounds.y);
        let row_layout = BlockRowLayout::for_session(self.session, &self.appearance);
        placed_cards(self.session, &row_layout, self.appearance, bounds.size())
            .into_iter()
            .find(|(_, card)| card.contains(point))
            .map(|(id, card)| (id, card.action_at(point)))
    }

    /// Sticky command header strip (block and widget-local rectangle), when one is pinned.
    fn sticky_strip(&self, bounds: Rectangle) -> Option<(BlockId, Rectangle)> {
        if !self.effective_blocks_mode() || !self.appearance.sticky_command_header {
            return None;
        }
        let row_layout = BlockRowLayout::for_session(self.session, &self.appearance);
        sticky_strip(self.session, &row_layout, &self.appearance, bounds.width)
            .map(|(block, rect)| (block.id, rect))
    }

    /// At the oldest line, the wheel first shows the rows that gaps and cards pushed above the
    /// canvas, and hides them again before the grid scrolls down. `None`: scroll the grid.
    fn overscroll_after(&self, lines: i32) -> Option<f32> {
        if !self.effective_blocks_mode() || !self.session.at_oldest_line() {
            return None;
        }
        let layout = BlockRowLayout::for_session(self.session, &self.appearance);
        let next = (layout.overscroll + lines as f32 * self.appearance.cell_height)
            .clamp(0.0, layout.pushed_out);
        (next != layout.overscroll).then_some(next)
    }

    /// How far the grid scrolls for the view to move `lines` rows: the folded ones do not show, and
    /// the wheel would seem stuck while it goes through them.
    fn lines_past_folds(&self, lines: i32) -> i32 {
        if !self.effective_blocks_mode() {
            return lines;
        }
        let emu = self.session.emulator();
        let (top, end) = emu.viewport_abs_line_range();
        let last = (emu.history_size() + usize::from(emu.size().rows)) as i64 - 1;
        let folds: Vec<CollapsedOutput> = self
            .session
            .blocks()
            .blocks()
            .iter()
            .filter(|block| !self.session.is_block_expanded(block.id))
            .filter_map(|block| CollapsedOutput::for_block(self.session, &self.appearance, block))
            .collect();
        past_folds(lines, (top, end), last, &folds)
    }

    fn maybe_publish_resize(
        &self,
        state: &mut WidgetState,
        bounds: Rectangle,
        shell: &mut Shell<'_, Message>,
    ) {
        if bounds.width < 1.0 || bounds.height < 1.0 {
            return;
        }
        let (inner_width, inner_height) = Self::inner_dimensions(bounds);
        let target = Self::grid_size_for_bounds(bounds, &self.appearance);
        let current = self.session.size();
        let key = (self.session.session_id, target.cols, target.rows);

        if target != current && state.last_resized != Some(key) {
            state.last_resized = Some(key);
            shell.publish((self.on_event)(
                self.session.session_id,
                TerminalEvent::Resize {
                    cols: target.cols,
                    rows: target.rows,
                    inner_width,
                    inner_height,
                },
            ));
        } else if target == current {
            state.last_resized = Some(key);
        }
    }
}

impl<Message> Widget<Message, Theme, Renderer> for TerminalWidget<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<WidgetState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(WidgetState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
    }

    fn on_event(
        &mut self,
        tree: &mut Tree,
        event: Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) -> event::Status {
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<WidgetState>();

        // Keep PTY and emulator grid dimensions synchronized with the widget's allocated bounds.
        self.maybe_publish_resize(state, bounds, shell);

        let session_id = self.session.session_id;

        match event {
            Event::Window(window::Event::Unfocused) => {
                state.dragging = false;
                if let Some(cell) = state.reported_cell.take() {
                    self.report_mouse(MouseAction::Release, cell, false, shell);
                }
                state.modifiers = keyboard::Modifiers::empty();
                self.set_hover(state, None, None, None, shell);
                event::Status::Ignored
            }
            Event::Window(window::Event::RedrawRequested(now)) if state.dragging => {
                let lines = self.drag_scroll_lines(bounds, state.drag_position.y);
                if lines == 0 {
                    state.drag_scroll_at = None;
                } else if let Some(at) = state.drag_scroll_at {
                    let mut next = at;
                    if now >= at {
                        let (col, row, side) = self.position_to_cell(bounds, state.drag_position);
                        shell.publish((self.on_event)(
                            session_id,
                            TerminalEvent::SelectionScroll {
                                lines,
                                col,
                                row,
                                side,
                            },
                        ));
                        next = now + DRAG_SCROLL_TICK;
                        state.drag_scroll_at = Some(next);
                    }
                    shell.request_redraw(window::RedrawRequest::At(next));
                }
                event::Status::Ignored
            }
            Event::Mouse(mouse::Event::CursorLeft) => {
                self.set_hover(state, None, None, None, shell);
                self.set_hovered_hyperlink(state, None, shell);
                event::Status::Ignored
            }
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.modifiers = modifiers;
                event::Status::Ignored
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position_over(bounds) {
                    if let Some((block_id, action)) =
                        self.action_at(state.hovered_block, bounds, pos)
                    {
                        let event = match self.action_bar(block_id, bounds.width) {
                            Some((block, _)) if action == BlockAction::More => {
                                state.menu = Some(BlockMenu::new(block_id, block.status));
                                state.hovered_block = Some(block_id);
                                state.hovered_action = None;
                                TerminalEvent::HoverChanged
                            }
                            _ => TerminalEvent::BlockAction(block_id, action),
                        };
                        shell.publish((self.on_event)(session_id, event));
                        return event::Status::Captured;
                    }

                    // A click on a card never reaches the text around it.
                    if let Some((block_id, action)) = self.card_at(bounds, pos) {
                        if let Some(action) = action {
                            shell.publish((self.on_event)(
                                session_id,
                                TerminalEvent::CardAction(block_id, action),
                            ));
                        }
                        return event::Status::Captured;
                    }

                    if let Some((block_id, strip)) = self.sticky_strip(bounds) {
                        if strip.contains(Point::new(pos.x - bounds.x, pos.y - bounds.y)) {
                            shell.publish((self.on_event)(
                                session_id,
                                TerminalEvent::ScrollToBlock(block_id),
                            ));
                            return event::Status::Captured;
                        }
                    }

                    let (col, row, side) = self.position_to_cell(bounds, pos);

                    if self.effective_blocks_mode() {
                        let row_layout =
                            BlockRowLayout::for_session(self.session, &self.appearance);
                        let local_y = (pos.y - bounds.y - TERMINAL_PADDING).max(0.0);
                        if let Some(block_id) = row_layout
                            .collapse_block_at_y(local_y)
                            .or_else(|| row_layout.disclosure_block_for_row(row))
                        {
                            shell.publish((self.on_event)(
                                session_id,
                                TerminalEvent::ToggleBlockExpanded(block_id),
                            ));
                            return event::Status::Captured;
                        }
                    }

                    // Ctrl+click (Cmd+click on macOS) opens path:line references in the editor.
                    if (state.modifiers.control() || state.modifiers.command())
                        && !state.modifiers.alt()
                    {
                        shell.publish((self.on_event)(
                            session_id,
                            TerminalEvent::CtrlClick {
                                col,
                                row,
                                shift: state.modifiers.shift(),
                            },
                        ));
                        return event::Status::Captured;
                    }

                    // O programa pediu o mouse (agente em tela cheia, vim, htop): ele recebe o
                    // clique e o arrasto, porque só ele sabe rolar o próprio texto enquanto
                    // seleciona. Com Shift, a seleção é a do Orbit.
                    if !state.modifiers.shift()
                        && self
                            .session
                            .emulator()
                            .mode()
                            .intersects(TermMode::MOUSE_MODE)
                    {
                        state.reported_cell = Some((col, row));
                        shell.publish((self.on_event)(session_id, TerminalEvent::SelectionClear));
                        self.report_mouse(
                            MouseAction::Press,
                            (col, row),
                            state.modifiers.alt(),
                            shell,
                        );
                        return event::Status::Captured;
                    }

                    // Shift+click: peek at a web link under the cursor. The click
                    // still starts a selection below, so plain text keeps working.
                    if state.modifiers.shift()
                        && !state.modifiers.control()
                        && !state.modifiers.command()
                        && !state.modifiers.alt()
                    {
                        shell.publish((self.on_event)(
                            session_id,
                            TerminalEvent::PeekClick { col, row },
                        ));
                    }

                    // Clicking the colored left gutter in Blocks Mode selects that block.
                    if self.effective_blocks_mode()
                        && (pos.x - bounds.x) <= TERMINAL_LEFT_PADDING + 2.0
                        && !self.session.blocks().blocks().is_empty()
                    {
                        let abs_line = self.session.emulator().viewport_row_to_abs_line(row);
                        shell.publish((self.on_event)(
                            session_id,
                            TerminalEvent::SelectBlockAtLine(abs_line),
                        ));
                        return event::Status::Captured;
                    }

                    let now = Instant::now();
                    let is_repeat = state
                        .last_click_time
                        .map(|t| now.duration_since(t) <= Duration::from_millis(DOUBLE_CLICK_MS))
                        .unwrap_or(false)
                        && state.last_click_cell == Some((col, row));

                    state.click_count = if is_repeat {
                        (state.click_count % 3) + 1
                    } else {
                        1
                    };
                    state.last_click_time = Some(now);
                    state.last_click_cell = Some((col, row));
                    state.dragging = true;
                    state.drag_moved = state.click_count > 1;
                    state.drag_position = pos;
                    state.drag_scroll_at = None;

                    let ty = match state.click_count {
                        2 => SelectionType::Semantic,
                        3 => SelectionType::Lines,
                        _ => SelectionType::Simple,
                    };

                    shell.publish((self.on_event)(
                        session_id,
                        TerminalEvent::SelectionStart { col, row, side, ty },
                    ));
                    return event::Status::Captured;
                }
                event::Status::Ignored
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) if state.dragging => {
                state.drag_moved = true;
                state.drag_position = position;
                self.extend_selection(bounds, position, shell);
                if self.drag_scroll_lines(bounds, position.y) == 0 {
                    state.drag_scroll_at = None;
                } else if state.drag_scroll_at.is_none() {
                    let at = Instant::now() + DRAG_SCROLL_TICK;
                    state.drag_scroll_at = Some(at);
                    shell.request_redraw(window::RedrawRequest::At(at));
                }
                event::Status::Captured
            }
            Event::Mouse(mouse::Event::CursorMoved { position })
                if state.reported_cell.is_some() =>
            {
                let (col, row, _) = self.position_to_cell(bounds, position);
                if state.reported_cell != Some((col, row)) {
                    state.reported_cell = Some((col, row));
                    let alt = state.modifiers.alt();
                    self.report_mouse(MouseAction::Drag, (col, row), alt, shell);
                }
                event::Status::Captured
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let hovered_block = if self.effective_blocks_mode() {
                    cursor.position_over(bounds).and_then(|pos| {
                        let (_, row, _) = self.position_to_cell(bounds, pos);
                        // Empty space below the last row (or far from any row) hovers nothing.
                        let row_layout =
                            BlockRowLayout::for_session(self.session, &self.appearance);
                        let row_top = TERMINAL_PADDING + row_layout.row_y(row);
                        let local_y = pos.y - bounds.y;
                        if local_y < row_top - self.appearance.density.block_pad_top
                            || local_y
                                > row_top
                                    + self.appearance.cell_height
                                    + self.appearance.density.block_pad_bottom
                        {
                            return None;
                        }
                        let abs_line = self.session.emulator().viewport_row_to_abs_line(row);
                        block_id_at_abs_line(self.session, abs_line)
                    })
                } else {
                    None
                };
                let hovered_action = cursor
                    .position_over(bounds)
                    .and_then(|pos| self.action_at(hovered_block, bounds, pos))
                    .map(|(_, action)| action);
                let hovered_card = cursor
                    .position_over(bounds)
                    .filter(|_| hovered_action.is_none())
                    .and_then(|pos| self.card_at(bounds, pos))
                    .and_then(|(id, action)| Some((id, action?)));
                self.set_hover(state, hovered_block, hovered_action, hovered_card, shell);
                let hovered_link = cursor.position_over(bounds).and_then(|pos| {
                    let (col, row, _) = self.position_to_cell(bounds, pos);
                    self.session.emulator().hyperlink_at(col, row)
                });
                self.set_hovered_hyperlink(state, hovered_link, shell);
                event::Status::Ignored
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if self.drop_target && !state.dragging && state.reported_cell.is_none() =>
            {
                if cursor.position_over(bounds).is_some() {
                    shell.publish((self.on_event)(session_id, TerminalEvent::DropHere));
                }
                event::Status::Ignored
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                if state.reported_cell.is_some() =>
            {
                if let Some(cell) = state.reported_cell.take() {
                    let alt = state.modifiers.alt();
                    self.report_mouse(MouseAction::Release, cell, alt, shell);
                }
                event::Status::Captured
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if state.dragging => {
                state.dragging = false;
                if !state.drag_moved && state.click_count == 1 {
                    shell.publish((self.on_event)(session_id, TerminalEvent::SelectionClear));
                    if state.modifiers.is_empty() {
                        if let Some((col, row)) = state.last_click_cell {
                            shell.publish((self.on_event)(
                                session_id,
                                TerminalEvent::PromptClick { col, row },
                            ));
                        }
                    }
                }
                event::Status::Captured
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                if cursor.position_over(bounds).is_none() {
                    return event::Status::Ignored;
                }

                let cell_height = self.appearance.cell_height;
                let lines = match delta {
                    ScrollDelta::Lines { y, .. } => {
                        if y.abs() < f32::EPSILON {
                            0
                        } else {
                            let scaled = (y * WHEEL_LINES_PER_NOTCH).round() as i32;
                            if scaled == 0 {
                                if y > 0.0 {
                                    1
                                } else {
                                    -1
                                }
                            } else {
                                scaled
                            }
                        }
                    }
                    ScrollDelta::Pixels { y, .. } => {
                        state.scroll_accum_y += y;
                        let whole = (state.scroll_accum_y / cell_height).trunc() as i32;
                        state.scroll_accum_y -= whole as f32 * cell_height;
                        whole
                    }
                };

                if lines != 0 {
                    let mode = self.session.emulator().mode();
                    if state.dragging {
                        // Rolar no meio de uma seleção aumenta a seleção.
                        shell.publish((self.on_event)(
                            session_id,
                            TerminalEvent::Scroll(Scroll::Delta(lines)),
                        ));
                        state.drag_moved = true;
                        self.extend_selection(bounds, state.drag_position, shell);
                    } else if mode.intersects(TermMode::MOUSE_MODE) && !state.modifiers.shift() {
                        // O programa pediu o mouse (TUI em tela cheia, como o Claude): a roda vai
                        // como evento de mouse e ele rola o proprio conteudo. Antes virava seta
                        // para cima/baixo, que no Claude navega o historico de mensagens.
                        // Shift+roda continua rolando o historico do Orbit.
                        let pos = cursor.position().unwrap_or(bounds.center());
                        let (col, row, _) = self.position_to_cell(bounds, pos);
                        let steps = wheel_steps(lines);
                        let seq = encode_mouse_wheel_report(steps, col, row, mode);
                        if !seq.is_empty() {
                            shell.publish((self.on_event)(
                                session_id,
                                TerminalEvent::Mouse {
                                    bytes: seq,
                                    held: state.reported_cell.is_some(),
                                },
                            ));
                        }
                    } else if mode.contains(TermMode::ALT_SCREEN)
                        && mode.contains(TermMode::ALTERNATE_SCROLL)
                    {
                        let seq = encode_mouse_wheel_alt_scroll(lines, mode);
                        if !seq.is_empty() {
                            shell.publish((self.on_event)(session_id, TerminalEvent::Input(seq)));
                        }
                    } else if let Some(pixels) = self.overscroll_after(lines) {
                        shell.publish((self.on_event)(
                            session_id,
                            TerminalEvent::Overscroll(pixels),
                        ));
                    } else {
                        let lines = self.lines_past_folds(lines);
                        shell.publish((self.on_event)(
                            session_id,
                            TerminalEvent::Scroll(Scroll::Delta(lines)),
                        ));
                    }
                }
                event::Status::Captured
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                modifiers,
                text,
                ..
            }) => {
                state.modifiers = modifiers;
                // Only the focused pane accepts keyboard input, and app shortcuts always win over PTY.
                // Block navigation shortcuts (Ctrl+Up/Down) only intercept when Blocks Mode is active.
                // Editor-only shortcuts (Ctrl+S/Ctrl+F) flow straight through to the PTY.
                if !self.focused {
                    return event::Status::Ignored;
                }
                if let Some(sc) = crate::shortcuts::match_shortcut(&key, &modified_key, modifiers) {
                    // Ctrl+F abre a busca no scrollback; na tela alternativa (vim, less) segue
                    // para o PTY como pagina-abaixo e a busca fica em Ctrl+Shift+F.
                    let find_here = sc == crate::shortcuts::AppShortcut::FindInFile
                        && !self.session.is_alt_screen();
                    // F2 renomeia a aba, mas na tela alternativa (mc, htop) e tecla do programa.
                    let program_key = sc == crate::shortcuts::AppShortcut::RenameTab
                        && self.session.is_alt_screen();
                    let should_intercept = find_here
                        || !program_key
                            && !sc.is_terminal_passthrough()
                            && (!sc.is_block_navigation() || self.effective_blocks_mode());
                    if should_intercept {
                        return event::Status::Ignored;
                    }
                }

                // → no fim do prompt aceita a sugestão em cinza ou a correção proativa.
                if matches!(key, keyboard::Key::Named(keyboard::key::Named::ArrowRight))
                    && modifiers.is_empty()
                {
                    if let Some(ghost) = self.session.ghost_suggestion() {
                        shell.publish((self.on_event)(
                            session_id,
                            TerminalEvent::Input(ghost.as_bytes().to_vec()),
                        ));
                        return event::Status::Captured;
                    }
                    if let Some((expected, fixed)) = self.session.proactive_correction() {
                        shell.publish((self.on_event)(
                            session_id,
                            TerminalEvent::ApplyProactiveCorrection {
                                expected: expected.to_string(),
                                fixed: fixed.to_string(),
                            },
                        ));
                        return event::Status::Captured;
                    }
                }

                let mode = self.session.emulator().mode();
                if let Some(action) =
                    map_iced_key(&key, &modified_key, modifiers, text.as_deref(), mode)
                {
                    let term_ev = match action {
                        KeyAction::Copy => TerminalEvent::Copy,
                        KeyAction::Paste => TerminalEvent::Paste,
                        KeyAction::Scroll(scroll) => TerminalEvent::Scroll(scroll),
                        KeyAction::SendBytes(bytes) => {
                            perf::record_input();
                            TerminalEvent::Input(bytes)
                        }
                    };
                    shell.publish((self.on_event)(session_id, term_ev));
                    return event::Status::Captured;
                }
                event::Status::Ignored
            }
            _ => event::Status::Ignored,
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        if let Some(pos) = cursor.position_over(layout.bounds()) {
            let state = tree.state.downcast_ref::<WidgetState>();
            if self
                .action_at(state.hovered_block, layout.bounds(), pos)
                .is_some()
            {
                return mouse::Interaction::Pointer;
            }
            if let Some((_, action)) = self.card_at(layout.bounds(), pos) {
                return match action {
                    Some(_) => mouse::Interaction::Pointer,
                    None => mouse::Interaction::default(),
                };
            }
            let local = Point::new(pos.x - layout.bounds().x, pos.y - layout.bounds().y);
            if self
                .sticky_strip(layout.bounds())
                .is_some_and(|(_, strip)| strip.contains(local))
            {
                return mouse::Interaction::Pointer;
            }
            if (state.modifiers.control() || state.modifiers.command()) && !state.modifiers.alt() {
                mouse::Interaction::Pointer
            } else {
                mouse::Interaction::Text
            }
        } else {
            mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if bounds.width < 1.0 || bounds.height < 1.0 {
            return;
        }

        let effective_blocks = self.effective_blocks_mode();
        let appearance = self.appearance;
        let state = tree.state.downcast_ref::<WidgetState>();
        let hover = Hover {
            block: state.menu.map(|menu| menu.block).or(state.hovered_block),
            action: state.hovered_action,
            card: state.hovered_card,
            menu_open: state.menu.is_some(),
        };
        let link_detector = self.link_detector;
        let link_context = self.link_context;
        let mut rebuilt = None;
        let geometry = self.session.cache().draw(renderer, bounds.size(), |frame| {
            let started = perf::enabled().then(Instant::now);
            draw_terminal(
                frame,
                self.session,
                bounds.size(),
                effective_blocks,
                appearance,
                link_detector,
                link_context,
                hover,
            );
            rebuilt = started.map(|at| at.elapsed());
        });
        perf::record_frame(rebuilt);

        let action_bar_overlay = effective_blocks
            .then(|| {
                let target = bar_target_block(
                    self.session,
                    hover.block,
                    appearance.always_show_block_actions,
                )?;
                let row_layout = BlockRowLayout::for_session(self.session, &appearance);
                let visible = visible_blocks(self.session, &row_layout)
                    .into_iter()
                    .find(|visible| visible.block.id == target)?;
                let actions = block_actions(visible.block.status);
                let bar = action_bar_rect(
                    bounds.width,
                    visible.y_top,
                    appearance.cell_height,
                    actions.len(),
                );
                if bar.x <= TERMINAL_LEFT_PADDING + 80.0 {
                    return None;
                }
                let hovered = hover.block.and(hover.action);
                let card = row_layout.card_bottom(target).is_some();
                let mut frame = Frame::new(renderer, bounds.size());
                draw_action_bar(
                    &mut frame,
                    bar,
                    actions,
                    appearance,
                    hovered,
                    hover.menu_open,
                    card,
                );
                Some(frame.into_geometry())
            })
            .flatten();

        let hyperlink_overlay = state.hovered_hyperlink.as_ref().map(|link| {
            let mut frame = Frame::new(renderer, bounds.size());
            let row_layout = if effective_blocks {
                BlockRowLayout::for_session(self.session, &appearance)
            } else {
                BlockRowLayout::linear(self.session, appearance.cell_height)
            };
            draw_hyperlink_hover(&mut frame, appearance, &row_layout, bounds.size(), link);
            frame.into_geometry()
        });

        renderer.with_translation(Vector::new(bounds.x, bounds.y), |renderer| {
            renderer.draw_geometry(geometry);
        });
        // Separate layer above terminal text so the floating action bar and hyperlink
        // tooltips are never overpainted by terminal glyphs. The layer is always emitted
        // (even when empty) so the layer count stays constant for tiny-skia damage tracking.
        renderer.with_layer(bounds, |renderer| {
            if let Some(overlay) = action_bar_overlay {
                renderer.with_translation(Vector::new(bounds.x, bounds.y), |renderer| {
                    renderer.draw_geometry(overlay);
                });
            }
            if let Some(overlay) = hyperlink_overlay {
                renderer.with_translation(Vector::new(bounds.x, bounds.y), |renderer| {
                    renderer.draw_geometry(overlay);
                });
            }
        });
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'_>,
        _renderer: &Renderer,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let state = tree.state.downcast_mut::<WidgetState>();
        let menu = state.menu?;
        let bounds = layout.bounds() + translation;
        let anchor = self
            .effective_blocks_mode()
            .then(|| self.action_bar(menu.block, bounds.width))
            .flatten();
        // The block scrolled away, the pane got too narrow or a full-screen program started.
        let Some((block, bar)) = anchor else {
            state.menu = None;
            return None;
        };
        Some(
            BlockMenuOverlay {
                menu: &mut state.menu,
                bar: bar + Vector::new(bounds.x, bounds.y),
                bookmarked: block.bookmarked,
                appearance: self.appearance,
                session_id: self.session.session_id,
                on_event: self.on_event,
            }
            .into(),
        )
    }
}

impl<'a, Message: 'a> From<TerminalWidget<'a, Message>> for Element<'a, Message, Theme, Renderer> {
    fn from(widget: TerminalWidget<'a, Message>) -> Self {
        Element::new(widget)
    }
}

#[inline]
fn rgb_to_color(rgb: Rgb) -> Color {
    Color::from_rgb8(rgb.r, rgb.g, rgb.b)
}

/// Cursor shape to draw, combining the user's preference with what the
/// program asked for. `None` draws nothing.
///
/// The emulator reports `Block` both for its default and for an explicit
/// DECSCUSR block request, so the preference replaces `Block`; any other
/// shape a program requests (beam, underline, hollow, hidden) wins while
/// it lasts, as before this setting existed. An unfocused pane keeps the
/// hollow outline, and blinking only hides the focused cursor.
fn effective_cursor_shape(
    preferred: TerminalCursorStyle,
    requested: CursorShape,
    focused: bool,
    blink: bool,
    blink_visible: bool,
) -> Option<CursorShape> {
    if requested == CursorShape::Hidden {
        return None;
    }
    if !focused {
        return Some(CursorShape::HollowBlock);
    }
    if blink && !blink_visible {
        return None;
    }
    Some(match requested {
        CursorShape::Block => match preferred {
            TerminalCursorStyle::Block => CursorShape::Block,
            TerminalCursorStyle::Beam => CursorShape::Beam,
            TerminalCursorStyle::Underline => CursorShape::Underline,
        },
        other => other,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RunStyle {
    fg: Rgb,
    bold: bool,
    italic: bool,
}

struct TextRun {
    row: usize,
    y: f32,
    start_col: usize,
    style: RunStyle,
    text: String,
}

impl TextRun {
    fn flush(&mut self, frame: &mut Frame, appearance: TerminalAppearance) {
        let trimmed = self.text.trim_end_matches(' ').len();
        self.text.truncate(trimmed);
        if self.text.is_empty() {
            return;
        }
        let x = TERMINAL_LEFT_PADDING + self.start_col as f32 * appearance.cell_width;
        let y = TERMINAL_PADDING + self.y;
        let shaping = run_shaping(appearance.ligatures, &self.text);
        frame.fill_text(CanvasText {
            content: std::mem::take(&mut self.text),
            position: Point::new(x, y),
            color: rgb_to_color(self.style.fg),
            size: Pixels(appearance.font_size),
            line_height: LineHeight::Absolute(Pixels(appearance.cell_height)),
            font: appearance.font_for_style(self.style.bold, self.style.italic),
            horizontal_alignment: alignment::Horizontal::Left,
            vertical_alignment: alignment::Vertical::Top,
            shaping,
        });
    }
}

/// Moldagem do texto de uma linha: a basica e mais rapida, mas so a avancada aplica as
/// ligaduras da fonte. Com ligaduras ligadas, usa a avancada so onde ha pontuacao que
/// pode virar ligadura; palavras e numeros seguem pela basica.
fn run_shaping(ligatures: bool, text: &str) -> Shaping {
    if ligatures && text.bytes().any(is_ligature_byte) {
        Shaping::Advanced
    } else {
        Shaping::Basic
    }
}

fn is_ligature_byte(b: u8) -> bool {
    matches!(
        b,
        b'=' | b'-'
            | b'<'
            | b'>'
            | b'!'
            | b'&'
            | b'|'
            | b'+'
            | b'*'
            | b'/'
            | b':'
            | b'.'
            | b'~'
            | b'#'
            | b'%'
            | b'?'
            | b'_'
            | b'$'
            | b'^'
            | b'@'
            | b'\\'
            | b'['
            | b']'
            | b'{'
            | b'}'
            | b';'
    )
}

struct BgRun {
    row: usize,
    y: f32,
    start_col: usize,
    col_span: usize,
    color: Rgb,
}

impl BgRun {
    fn flush(&mut self, frame: &mut Frame, appearance: TerminalAppearance) {
        if self.col_span == 0 {
            return;
        }
        let x = TERMINAL_LEFT_PADDING + self.start_col as f32 * appearance.cell_width;
        let y = TERMINAL_PADDING + self.y;
        let width = self.col_span as f32 * appearance.cell_width;
        frame.fill_rectangle(
            Point::new(x, y),
            Size::new(width.ceil(), appearance.cell_height),
            rgb_to_color(self.color),
        );
        self.col_span = 0;
    }
}

/// What the mouse is over, for the parts of the canvas that react to it.
#[derive(Clone, Copy, Default)]
struct Hover {
    block: Option<BlockId>,
    action: Option<BlockAction>,
    card: Option<(BlockId, CardAction)>,
    /// The overflow menu of `block` is open: its button stays lit.
    menu_open: bool,
}

#[allow(clippy::too_many_arguments)]
fn draw_terminal(
    frame: &mut Frame,
    session: &TerminalSession,
    size: Size,
    blocks_mode: bool,
    appearance: TerminalAppearance,
    link_detector: &LinkDetector,
    link_context: &WorkspaceLinkContext,
    hover: Hover,
) {
    let palette = appearance.palette();
    let default_bg_color = rgb_to_color(palette.default_bg);
    let transparent_bg = appearance.tokens.transparent_terminal_bg;
    if !transparent_bg {
        frame.fill_rectangle(Point::ORIGIN, size, default_bg_color);
    }

    let emu = session.emulator();
    let row_layout = if blocks_mode {
        BlockRowLayout::for_session(session, &appearance)
    } else {
        BlockRowLayout::linear(session, appearance.cell_height)
    };
    let cell_w = appearance.cell_width;
    let cell_h = appearance.cell_height;
    // The sticky command header covers the top row; its text must not bleed through the strip.
    let sticky_row = (blocks_mode && appearance.sticky_command_header)
        .then(|| sticky_strip(session, &row_layout, &appearance, size.width))
        .flatten()
        .map(|_| first_whole_row(&row_layout));

    // Draw Warp-style block backgrounds, dividers, and colored left gutters behind terminal text.
    if blocks_mode {
        draw_block_underlay(
            frame,
            session,
            size,
            appearance,
            &row_layout,
            focus_block_id(session, hover.block),
        );
    }

    draw_inline_images(frame, session, size, &row_layout, cell_w, cell_h);

    let content = emu.renderable_content();
    let display_offset = content.display_offset;
    let cursor = content.cursor;
    let selection = content.selection;
    let colors = content.colors;
    let cursor_vp = point_to_viewport(display_offset, cursor.point);
    let cursor_shape = effective_cursor_shape(
        appearance.cursor_style,
        cursor.shape,
        emu.is_focused(),
        appearance.cursor_blink,
        appearance.cursor_blink_visible,
    );
    let cursor_is_filled_block = cursor_shape == Some(CursorShape::Block) && cursor_vp.is_some();

    // Ocorrencia atual da busca: texto em contraste sobre o fundo de acento.
    let current_hit = session
        .search()
        .and_then(|s| s.index.current())
        .and_then(|hit| {
            let (top, bottom) = emu.viewport_abs_line_range();
            (hit.abs_line >= top && hit.abs_line < bottom).then(|| {
                (
                    (hit.abs_line - top) as usize,
                    hit.start_col,
                    hit.start_col + hit.len,
                )
            })
        });

    // Seleção rápida: as letras do rótulo trocam o começo do alvo, no acento do tema.
    let quick_select = session.quick_select();
    let quick_label_bg = Rgb {
        r: (appearance.tokens.accent.r * 255.0).round() as u8,
        g: (appearance.tokens.accent.g * 255.0).round() as u8,
        b: (appearance.tokens.accent.b * 255.0).round() as u8,
    };

    // Lines where a folded output ends right before a prompt: only the prompt shows.
    let covered_rows: Vec<usize> = row_layout.covered_rows().collect();

    let mut bg_run: Option<BgRun> = None;
    let mut text_run: Option<TextRun> = None;
    let mut cursor_cell_char: Option<(char, bool, bool)> = None;

    // Segredos na tela: as células deles saem como pontos (o texto da grade não muda).
    let secret_cols: Vec<Vec<std::ops::Range<usize>>> = if appearance.hide_secrets {
        (0..usize::from(emu.size().rows))
            .map(|row| secret_columns(&emu.visible_line_text(row)))
            .collect()
    } else {
        Vec::new()
    };
    let secret_fg = Rgb {
        r: (appearance.tokens.text_muted.r * 255.0).round() as u8,
        g: (appearance.tokens.text_muted.g * 255.0).round() as u8,
        b: (appearance.tokens.text_muted.b * 255.0).round() as u8,
    };

    // Track visible viewport rows for smart-link detection & underlining.
    let grid_rows = usize::from(emu.size().rows);
    let mut visible_rows: Vec<(String, Vec<(usize, usize)>)> =
        vec![(String::new(), Vec::new()); grid_rows];

    for indexed in content.display_iter {
        let Some(vp) = point_to_viewport(display_offset, indexed.point) else {
            continue;
        };
        let row = vp.line;
        if row_layout.is_hidden_row(row)
            || row_layout.disclosure_block_for_row(row).is_some()
            || sticky_row.is_some_and(|top| row <= top)
            || TERMINAL_PADDING + row_layout.row_y(row) < 0.0
        {
            continue;
        }
        let col = vp.column.0;
        if covered_rows.contains(&row) && row_layout.covers(row, col) {
            continue;
        }
        let cell = indexed.cell;
        let flags = cell.flags;

        let is_selected = selection
            .map(|sel| sel.contains_cell(&indexed, cursor.point, cursor.shape))
            .unwrap_or(false);

        let (mut fg, mut bg) = palette.resolve_cell_colors(cell.fg, cell.bg, flags, colors);
        if is_selected {
            bg = palette.selection_bg;
            if fg == bg {
                fg = palette.default_fg;
            }
        }
        if current_hit.is_some_and(|(r, start, end)| r == row && col >= start && col < end) {
            fg = palette.default_bg;
        }
        let quick_label = quick_select.and_then(|qs| {
            qs.plan
                .label_char_at(emu.viewport_row_to_abs_line(row), col, &qs.typed)
        });
        if quick_label.is_some() {
            bg = quick_label_bg;
            fg = palette.default_bg;
        }

        // Batch adjacent non-default background cells on the same row.
        // When a background image is active, cells with the default terminal background remain
        // transparent so the image shows through, while explicit ANSI backgrounds stay opaque.
        let is_default_bg = !is_selected
            && !flags.contains(CellFlags::INVERSE)
            && matches!(cell.bg, AnsiColor::Named(NamedColor::Background));
        let paint_cell_bg = quick_label.is_some()
            || if transparent_bg {
                !is_default_bg
            } else {
                bg != palette.default_bg
            };

        if paint_cell_bg {
            match bg_run.as_mut() {
                Some(run)
                    if run.row == row && run.start_col + run.col_span == col && run.color == bg =>
                {
                    run.col_span += 1;
                }
                _ => {
                    if let Some(mut prev) = bg_run.take() {
                        prev.flush(frame, appearance);
                    }
                    bg_run = Some(BgRun {
                        row,
                        y: row_layout.row_y(row),
                        start_col: col,
                        col_span: 1,
                        color: bg,
                    });
                }
            }
        } else if let Some(mut prev) = bg_run.take() {
            prev.flush(frame, appearance);
        }

        // Skip trailing spacer of double-width glyphs after painting its background.
        if flags.contains(CellFlags::WIDE_CHAR_SPACER)
            || flags.contains(CellFlags::LEADING_WIDE_CHAR_SPACER)
        {
            if let Some(mut prev) = text_run.take() {
                prev.flush(frame, appearance);
            }
            continue;
        }

        let bold = flags.contains(CellFlags::BOLD) || quick_label.is_some();
        let italic = flags.contains(CellFlags::ITALIC);
        let is_secret = secret_cols
            .get(row)
            .is_some_and(|ranges| ranges.iter().any(|r| r.contains(&col)));
        let c = if is_secret { '•' } else { cell.c };
        if is_secret {
            fg = secret_fg;
        }

        if cursor_is_filled_block && cursor_vp == Some(vp) {
            cursor_cell_char = Some((c, bold, italic));
        }

        let has_zerowidth = cell.zerowidth().is_some_and(|zw| !zw.is_empty());
        let is_wide = flags.contains(CellFlags::WIDE_CHAR);
        let cell_span = if is_wide { 2.0 } else { 1.0 };

        if let Some((row_text, col_map)) = visible_rows.get_mut(row) {
            let next_col = col_map
                .last()
                .map(|&(c_start, c_span)| c_start + c_span)
                .unwrap_or(0);
            if col > next_col {
                for gap_col in next_col..col {
                    row_text.push(' ');
                    col_map.push((gap_col, 1));
                }
            }
            let ch = if c == '\0' { ' ' } else { c };
            row_text.push(ch);
            col_map.push((col, if is_wide { 2 } else { 1 }));
        }

        // Draw cell text: batch printable ASCII runs; draw non-ASCII/wide/combining cells individually.
        let c = quick_label.unwrap_or(c);
        let has_zerowidth = has_zerowidth && quick_label.is_none();
        if c != ' ' || has_zerowidth {
            let is_simple_ascii = c.is_ascii_graphic() && !is_wide && !has_zerowidth;
            let style = RunStyle { fg, bold, italic };

            if is_simple_ascii {
                match text_run.as_mut() {
                    Some(run)
                        if run.row == row
                            && run.start_col + run.text.len() == col
                            && run.style == style =>
                    {
                        run.text.push(c);
                    }
                    _ => {
                        if let Some(mut prev) = text_run.take() {
                            prev.flush(frame, appearance);
                        }
                        let mut s = String::with_capacity(32);
                        s.push(c);
                        text_run = Some(TextRun {
                            row,
                            y: row_layout.row_y(row),
                            start_col: col,
                            style,
                            text: s,
                        });
                    }
                }
            } else {
                if let Some(mut prev) = text_run.take() {
                    prev.flush(frame, appearance);
                }
                let mut glyph = String::with_capacity(8);
                glyph.push(c);
                if let Some(zw) = cell.zerowidth() {
                    for &extra in zw {
                        glyph.push(extra);
                    }
                }
                let x = TERMINAL_LEFT_PADDING + col as f32 * cell_w;
                let y = TERMINAL_PADDING + row_layout.row_y(row);
                let font = appearance.font_for_style(bold, italic);
                if draw_media_symbol(
                    frame,
                    &glyph,
                    Point::new(x, y),
                    appearance,
                    rgb_to_color(fg),
                ) {
                    // Já desenhado, no tamanho da célula.
                }
                // Sem fonte ainda: a célula fica vazia até a busca em segundo plano responder.
                else if let Some((font, shaping)) = glyph_font::for_glyph(&glyph, font) {
                    frame.fill_text(CanvasText {
                        content: glyph,
                        position: Point::new(x, y),
                        color: rgb_to_color(fg),
                        size: Pixels(appearance.font_size),
                        line_height: LineHeight::Absolute(Pixels(cell_h)),
                        font,
                        horizontal_alignment: alignment::Horizontal::Left,
                        vertical_alignment: alignment::Vertical::Top,
                        shaping,
                    });
                }
            }
        } else if let Some(run) = text_run
            .as_mut()
            .filter(|run| run.row == row && run.start_col + run.text.len() == col)
        {
            // Espaco no meio de uma linha: entra no mesmo texto (a fonte e monoespacada), em
            // vez de quebrar uma linha em um texto por palavra. Os espacos do fim saem no flush.
            run.text.push(' ');
        } else if let Some(mut prev) = text_run.take() {
            prev.flush(frame, appearance);
        }

        // Underlines and strikeout decorations.
        if flags.intersects(CellFlags::ALL_UNDERLINES | CellFlags::STRIKEOUT) {
            let x = TERMINAL_LEFT_PADDING + col as f32 * cell_w;
            let y = TERMINAL_PADDING + row_layout.row_y(row);
            let width = cell_span * cell_w;
            let deco_rgb = cell
                .underline_color()
                .map(|c| palette.resolve_color(c, colors))
                .unwrap_or(fg);
            let deco_color = rgb_to_color(deco_rgb);

            if flags.contains(CellFlags::DOUBLE_UNDERLINE) {
                frame.fill_rectangle(
                    Point::new(x, y + cell_h - 4.0),
                    Size::new(width, 1.0),
                    deco_color,
                );
                frame.fill_rectangle(
                    Point::new(x, y + cell_h - 1.5),
                    Size::new(width, 1.0),
                    deco_color,
                );
            } else if flags.intersects(CellFlags::ALL_UNDERLINES) {
                frame.fill_rectangle(
                    Point::new(x, y + cell_h - 2.0),
                    Size::new(width, 1.0),
                    deco_color,
                );
            }

            if flags.contains(CellFlags::STRIKEOUT) {
                frame.fill_rectangle(
                    Point::new(x, y + (cell_h * 0.52).round()),
                    Size::new(width, 1.0),
                    rgb_to_color(fg),
                );
            }
        }
    }

    if let Some(mut prev) = bg_run.take() {
        prev.flush(frame, appearance);
    }
    if let Some(mut prev) = text_run.take() {
        prev.flush(frame, appearance);
    }

    if blocks_mode {
        draw_collapsed_output_labels(frame, appearance, &row_layout);
    }

    // Underline detected smart links (URLs, AB#1234, #123, owner/repo#123, path:line, [[note]]).
    let link_underline_color = Color::from_rgba(
        appearance.tokens.accent.r,
        appearance.tokens.accent.g,
        appearance.tokens.accent.b,
        0.72,
    );
    for (row, (row_text, col_map)) in visible_rows.iter().enumerate() {
        if row_text.trim().is_empty() {
            continue;
        }
        let detected = link_detector.detect_in_line(row_text, link_context);
        for link in detected {
            if link.char_range.is_empty() || link.char_range.end > col_map.len() {
                continue;
            }
            let start_col = col_map[link.char_range.start].0;
            let (end_col, end_span) = col_map[link.char_range.end - 1];
            let span_cols = (end_col + end_span).saturating_sub(start_col);
            if span_cols == 0 {
                continue;
            }
            let x = TERMINAL_LEFT_PADDING + start_col as f32 * cell_w;
            let y = TERMINAL_PADDING + row_layout.row_y(row);
            frame.fill_rectangle(
                Point::new(x, y + cell_h - 1.5),
                Size::new(span_cols as f32 * cell_w, 1.0),
                link_underline_color,
            );
        }
    }

    // Hyperlinks explícitos (OSC 8): mesmo sublinhado discreto dos links inteligentes.
    for row in 0..grid_rows {
        if row_layout.is_hidden_row(row) || row_layout.disclosure_block_for_row(row).is_some() {
            continue;
        }
        for link in emu.row_hyperlinks(row) {
            let span = link.cols.end.saturating_sub(link.cols.start);
            if span == 0 {
                continue;
            }
            frame.fill_rectangle(
                Point::new(
                    TERMINAL_LEFT_PADDING + link.cols.start as f32 * cell_w,
                    TERMINAL_PADDING + row_layout.row_y(row) + cell_h - 1.5,
                ),
                Size::new(span as f32 * cell_w, 1.0),
                link_underline_color,
            );
        }
    }

    // Sugestão em cinza depois do cursor do prompt (histórico do workspace), ou correção proativa.
    if let (Some(vp), 0) = (cursor_vp, display_offset) {
        let free = usize::from(emu.size().cols).saturating_sub(vp.column.0);
        let hint = if let Some(ghost) = session.ghost_suggestion() {
            Some((ghost.to_string(), appearance.tokens.text_muted))
        } else {
            session.proactive_correction().map(|(_, fixed)| {
                (
                    format!("  → {}", fixed.trim_start()),
                    appearance.tokens.warning,
                )
            })
        };
        if let Some((text_hint, color)) = hint {
            let shown: String = text_hint.chars().take(free).collect();
            if !shown.is_empty() && !row_layout.is_hidden_row(vp.line) {
                frame.fill_text(CanvasText {
                    content: shown,
                    position: Point::new(
                        TERMINAL_LEFT_PADDING + vp.column.0 as f32 * cell_w,
                        TERMINAL_PADDING + row_layout.row_y(vp.line),
                    ),
                    color,
                    size: Pixels(appearance.font_size),
                    line_height: LineHeight::Absolute(Pixels(cell_h)),
                    font: appearance.font_for_style(false, false),
                    horizontal_alignment: alignment::Horizontal::Left,
                    vertical_alignment: alignment::Vertical::Top,
                    shaping: Shaping::Advanced,
                });
            }
        }
    }

    // Draw terminal cursor.
    if let Some(effective_shape) = cursor_shape {
        if let Some(vp) =
            cursor_vp.filter(|vp| vp.line < grid_rows && !row_layout.is_hidden_row(vp.line))
        {
            let x = TERMINAL_LEFT_PADDING + vp.column.0 as f32 * cell_w;
            let y = TERMINAL_PADDING + row_layout.row_y(vp.line);
            let cursor_rgb = palette.resolve_color(AnsiColor::Named(NamedColor::Cursor), colors);
            let cursor_color = rgb_to_color(cursor_rgb);

            match effective_shape {
                CursorShape::Block => {
                    frame.fill_rectangle(Point::new(x, y), Size::new(cell_w, cell_h), cursor_color);
                    if let Some((ch, bold, italic)) = cursor_cell_char {
                        let glyph = ch.to_string();
                        let font = appearance.font_for_style(bold, italic);
                        let style = if ch.is_ascii() {
                            Some((font, Shaping::Basic))
                        } else {
                            glyph_font::for_glyph(&glyph, font)
                        };
                        if let Some((font, shaping)) = style.filter(|_| ch != ' ') {
                            frame.fill_text(CanvasText {
                                content: glyph,
                                position: Point::new(x, y),
                                color: default_bg_color,
                                size: Pixels(appearance.font_size),
                                line_height: LineHeight::Absolute(Pixels(cell_h)),
                                font,
                                horizontal_alignment: alignment::Horizontal::Left,
                                vertical_alignment: alignment::Vertical::Top,
                                shaping,
                            });
                        }
                    }
                }
                CursorShape::HollowBlock => {
                    let rect = Path::rectangle(
                        Point::new(x + 0.5, y + 0.5),
                        Size::new(cell_w - 1.0, cell_h - 1.0),
                    );
                    frame.stroke(
                        &rect,
                        Stroke::default().with_color(cursor_color).with_width(1.2),
                    );
                }
                CursorShape::Underline => {
                    frame.fill_rectangle(
                        Point::new(x, y + cell_h - 2.0),
                        Size::new(cell_w, 2.0),
                        cursor_color,
                    );
                }
                CursorShape::Beam => {
                    frame.fill_rectangle(Point::new(x, y), Size::new(2.0, cell_h), cursor_color);
                }
                CursorShape::Hidden => {}
            }
        }
    }

    // Ocorrencias da busca no scrollback: fundo suave em todas as visiveis e anel no acento
    // na ocorrencia atual.
    if let Some(search) = session.search() {
        draw_search_highlights(frame, search, emu, &row_layout, appearance);
    }

    if appearance.prompt_chips {
        draw_prompt_chips(frame, session, size, appearance, &row_layout);
    }

    // Hover/focus background, metadata and the floating action bar go on top of the grid.
    if blocks_mode {
        if session.has_cards() {
            for (id, card) in placed_cards(session, &row_layout, appearance, size) {
                let hovered = hover.card.filter(|(over, _)| *over == id);
                card.draw(frame, hovered.map(|(_, action)| action));
            }
        }
        draw_block_overlay(frame, session, size, appearance, hover);
    }

    // Draw subtle scrollback indicator bar when viewing scrollback history.
    let history = emu.history_size();
    if history > 0 && display_offset > 0 {
        let tokens = &appearance.tokens;
        let screen_lines = usize::from(emu.size().rows).max(1);
        let total = (history + screen_lines) as f32;
        let track_h = (size.height - TERMINAL_PADDING * 2.0).max(20.0);
        let thumb_h = ((screen_lines as f32 / total) * track_h).clamp(24.0, track_h);
        let progress = 1.0 - (display_offset as f32 / history as f32).clamp(0.0, 1.0);
        let thumb_y = TERMINAL_PADDING + progress * (track_h - thumb_h);
        frame.fill_rectangle(
            Point::new(size.width - 6.0, thumb_y),
            Size::new(4.0, thumb_h),
            Color::from_rgba(
                tokens.text_muted.r,
                tokens.text_muted.g,
                tokens.text_muted.b,
                0.55,
            ),
        );
    }
}

/// Horizontal room the chips take, or `None` when they would cover the typed text.
fn prompt_chips_x(chip_widths: &[f32], gap: f32, right_edge: f32, text_end: f32) -> Option<f32> {
    if chip_widths.is_empty() {
        return None;
    }
    let total: f32 = chip_widths.iter().sum::<f32>() + gap * (chip_widths.len() - 1) as f32;
    let x = right_edge - total;
    (x >= text_end).then_some(x)
}

/// Chips de contexto à direita da linha do prompt, só quando o texto digitado não chega lá.
fn draw_prompt_chips(
    frame: &mut Frame,
    session: &TerminalSession,
    size: Size,
    appearance: TerminalAppearance,
    row_layout: &BlockRowLayout,
) {
    let chips = session.prompt_chips();
    let Some(row) = session.prompt_cursor_row() else {
        return;
    };
    if chips.is_empty() || row_layout.is_hidden_row(row) {
        return;
    }
    let cell_w = appearance.cell_width;
    let cell_h = appearance.cell_height;
    let font_size = (appearance.font_size * 0.85).max(9.0);
    let char_w = cell_w * 0.85;
    let pad = 6.0;
    let gap = 6.0;
    let widths: Vec<f32> = chips
        .iter()
        .map(|c| c.text.chars().count() as f32 * char_w + pad * 2.0)
        .collect();
    let used_cols = session
        .emulator()
        .visible_line_text(row)
        .chars()
        .count()
        .max(session.emulator().cursor_column() + 1);
    let text_end = TERMINAL_LEFT_PADDING + (used_cols + 2) as f32 * cell_w;
    let Some(mut x) = prompt_chips_x(&widths, gap, size.width - 16.0, text_end) else {
        return;
    };
    let tokens = &appearance.tokens;
    let y = TERMINAL_PADDING + row_layout.row_y(row) + 1.0;
    let h = (cell_h - 2.0).max(1.0);
    for (chip, width) in chips.iter().zip(widths) {
        let base = tokens.text_muted;
        frame.fill(
            &Path::rounded_rectangle(Point::new(x, y), Size::new(width, h), (h / 2.0).into()),
            Color::from_rgba(base.r, base.g, base.b, 0.22),
        );
        frame.fill_text(CanvasText {
            content: chip.text.clone(),
            position: Point::new(x + pad, y + h / 2.0),
            color: tokens.text_secondary,
            size: Pixels(font_size),
            line_height: LineHeight::Absolute(Pixels(h)),
            font: appearance.font_for_style(false, false),
            horizontal_alignment: alignment::Horizontal::Left,
            vertical_alignment: alignment::Vertical::Center,
            shaping: Shaping::Advanced,
        });
        x += width + gap;
    }
}
/// Columns of each secret in a visible row, where `line` has one char per column (as
/// `visible_line_text` gives it).
fn secret_columns(line: &str) -> Vec<std::ops::Range<usize>> {
    orbit_core::secrets::secret_ranges(line)
        .into_iter()
        .map(|range| {
            let start = line[..range.start].chars().count();
            start..start + line[range].chars().count()
        })
        .collect()
}

/// Destaca as ocorrencias visiveis da busca: a atual com fundo de acento quase opaco (o texto
/// dela sai em contraste no laco de celulas) e as demais com um fundo neutro discreto.
fn draw_search_highlights(
    frame: &mut Frame,
    search: &super::TerminalSearch,
    emu: &orbit_term::TerminalEmulator,
    row_layout: &BlockRowLayout,
    appearance: TerminalAppearance,
) {
    let (top, bottom) = emu.viewport_abs_line_range();
    let tokens = appearance.tokens;
    let current = search.index.current();
    let other = Color {
        a: 0.16,
        ..tokens.text_primary
    };
    let current_bg = Color {
        a: 0.92,
        ..tokens.accent
    };
    for hit in search.index.visible(top, bottom) {
        let row = (hit.abs_line - top) as usize;
        if row_layout.is_hidden_row(row) || row_layout.disclosure_block_for_row(row).is_some() {
            continue;
        }
        let x = TERMINAL_LEFT_PADDING + hit.start_col as f32 * appearance.cell_width;
        let y = TERMINAL_PADDING + row_layout.row_y(row);
        let w = (hit.len as f32 * appearance.cell_width).ceil();
        let color = if current == Some(*hit) {
            current_bg
        } else {
            other
        };
        frame.fill_rectangle(
            Point::new(x, y),
            Size::new(w, appearance.cell_height),
            color,
        );
    }
}

fn block_has_grid_anchor(block: &orbit_core::CommandBlock) -> bool {
    block.prompt_start_line.is_some()
        || block.command_start_line.is_some()
        || block.output_start_line.is_some()
}

fn block_id_at_abs_line(session: &TerminalSession, abs_line: i64) -> Option<BlockId> {
    let cursor_abs = session.emulator().cursor_abs_line();
    session
        .blocks()
        .blocks()
        .iter()
        .rev()
        .filter(|block| block_has_grid_anchor(block))
        .find(|block| {
            let (start, end) = block_visual_span(block, cursor_abs);
            (start..end).contains(&abs_line)
        })
        .map(|block| block.id)
}

/// Block that owns the hover/keyboard focus visuals: the hovered block, else the one focused by
/// keyboard navigation.
fn focus_block_id(session: &TerminalSession, hovered: Option<BlockId>) -> Option<BlockId> {
    hovered.or_else(|| session.focused_block())
}

/// Pure rule for which block owns the action bar: hover first, then keyboard focus, then (only
/// with "always show actions") the latest block that already ran. `latest` is that block.
fn pick_bar_target(
    hovered: Option<BlockId>,
    focused: Option<BlockId>,
    always_show: bool,
    latest: Option<BlockId>,
) -> Option<BlockId> {
    hovered
        .or(focused)
        .or(if always_show { latest } else { None })
}

/// Latest block with a live or finished command (running, succeeded or failed).
fn latest_actionable_block(session: &TerminalSession) -> Option<BlockId> {
    session
        .blocks()
        .blocks()
        .iter()
        .rev()
        .filter(|block| block_has_grid_anchor(block))
        .find(|block| !matches!(block.status, BlockStatus::Pending))
        .map(|block| block.id)
}

fn bar_target_block(
    session: &TerminalSession,
    hovered: Option<BlockId>,
    always_show: bool,
) -> Option<BlockId> {
    pick_bar_target(
        hovered,
        session.focused_block(),
        always_show,
        always_show
            .then(|| latest_actionable_block(session))
            .flatten(),
    )
}

/// Lines of output that stay visible before a finished block collapses the rest.
const COLLAPSE_OUTPUT_AFTER_LINES: i64 = 8;
/// Menos que isto não se recolhe: o "Mostrar mais" ocupa uma linha, e o clique não se paga.
const COLLAPSE_MIN_HIDDEN_LINES: i64 = 3;
/// Comfortable block gap; kept for tests (the live value comes from `DensityMetrics`).
#[cfg(test)]
const BLOCK_GAP_PX: f32 = crate::density::DensityMetrics::COMFORTABLE.block_pad_bottom
    + crate::density::DensityMetrics::COMFORTABLE.block_gap
    + crate::density::DensityMetrics::COMFORTABLE.block_pad_top;
/// The 2px status gutter sits 22px from the panel's left edge.
const BLOCK_GUTTER_X: f32 = 22.0;
const BLOCK_GUTTER_W: f32 = 2.0;
const ACTION_BUTTON_SIZE: f32 = 28.0;
const ACTION_BAR_PADDING: f32 = 2.0;
const ACTION_BAR_RIGHT_INSET: f32 = 28.0;
const ACTION_ICON_SIZE: f32 = 14.0;

/// Actions offered by the floating bar that appears on a hovered or focused block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockAction {
    FixWithAgent,
    ExplainError,
    Stop,
    CopyCommand,
    CopyOutput,
    CopyMarkdown,
    /// Filtrar as linhas da saída (ver `block_filter`).
    Filter,
    Rerun,
    /// Marca ou desmarca o bloco como favorito.
    Bookmark,
    /// Opens the overflow menu; handled by the widget, never sent to the app.
    More,
    /// Last row of the overflow menu: the command palette with the block selected.
    AllCommands,
}

impl BlockAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::FixWithAgent => tr("Corrigir com agente"),
            Self::ExplainError => tr("Explicar erro"),
            Self::Stop => tr("Parar"),
            Self::CopyCommand => tr("Copiar comando"),
            Self::CopyOutput => tr("Copiar saída"),
            Self::CopyMarkdown => tr("Copiar como Markdown"),
            Self::Filter => tr("Filtrar saída"),
            Self::Rerun => tr("Reexecutar"),
            Self::Bookmark => tr("Favoritar bloco"),
            Self::More => tr("Mais"),
            Self::AllCommands => tr("Mais comandos…"),
        }
    }

    /// Label in the overflow menu, where the bookmark row undoes itself.
    fn label_for(self, bookmarked: bool) -> &'static str {
        match self {
            Self::Bookmark if bookmarked => tr("Tirar dos favoritos"),
            _ => self.label(),
        }
    }
}

/// Buttons shown for a block, left to right: up to three actions, then the overflow menu with
/// the others (see [`block_menu`]).
pub fn block_actions(status: BlockStatus) -> &'static [BlockAction] {
    use BlockAction::*;
    match status {
        BlockStatus::Failed(_) => &[FixWithAgent, ExplainError, Rerun, More],
        BlockStatus::Running | BlockStatus::Pending => &[Stop, CopyOutput, More],
        BlockStatus::Succeeded => &[CopyCommand, CopyOutput, Rerun, More],
    }
}

/// Bar rectangle (frame coordinates) for a block whose header row starts at `header_y`.
fn action_bar_rect(width: f32, header_y: f32, cell_height: f32, count: usize) -> Rectangle {
    let bar_w = count as f32 * ACTION_BUTTON_SIZE + ACTION_BAR_PADDING * 2.0;
    let bar_h = ACTION_BUTTON_SIZE + ACTION_BAR_PADDING * 2.0;
    Rectangle {
        x: (width - ACTION_BAR_RIGHT_INSET - bar_w).max(0.0),
        y: header_y + cell_height / 2.0 - bar_h / 2.0,
        width: bar_w,
        height: bar_h,
    }
}

fn action_button_rect(bar: Rectangle, index: usize) -> Rectangle {
    Rectangle {
        x: bar.x + ACTION_BAR_PADDING + index as f32 * ACTION_BUTTON_SIZE,
        y: bar.y + ACTION_BAR_PADDING,
        width: ACTION_BUTTON_SIZE,
        height: ACTION_BUTTON_SIZE,
    }
}

/// Maps a point (frame coordinates) to the action button under it.
fn action_hit_test(bar: Rectangle, actions: &[BlockAction], point: Point) -> Option<BlockAction> {
    actions
        .iter()
        .enumerate()
        .find(|(index, _)| action_button_rect(bar, *index).contains(point))
        .map(|(_, action)| *action)
}

/// Composites a translucent overlay token (`hover`, `sel`, `line-2`) over `base` in sRGB space.
/// The GPU blends in linear light, which makes a 3.5% white wash look like ~17%; precomposing
/// keeps the spec's values (e.g. `hover` over `bg` = `#16171A`).
pub(super) fn over(base: Color, overlay: Color) -> Color {
    let a = overlay.a;
    Color::from_rgb(
        base.r + (overlay.r - base.r) * a,
        base.g + (overlay.g - base.g) * a,
        base.b + (overlay.b - base.b) * a,
    )
}

/// `m:ss` clock used by the running-block metadata.
fn running_clock(total_secs: i64) -> String {
    let total_secs = total_secs.max(0);
    format!("{}:{:02}", total_secs / 60, total_secs % 60)
}

struct VisibleBlock<'a> {
    block: &'a orbit_core::CommandBlock,
    /// Top of the first visible row (frame coordinates).
    y_top: f32,
    /// Bottom of the last visible row (frame coordinates).
    y_bottom: f32,
    header_visible: bool,
}

fn visible_blocks<'a>(
    session: &'a TerminalSession,
    row_layout: &BlockRowLayout,
) -> Vec<VisibleBlock<'a>> {
    let emu = session.emulator();
    let (vp_top, vp_bot) = emu.viewport_abs_line_range();
    let cursor_abs = emu.cursor_abs_line();
    // Rows pushed above the canvas by the gaps are gone, along with what sits on them.
    let canvas_top = TERMINAL_PADDING + row_layout.row_y(first_whole_row(row_layout));
    let canvas_bottom = TERMINAL_PADDING + row_layout.row_ys.len() as f32 * row_layout.cell_height;
    session
        .blocks()
        .blocks()
        .iter()
        .filter(|block| block_has_grid_anchor(block))
        .filter_map(|block| {
            let (start_abs, end_abs_excl) = block_visual_span(block, cursor_abs);
            if end_abs_excl <= vp_top || start_abs >= vp_bot {
                return None;
            }
            let vis_start = (start_abs.max(vp_top) - vp_top) as usize;
            let vis_end = (end_abs_excl.min(vp_bot) - vp_top) as usize;
            if vis_end <= vis_start {
                return None;
            }
            let y_top = TERMINAL_PADDING + row_layout.row_y(vis_start);
            // The card closes the block, even above a line shared with the next prompt.
            let y_bottom = row_layout
                .card_bottom(block.id)
                .unwrap_or_else(|| row_layout.line_end_y(vp_top + vis_end as i64));
            let y_bottom = (TERMINAL_PADDING + y_bottom)
                .max(y_top + row_layout.cell_height)
                .min(canvas_bottom);
            if y_bottom <= canvas_top || y_top >= canvas_bottom {
                return None;
            }
            Some(VisibleBlock {
                block,
                y_top: y_top.max(canvas_top),
                y_bottom,
                header_visible: start_abs >= vp_top && y_top >= canvas_top,
            })
        })
        .collect()
}

#[derive(Debug, Clone, Copy)]
struct CollapsedOutput {
    block_id: BlockId,
    disclosure_line: i64,
    end_line: i64,
    hidden_lines: usize,
    /// The whole output folds into the card of the block, which has its own button for it.
    card: bool,
    /// The output has no line break at the end, so the next prompt starts at this column of
    /// `end_line`. That line stays, and a card covers the text before the prompt.
    prompt_col: Option<usize>,
}

impl CollapsedOutput {
    fn for_block(
        session: &TerminalSession,
        appearance: &TerminalAppearance,
        block: &orbit_core::CommandBlock,
    ) -> Option<Self> {
        if !block.status.is_terminal() {
            return None;
        }
        let start = block.output_start_line?;
        let end = block.output_end_line?;
        let prompt_col = session.blocks().open_end(block.id);
        let lines = (end - start).max(0) as usize;
        let end = end - i64::from(prompt_col.is_some());
        if session.card_height(block.id, appearance).is_some() {
            return (lines > 0).then_some(Self {
                block_id: block.id,
                disclosure_line: start,
                end_line: end,
                hidden_lines: lines,
                card: true,
                prompt_col,
            });
        }
        if end.saturating_sub(start) < COLLAPSE_OUTPUT_AFTER_LINES + COLLAPSE_MIN_HIDDEN_LINES {
            return None;
        }
        let disclosure_line = start + COLLAPSE_OUTPUT_AFTER_LINES;
        Some(Self {
            block_id: block.id,
            disclosure_line,
            end_line: end,
            hidden_lines: end.saturating_sub(disclosure_line) as usize,
            card: false,
            prompt_col: None,
        })
    }

    fn hides(&self, abs_line: i64) -> bool {
        self.folds(abs_line) && (self.card || abs_line > self.disclosure_line)
    }

    /// Linha escondida pelo recolhimento: as ocultas mais a propria linha "Mostrar mais".
    fn folds(&self, abs_line: i64) -> bool {
        abs_line >= self.disclosure_line && abs_line < self.end_line
    }
}

/// Rows that the grid scrolls (up when positive) so that the last row of the viewport `[top, end)`
/// goes past `lines` rows that show. An output folds only while its first line is on screen.
fn past_folds(lines: i32, (top, end): (i64, i64), last: i64, folds: &[CollapsedOutput]) -> i32 {
    let rows = end - top;
    let mut at = end - 1;
    for _ in 0..lines.unsigned_abs() {
        if lines > 0 {
            at -= 1;
            if let Some(fold) = folds
                .iter()
                .find(|fold| fold.hides(at) && fold.disclosure_line >= top)
            {
                at = fold.disclosure_line - i64::from(fold.card);
            }
        } else if at < last {
            at += 1;
            if let Some(fold) = folds
                .iter()
                .find(|fold| fold.hides(at) && fold.disclosure_line > at - rows)
            {
                // Longer than the screen, it opens when its first line goes out.
                at = fold.end_line.min(fold.disclosure_line + rows).min(last);
            }
        }
    }
    (end - 1 - at) as i32
}

/// Bloco recolhido (nao expandido) cuja saida esconde `abs_line`, se houver.
pub(super) fn collapsed_block_hiding(session: &TerminalSession, abs_line: i64) -> Option<BlockId> {
    session
        .blocks()
        .blocks()
        .iter()
        .filter(|block| !session.is_block_expanded(block.id))
        .filter_map(|block| CollapsedOutput::for_block(session, session.appearance(), block))
        .find(|output| output.folds(abs_line))
        .map(|output| output.block_id)
}

/// Imagens do protocolo Kitty graphics, presas as linhas absolutas onde foram colocadas.
/// Ficam sob o texto (o texto do canvas sempre e desenhado por cima).
fn draw_inline_images(
    frame: &mut Frame,
    session: &TerminalSession,
    size: Size,
    row_layout: &BlockRowLayout,
    cell_w: f32,
    cell_h: f32,
) {
    let graphics = session.graphics();
    if graphics.placements().is_empty() {
        return;
    }
    let emu = session.emulator();
    let alt = emu.is_alt_screen();
    let (top, bottom) = emu.viewport_abs_line_range();
    let clip = Rectangle {
        x: 0.0,
        y: TERMINAL_PADDING,
        width: size.width,
        height: (size.height - TERMINAL_PADDING).max(0.0),
    };
    for placement in graphics.placements() {
        if placement.alt_screen != alt {
            continue;
        }
        let end = placement.abs_line + i64::from(placement.rows.max(1));
        if end <= top || placement.abs_line >= bottom {
            continue;
        }
        let Some(image) = graphics.image(placement.image_id) else {
            continue;
        };
        let y = if placement.abs_line >= top {
            let row = (placement.abs_line - top) as usize;
            if row_layout.is_hidden_row(row) {
                continue;
            }
            row_layout.row_y(row)
        } else {
            row_layout.row_y(0) - (top - placement.abs_line) as f32 * cell_h
        };
        let bounds = Rectangle {
            x: TERMINAL_LEFT_PADDING + placement.col as f32 * cell_w,
            y: TERMINAL_PADDING + y - clip.y,
            width: placement.width,
            height: placement.height,
        };
        frame.with_clip(clip, |frame| {
            frame.draw_image(bounds, &image.handle);
        });
    }
}

/// Maps emulator viewport rows to canvas y offsets in Blocks Mode: inserts the gap between
/// blocks and folds the hidden part of collapsed outputs, without touching emulator rows.
#[derive(Debug, Clone)]
struct BlockRowLayout {
    viewport_top: i64,
    cell_height: f32,
    row_ys: Vec<f32>,
    hidden: Vec<bool>,
    collapsed_outputs: Vec<CollapsedOutput>,
    /// "Mostrar menos" rows of expanded long outputs: block and canvas y of the extra row
    /// inserted right after the last output line.
    collapse_labels: Vec<(BlockId, f32)>,
    /// Space opened below the outputs that have a card: block, canvas y and height.
    cards: Vec<(BlockId, f32, f32)>,
    /// Pixels of rows that gaps and cards pushed above the canvas, and how many of them the
    /// person brought back by scrolling past the oldest line.
    pushed_out: f32,
    overscroll: f32,
}

/// Card to place: it goes right before `end_line`.
#[derive(Debug, Clone, Copy)]
struct CardSlot {
    block_id: BlockId,
    end_line: i64,
    height: f32,
    /// Extra space below the card, before a prompt that shares the last line of the output.
    gap: f32,
}

/// Cards on screen, ready to draw or to look for the button under the mouse.
fn placed_cards<'a>(
    session: &'a TerminalSession,
    row_layout: &BlockRowLayout,
    appearance: TerminalAppearance,
    size: Size,
) -> Vec<(BlockId, PlacedCard<'a>)> {
    let grid = session.size();
    row_layout
        .cards
        .iter()
        .filter_map(|(id, y, height)| {
            let folded = row_layout
                .collapsed_outputs
                .iter()
                .find(|output| output.block_id == *id);
            let start = session.blocks().block_by_id(*id)?.output_start_line?;
            let output = match folded {
                Some(output) => OutputShown::Folded(output.hidden_lines),
                None if session.is_block_expanded(*id) && start >= row_layout.viewport_top => {
                    OutputShown::Expanded
                }
                None => OutputShown::Above,
            };
            let slot = Rectangle {
                x: TERMINAL_LEFT_PADDING,
                y: TERMINAL_PADDING + y,
                width: size.width - TERMINAL_LEFT_PADDING - TERMINAL_PADDING,
                height: *height,
            };
            let card = PlacedCard::new(
                session.card(*id)?,
                slot,
                (grid.cols, grid.rows),
                output,
                appearance,
                size.height,
            )?;
            Some((*id, card))
        })
        .collect()
}

/// Linhas do viewport que não aparecem (saída recolhida no modo blocos), para a seleção
/// rápida não gastar rótulos com elas.
pub fn quick_select_hidden_rows(
    session: &TerminalSession,
    appearance: &TerminalAppearance,
    blocks_mode: bool,
) -> Vec<bool> {
    let rows = usize::from(session.emulator().size().rows);
    if !blocks_mode || session.is_alt_screen() {
        return vec![false; rows];
    }
    let layout = BlockRowLayout::for_session(session, appearance);
    (0..rows)
        .map(|row| layout.is_hidden_row(row) || layout.disclosure_block_for_row(row).is_some())
        .collect()
}

impl BlockRowLayout {
    fn linear(session: &TerminalSession, cell_height: f32) -> Self {
        let emu = session.emulator();
        let (viewport_top, _) = emu.viewport_abs_line_range();
        Self::from_viewport(
            viewport_top,
            usize::from(emu.size().rows),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            None,
            cell_height,
            0.0,
        )
    }

    fn for_session(session: &TerminalSession, appearance: &TerminalAppearance) -> Self {
        let cell_height = appearance.cell_height;
        let gap_px = appearance.density.block_gap_px();
        let emu = session.emulator();
        let (viewport_top, viewport_bottom) = emu.viewport_abs_line_range();
        let cursor_abs = emu.cursor_abs_line();
        let mut spans = session
            .blocks()
            .blocks()
            .iter()
            .filter(|block| block_has_grid_anchor(block))
            .map(|block| block_visual_span(block, cursor_abs))
            .collect::<Vec<_>>();
        spans.sort_unstable_by_key(|span| span.0);

        let gap_boundaries = spans
            .windows(2)
            .filter_map(|pair| {
                let (_, previous_end) = pair[0];
                let (next_start, _) = pair[1];
                (previous_end <= next_start).then_some(next_start)
            })
            .collect::<Vec<_>>();
        let collapsed_outputs = session
            .blocks()
            .blocks()
            .iter()
            .filter(|block| !session.is_block_expanded(block.id))
            .filter_map(|block| CollapsedOutput::for_block(session, appearance, block))
            .collect::<Vec<_>>();
        let expanded_outputs = session
            .blocks()
            .blocks()
            .iter()
            .filter(|block| session.is_block_expanded(block.id))
            .filter_map(|block| CollapsedOutput::for_block(session, appearance, block))
            .filter(|output| !output.card)
            .collect::<Vec<_>>();
        let cursor_row = (cursor_abs >= viewport_top && cursor_abs < viewport_bottom)
            .then(|| (cursor_abs - viewport_top) as usize);
        let cards = session
            .blocks()
            .blocks()
            .iter()
            .filter_map(|block| {
                let height = session.card_height(block.id, appearance)?;
                let end_line = block.output_end_line?;
                // The card goes above the line that the output shares with the next prompt.
                Some(match session.blocks().open_end(block.id) {
                    Some(_) => CardSlot {
                        block_id: block.id,
                        end_line: end_line - 1,
                        height,
                        gap: gap_px,
                    },
                    None => CardSlot {
                        block_id: block.id,
                        end_line,
                        height,
                        gap: 0.0,
                    },
                })
            })
            .collect::<Vec<_>>();
        Self::with_cards(
            viewport_top,
            usize::from(emu.size().rows),
            gap_boundaries,
            collapsed_outputs,
            expanded_outputs,
            &cards,
            session.overscroll(),
            cursor_row,
            cell_height,
            gap_px,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn from_viewport(
        viewport_top: i64,
        rows: usize,
        gap_boundaries: Vec<i64>,
        collapsed_outputs: Vec<CollapsedOutput>,
        expanded_outputs: Vec<CollapsedOutput>,
        cursor_row: Option<usize>,
        cell_height: f32,
        gap_px: f32,
    ) -> Self {
        Self::with_cards(
            viewport_top,
            rows,
            gap_boundaries,
            collapsed_outputs,
            expanded_outputs,
            &[],
            0.0,
            cursor_row,
            cell_height,
            gap_px,
        )
    }

    /// `cursor_row` is the last row that must stay on screen; when the gaps push it below the
    /// viewport, every row moves up (the top rows scroll out, as in a normal terminal).
    /// Without a visible cursor (scrolled into history) the last row is anchored instead.
    #[allow(clippy::too_many_arguments)]
    fn with_cards(
        viewport_top: i64,
        rows: usize,
        gap_boundaries: Vec<i64>,
        collapsed_outputs: Vec<CollapsedOutput>,
        expanded_outputs: Vec<CollapsedOutput>,
        cards: &[CardSlot],
        overscroll: f32,
        cursor_row: Option<usize>,
        cell_height: f32,
        gap_px: f32,
    ) -> Self {
        let viewport_end = viewport_top + rows as i64;
        // Only fold outputs whose "show more" row is on screen; otherwise the hidden rows
        // could swallow the whole viewport with no way to expand them.
        let collapsed_outputs = collapsed_outputs
            .into_iter()
            .filter(|output| {
                output.disclosure_line >= viewport_top && output.disclosure_line < viewport_end
            })
            .collect::<Vec<_>>();

        let mut row_ys = Vec::with_capacity(rows);
        let mut hidden = Vec::with_capacity(rows);
        let mut y = 0.0_f32;
        let mut last_visible_y = 0.0_f32;
        let mut collapse_labels = Vec::new();
        let mut placed = Vec::new();
        for row in 0..rows {
            let abs_line = viewport_top + row as i64;
            if collapsed_outputs
                .iter()
                .any(|output| output.hides(abs_line))
            {
                row_ys.push(last_visible_y);
                hidden.push(true);
                continue;
            }
            if row > 0 {
                // Expanded long output: one extra row below its last line for "Mostrar menos".
                if let Some(output) = expanded_outputs
                    .iter()
                    .find(|output| output.end_line == abs_line)
                {
                    collapse_labels.push((output.block_id, y));
                    y += cell_height;
                }
                for card in cards.iter().filter(|card| card.end_line == abs_line) {
                    placed.push((card.block_id, y, card.height));
                    y += card.height + card.gap;
                }
            }
            if row > 0 && gap_boundaries.contains(&abs_line) {
                y += gap_px;
            }
            row_ys.push(y);
            hidden.push(false);
            last_visible_y = y;
            y += cell_height;
        }

        // A folded output that goes on past the viewport leaves the rest of it empty: the card
        // goes there, right under the command.
        for card in cards.iter().filter(|card| {
            card.end_line >= viewport_end
                && collapsed_outputs
                    .iter()
                    .any(|output| output.block_id == card.block_id)
        }) {
            placed.push((card.block_id, y, card.height));
            y += card.height + card.gap;
        }

        let anchor_row = cursor_row.unwrap_or(rows.saturating_sub(1));
        let anchor_bottom = row_ys
            .get(anchor_row)
            .map(|anchor_y| anchor_y + cell_height)
            .unwrap_or(y);
        let view_height = rows as f32 * cell_height;
        let pushed_out = (anchor_bottom - view_height).max(0.0);
        let overscroll = overscroll.clamp(0.0, pushed_out);
        let shift = overscroll - pushed_out;
        if shift != 0.0 {
            for row_y in &mut row_ys {
                *row_y += shift;
            }
            for (_, label_y) in &mut collapse_labels {
                *label_y += shift;
            }
            for (_, card_y, _) in &mut placed {
                *card_y += shift;
            }
        }
        if overscroll > 0.0 {
            // The rows that went below the canvas to make room are out of sight, like the
            // hidden ones.
            let below = |y: f32| y + cell_height > view_height + 0.5;
            for (row_y, hidden) in row_ys.iter().zip(&mut hidden) {
                *hidden |= below(*row_y);
            }
            collapse_labels.retain(|(_, y)| !below(*y));
            placed.retain(|(_, y, _)| *y < view_height);
        }

        Self {
            viewport_top,
            cell_height,
            row_ys,
            hidden,
            collapsed_outputs,
            collapse_labels,
            cards: placed,
            pushed_out,
            overscroll,
        }
    }

    fn row_y(&self, row: usize) -> f32 {
        self.row_ys.get(row).copied().unwrap_or_else(|| {
            self.row_ys.last().copied().unwrap_or(0.0)
                + row.saturating_sub(self.row_ys.len().saturating_sub(1)) as f32 * self.cell_height
        })
    }

    /// Bottom edge of the row just before `abs_line` (exclusive end of a span).
    fn line_end_y(&self, abs_line: i64) -> f32 {
        let last_row = abs_line - 1 - self.viewport_top;
        if last_row < 0 {
            return self.row_y(0);
        }
        self.row_y(last_row as usize) + self.cell_height
    }

    fn row_for_y(&self, y: f32) -> usize {
        self.row_ys
            .iter()
            .enumerate()
            .filter(|(row, _)| !self.is_hidden_row(*row))
            .min_by(|(_, a), (_, b)| {
                (*a + self.cell_height / 2.0 - y)
                    .abs()
                    .total_cmp(&(*b + self.cell_height / 2.0 - y).abs())
            })
            .map(|(row, _)| row)
            .unwrap_or(0)
    }

    fn is_hidden_row(&self, row: usize) -> bool {
        self.hidden.get(row).copied().unwrap_or(false)
    }

    fn disclosure_block_for_row(&self, row: usize) -> Option<BlockId> {
        let abs_line = self.viewport_top + row as i64;
        self.collapsed_outputs
            .iter()
            .find(|output| !output.card && abs_line == output.disclosure_line)
            .map(|output| output.block_id)
    }

    /// Rows with text of a folded output before the prompt.
    fn covered_rows(&self) -> impl Iterator<Item = usize> + '_ {
        self.collapsed_outputs
            .iter()
            .filter(|output| output.card && output.prompt_col.is_some())
            .filter_map(|output| usize::try_from(output.end_line - self.viewport_top).ok())
    }

    fn covers(&self, row: usize, col: usize) -> bool {
        self.collapsed_outputs.iter().any(|output| {
            output.card
                && output.end_line - self.viewport_top == row as i64
                && output.prompt_col.is_some_and(|prompt| col < prompt)
        })
    }

    /// Bottom edge of the card of a block (relative to the grid origin), if it is on screen.
    fn card_bottom(&self, block_id: BlockId) -> Option<f32> {
        self.cards
            .iter()
            .find(|(id, ..)| *id == block_id)
            .map(|(_, y, height)| y + height)
    }

    /// Block whose "Mostrar menos" row contains the canvas y (relative to the grid origin).
    fn collapse_block_at_y(&self, y: f32) -> Option<BlockId> {
        self.collapse_labels
            .iter()
            .find(|(_, label_y)| y >= *label_y && y < *label_y + self.cell_height)
            .map(|(block_id, _)| *block_id)
    }
}

/// ⏸ ⏵ ⏺ e parecidos, que o Claude Code usa o tempo todo ("⏵⏵ accept edits on"). O terminal
/// reserva uma célula para eles, e a fonte que os tem costuma ser a de emoji: colorida, de duas
/// células, por cima do texto seguinte. Aqui saem como forma, na cor do texto. `false` para o
/// resto e para quem pede o emoji (com o seletor U+FE0F).
fn draw_media_symbol(
    frame: &mut Frame,
    glyph: &str,
    at: Point,
    appearance: TerminalAppearance,
    color: Color,
) -> bool {
    let mut chars = glyph.chars();
    let (Some(symbol), None) = (chars.next(), chars.next()) else {
        return false;
    };
    if !('\u{23F4}'..='\u{23FA}').contains(&symbol) {
        return false;
    }
    let side = (appearance.cell_width * 0.92).min(appearance.cell_height * 0.6);
    let center = Point::new(
        at.x + appearance.cell_width / 2.0,
        at.y + appearance.cell_height / 2.0,
    );
    let half = side / 2.0;
    let corner = |dx: f32, dy: f32| Point::new(center.x + dx * half, center.y + dy * half);
    let triangle = |points: [(f32, f32); 3]| {
        Path::new(|b| {
            b.move_to(corner(points[0].0, points[0].1));
            b.line_to(corner(points[1].0, points[1].1));
            b.line_to(corner(points[2].0, points[2].1));
            b.close();
        })
    };
    match symbol {
        '\u{23F4}' => frame.fill(&triangle([(0.8, -1.0), (0.8, 1.0), (-0.9, 0.0)]), color),
        '\u{23F5}' => frame.fill(&triangle([(-0.8, -1.0), (-0.8, 1.0), (0.9, 0.0)]), color),
        '\u{23F6}' => frame.fill(&triangle([(-1.0, 0.8), (1.0, 0.8), (0.0, -0.9)]), color),
        '\u{23F7}' => frame.fill(&triangle([(-1.0, -0.8), (1.0, -0.8), (0.0, 0.9)]), color),
        '\u{23F8}' => {
            let bar = Size::new(side * 0.3, side * 1.1);
            for x in [center.x - side * 0.4, center.x + side * 0.1] {
                frame.fill_rectangle(Point::new(x, center.y - bar.height / 2.0), bar, color);
            }
        }
        '\u{23F9}' => frame.fill_rectangle(
            corner(-0.85, -0.85),
            Size::new(side * 0.85, side * 0.85),
            color,
        ),
        _ => frame.fill(&Path::circle(center, half * 0.85), color),
    }
    true
}

fn draw_block_underlay(
    frame: &mut Frame,
    session: &TerminalSession,
    size: Size,
    appearance: TerminalAppearance,
    row_layout: &BlockRowLayout,
    focus: Option<BlockId>,
) {
    let tokens = &appearance.tokens;
    for visible in visible_blocks(session, row_layout) {
        if focus == Some(visible.block.id) {
            // Hover/focus is the only block surface: a 3.5% ink wash across the panel width.
            let top = visible.y_top - appearance.density.block_pad_top;
            let bottom = visible.y_bottom + appearance.density.block_pad_bottom;
            let panel_bg = rgb_to_color(appearance.palette().default_bg);
            frame.fill_rectangle(
                Point::new(0.0, top),
                Size::new(size.width, bottom - top),
                over(panel_bg, tokens.hover),
            );
        }
        // Status lives in a 2px gutter only: error and running; success stays unmarked.
        let color = match visible.block.status {
            BlockStatus::Failed(_) => tokens.danger,
            // Parado num pedido de senha/confirmacao: aguarda voce.
            BlockStatus::Running | BlockStatus::Pending
                if session.credential_prompt().is_some() =>
            {
                tokens.warning
            }
            BlockStatus::Running | BlockStatus::Pending => tokens.accent,
            BlockStatus::Succeeded => continue,
        };
        frame.fill_rectangle(
            Point::new(BLOCK_GUTTER_X, visible.y_top),
            Size::new(BLOCK_GUTTER_W, visible.y_bottom - visible.y_top),
            color,
        );
    }
}

fn draw_collapsed_output_labels(
    frame: &mut Frame,
    appearance: TerminalAppearance,
    row_layout: &BlockRowLayout,
) {
    let tokens = &appearance.tokens;
    let font_size = (appearance.font_size - 1.5).clamp(10.0, 12.0);
    let label = |frame: &mut Frame, y: f32, content: String, up: bool| {
        let icon_size = 10.0;
        let center = Point::new(
            TERMINAL_LEFT_PADDING + icon_size / 2.0,
            y + appearance.cell_height / 2.0,
        );
        draw_chevron(frame, center, icon_size, tokens.text_muted, up);
        frame.fill_text(CanvasText {
            content,
            position: Point::new(TERMINAL_LEFT_PADDING + icon_size + 6.0, y),
            color: tokens.text_muted,
            size: Pixels(font_size),
            line_height: LineHeight::Absolute(Pixels(appearance.cell_height)),
            font: appearance.font_for_style(false, false),
            horizontal_alignment: alignment::Horizontal::Left,
            vertical_alignment: alignment::Vertical::Top,
            shaping: Shaping::Advanced,
        });
    };
    for (_, label_y) in &row_layout.collapse_labels {
        label(
            frame,
            TERMINAL_PADDING + label_y,
            tr("Mostrar menos").to_string(),
            true,
        );
    }
    for output in row_layout.collapsed_outputs.iter().filter(|o| !o.card) {
        let row = output.disclosure_line - row_layout.viewport_top;
        if row < 0 || row >= row_layout.row_ys.len() as i64 {
            continue;
        }
        let y = TERMINAL_PADDING + row_layout.row_y(row as usize);
        label(
            frame,
            y,
            trf(
                "Mostrar mais {count} linhas",
                &[("count", &output.hidden_lines)],
            ),
            false,
        );
    }
}

/// Block metadata and the floating action bar (which replaces the metadata of the focused
/// block), drawn on top of the grid.
fn draw_block_overlay(
    frame: &mut Frame,
    session: &TerminalSession,
    size: Size,
    appearance: TerminalAppearance,
    hover: Hover,
) {
    if session.blocks().blocks().is_empty() {
        return;
    }
    let row_layout = BlockRowLayout::for_session(session, &appearance);
    let tokens = &appearance.tokens;
    let focus = bar_target_block(session, hover.block, appearance.always_show_block_actions);
    let now = Utc::now();
    let meta_size = (appearance.font_size - 1.5).clamp(10.0, 12.0);

    // `OSC 9;4` progress: a 2px line on the foot of the running block. Drawn over the last
    // row's bottom edge, so it never changes layout.
    if let Some(progress) = session.progress() {
        let (fraction, color) = super::progress_visual(tokens, progress);
        let left = TERMINAL_LEFT_PADDING;
        let track = (size.width - TERMINAL_PADDING - left).max(0.0);
        for visible in visible_blocks(session, &row_layout) {
            if matches!(
                visible.block.status,
                BlockStatus::Running | BlockStatus::Pending
            ) {
                frame.fill_rectangle(
                    Point::new(left, visible.y_bottom - BLOCK_GUTTER_W),
                    Size::new(track * fraction, BLOCK_GUTTER_W),
                    color,
                );
            }
        }
    }

    let sticky = appearance
        .sticky_command_header
        .then(|| sticky_strip(session, &row_layout, &appearance, size.width))
        .flatten();
    if let Some((block, strip)) = sticky {
        let bar_shown = focus == Some(block.id);
        draw_sticky_header(frame, block, strip, appearance, bar_shown, now, meta_size);
    }

    for visible in visible_blocks(session, &row_layout) {
        let block = visible.block;
        if focus == Some(block.id) {
            let actions = block_actions(block.status);
            let bar = action_bar_rect(
                size.width,
                visible.y_top,
                appearance.cell_height,
                actions.len(),
            );
            if bar.x > TERMINAL_LEFT_PADDING + 80.0 {
                // Drawn in the dedicated overlay layer in `TerminalWidget::draw` so terminal
                // text never paints over the bar on narrow panes.
                continue;
            }
        }

        if !visible.header_visible || size.width < 260.0 {
            continue;
        }
        let (content, color) = match block.status {
            BlockStatus::Succeeded => (block.format_duration(now), tokens.text_muted),
            BlockStatus::Failed(code) => (
                format!("exit {code} · {}", block.format_duration(now)),
                tokens.danger,
            ),
            BlockStatus::Running | BlockStatus::Pending => match session.credential_prompt() {
                Some(prompt) => (
                    trf(
                        "aguardando você · {prompt} · {time}",
                        &[
                            ("prompt", &tr(prompt.kind.label())),
                            ("time", &running_clock(block.duration_at(now).num_seconds())),
                        ],
                    ),
                    tokens.warning,
                ),
                None => (
                    trf(
                        "em execução · {time}",
                        &[("time", &running_clock(block.duration_at(now).num_seconds()))],
                    ),
                    tokens.accent,
                ),
            },
        };
        let right = size.width - TERMINAL_PADDING;
        let text_w = content.chars().count() as f32 * meta_size * 0.6;
        let running = matches!(block.status, BlockStatus::Running | BlockStatus::Pending);
        // Um comando comprido chega até aqui: o tempo sobe para o respiro entre os blocos, ou sai
        // de cena quando não há respiro acima.
        let marks = if block.bookmarked { 18.0 } else { 0.0 } + if running { 20.0 } else { 0.0 };
        let meta_left = right - text_w - marks - 8.0;
        let first_col = ((meta_left - TERMINAL_LEFT_PADDING) / appearance.cell_width).floor();
        let header_line = block_visual_span(block, session.emulator().cursor_abs_line()).0;
        let crowded = session
            .emulator()
            .line_has_content_from(header_line, first_col.max(0.0) as usize);
        let y_top = if crowded {
            visible.y_top - (appearance.density.block_gap_px() + appearance.cell_height) / 2.0
        } else {
            visible.y_top
        };
        if y_top + (appearance.cell_height - meta_size) / 2.0 < 0.0 {
            continue;
        }
        if block.bookmarked {
            let offset = if running { 30.0 } else { 12.0 };
            draw_star(
                frame,
                Point::new(
                    right - text_w - offset,
                    y_top + appearance.cell_height / 2.0,
                ),
                meta_size,
                tokens.accent,
                true,
            );
        }
        if running {
            let center = Point::new(right - text_w - 10.0, y_top + appearance.cell_height / 2.0);
            draw_spinner(
                frame,
                center,
                5.0,
                now.timestamp_subsec_millis(),
                tokens.accent,
            );
        }
        frame.fill_text(CanvasText {
            content,
            position: Point::new(right, y_top),
            color,
            size: Pixels(meta_size),
            line_height: LineHeight::Absolute(Pixels(appearance.cell_height)),
            font: appearance.font_for_style(false, false),
            horizontal_alignment: alignment::Horizontal::Right,
            vertical_alignment: alignment::Vertical::Top,
            shaping: Shaping::Advanced,
        });
    }
}

/// First viewport row that is drawn whole, below the top edge of the canvas.
fn first_whole_row(row_layout: &BlockRowLayout) -> usize {
    (0..row_layout.row_ys.len())
        .find(|row| TERMINAL_PADDING + row_layout.row_y(*row) >= 0.0)
        .unwrap_or(0)
}

/// Widget-local strip of the sticky command header: the top row, full width.
fn sticky_strip<'a>(
    session: &'a TerminalSession,
    row_layout: &BlockRowLayout,
    appearance: &TerminalAppearance,
    width: f32,
) -> Option<(&'a orbit_core::CommandBlock, Rectangle)> {
    let emu = session.emulator();
    // The gaps between blocks push the first rows above the canvas: the strip goes over the
    // first one that is still whole.
    let top = first_whole_row(row_layout);
    if emu.is_alt_screen() || row_layout.is_hidden_row(top) {
        return None;
    }
    let (viewport_top, _) = emu.viewport_abs_line_range();
    let block = sticky_header_block(
        session.blocks().blocks(),
        viewport_top + top as i64,
        emu.cursor_abs_line(),
    )?;
    let rect = Rectangle {
        x: 0.0,
        y: TERMINAL_PADDING + row_layout.row_y(top),
        width,
        height: appearance.cell_height,
    };
    Some((block, rect))
}

/// First line of `command`, cut to `max_chars` with an ellipsis when it is longer or when the
/// command spans more lines.
fn sticky_command_label(command: &str, max_chars: usize) -> String {
    let mut lines = command
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let first = lines.next().unwrap_or_default();
    let more = lines.next().is_some();
    let count = first.chars().count();
    if max_chars == 0 {
        return String::new();
    }
    if count <= max_chars && !more {
        return first.to_string();
    }
    let keep = count.min(max_chars.saturating_sub(1));
    let mut label: String = first.chars().take(keep).collect();
    label.push('…');
    label
}

fn draw_sticky_header(
    frame: &mut Frame,
    block: &orbit_core::CommandBlock,
    strip: Rectangle,
    appearance: TerminalAppearance,
    bar_shown: bool,
    now: chrono::DateTime<Utc>,
    meta_size: f32,
) {
    let tokens = &appearance.tokens;
    frame.fill_rectangle(strip.position(), strip.size(), tokens.bg_surface);
    frame.fill_rectangle(
        Point::new(strip.x, strip.y + strip.height - 1.0),
        Size::new(strip.width, 1.0),
        tokens.line,
    );

    let (meta, meta_color) = match block.status {
        BlockStatus::Succeeded => (block.format_duration(now), tokens.text_muted),
        BlockStatus::Failed(code) => (
            format!("exit {code} · {}", block.format_duration(now)),
            tokens.danger,
        ),
        BlockStatus::Running | BlockStatus::Pending => (
            trf(
                "em execução · {time}",
                &[("time", &running_clock(block.duration_at(now).num_seconds()))],
            ),
            tokens.accent,
        ),
    };
    let right = strip.width - TERMINAL_PADDING;
    // The action bar takes the right side while the block is hovered or focused.
    let reserved = if bar_shown {
        let count = block_actions(block.status).len() as f32;
        count * ACTION_BUTTON_SIZE + ACTION_BAR_PADDING * 2.0 + ACTION_BAR_RIGHT_INSET
    } else {
        meta.chars().count() as f32 * meta_size * 0.6 + TERMINAL_PADDING + 16.0
    };
    let available = (right - TERMINAL_LEFT_PADDING - reserved).max(0.0);
    let max_chars = (available / appearance.cell_width).floor() as usize;
    let label = sticky_command_label(&block.command, max_chars);
    if !label.is_empty() {
        frame.fill_text(CanvasText {
            content: label,
            position: Point::new(TERMINAL_LEFT_PADDING, strip.y),
            color: tokens.text_primary,
            size: Pixels(appearance.font_size),
            line_height: LineHeight::Absolute(Pixels(appearance.cell_height)),
            font: appearance.font_for_style(false, false),
            horizontal_alignment: alignment::Horizontal::Left,
            vertical_alignment: alignment::Vertical::Top,
            shaping: Shaping::Advanced,
        });
    }
    if !bar_shown && strip.width >= 260.0 {
        frame.fill_text(CanvasText {
            content: meta,
            position: Point::new(right, strip.y),
            color: meta_color,
            size: Pixels(meta_size),
            line_height: LineHeight::Absolute(Pixels(appearance.cell_height)),
            font: appearance.font_for_style(false, false),
            horizontal_alignment: alignment::Horizontal::Right,
            vertical_alignment: alignment::Vertical::Top,
            shaping: Shaping::Advanced,
        });
    }
}

fn draw_action_bar(
    frame: &mut Frame,
    bar: Rectangle,
    actions: &[BlockAction],
    appearance: TerminalAppearance,
    hovered_action: Option<BlockAction>,
    menu_open: bool,
    // The canvas draws text over any shape: above a card, the tooltip would mix with its text.
    tip_above: bool,
) {
    let tokens = &appearance.tokens;
    let panel_bg = rgb_to_color(appearance.palette().default_bg);
    let outline = Path::rounded_rectangle(
        Point::new(bar.x + 0.5, bar.y + 0.5),
        Size::new(bar.width - 1.0, bar.height - 1.0),
        8.0.into(),
    );
    let ring = over(panel_bg, tokens.line2);
    frame.fill(&outline, panel_bg);
    frame.stroke(&outline, Stroke::default().with_color(ring).with_width(1.0));

    let mut tooltip = None;
    for (index, action) in actions.iter().enumerate() {
        let rect = action_button_rect(bar, index);
        let hovered = hovered_action == Some(*action);
        let lit = hovered || (menu_open && *action == BlockAction::More);
        if lit {
            frame.fill(
                &Path::rounded_rectangle(rect.position(), rect.size(), 6.0.into()),
                over(panel_bg, tokens.sel),
            );
        }
        if hovered {
            tooltip = Some((*action, rect));
        }
        let color = if lit {
            tokens.text_primary
        } else {
            tokens.text_muted
        };
        draw_action_icon(frame, *action, rect.center(), ACTION_ICON_SIZE, color);
    }

    if let Some((action, rect)) = tooltip {
        let font_size = 11.5;
        let label = action.label();
        let width = label.chars().count() as f32 * font_size * 0.6 + 16.0;
        let height = 24.0;
        let x = (rect.center_x() - width / 2.0).min(bar.x + bar.width - width);
        let y = if tip_above && bar.y >= height + 6.0 {
            bar.y - height - 6.0
        } else {
            bar.y + bar.height + 6.0
        };
        let tip = Path::rounded_rectangle(Point::new(x, y), Size::new(width, height), 6.0.into());
        frame.fill(&tip, tokens.raised);
        frame.stroke(
            &tip,
            Stroke::default()
                .with_color(over(tokens.raised, tokens.line2))
                .with_width(1.0),
        );
        frame.fill_text(CanvasText {
            content: label.to_string(),
            position: Point::new(x + width / 2.0, y + height / 2.0),
            color: tokens.text_primary,
            size: Pixels(font_size),
            line_height: LineHeight::Absolute(Pixels(height)),
            font: appearance.font_for_style(false, false),
            horizontal_alignment: alignment::Horizontal::Center,
            vertical_alignment: alignment::Vertical::Center,
            shaping: Shaping::Advanced,
        });
    }
}

/// Maior número de caracteres do destino mostrado na dica do hyperlink.
const HYPERLINK_TIP_MAX_CHARS: usize = 96;

/// Destino do hyperlink para a dica: longo demais vira início…fim, para o
/// host (no começo) e o arquivo final continuarem visíveis.
fn hyperlink_tip_label(uri: &str, max_chars: usize) -> String {
    let chars: Vec<char> = uri.chars().filter(|c| !c.is_control()).collect();
    if chars.len() <= max_chars || max_chars < 8 {
        return chars.into_iter().collect();
    }
    let head = (max_chars - 1) * 2 / 3;
    let tail = max_chars - 1 - head;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// Sublinhado forte no hyperlink sob o mouse e dica com o destino real, para o
/// texto do link não esconder para onde ele leva.
fn draw_hyperlink_hover(
    frame: &mut Frame,
    appearance: TerminalAppearance,
    row_layout: &BlockRowLayout,
    size: Size,
    link: &TerminalHyperlink,
) {
    let tokens = &appearance.tokens;
    let cell_w = appearance.cell_width;
    let cell_h = appearance.cell_height;
    if row_layout.is_hidden_row(link.row) || link.cols.is_empty() {
        return;
    }
    let link_x = TERMINAL_LEFT_PADDING + link.cols.start as f32 * cell_w;
    let row_y = TERMINAL_PADDING + row_layout.row_y(link.row);
    frame.fill_rectangle(
        Point::new(link_x, row_y + cell_h - 1.5),
        Size::new(link.cols.len() as f32 * cell_w, 1.0),
        tokens.accent,
    );

    let font_size = 11.5;
    let label = hyperlink_tip_label(&link.uri, HYPERLINK_TIP_MAX_CHARS);
    let width = (label.chars().count() as f32 * font_size * 0.6 + 16.0).min(size.width - 8.0);
    let height = 24.0;
    let x = link_x.min(size.width - width - 4.0).max(4.0);
    // Abaixo da linha do link; sem espaço, acima dela.
    let below = row_y + cell_h + 4.0;
    let y = if below + height <= size.height {
        below
    } else {
        (row_y - height - 4.0).max(0.0)
    };
    let tip = Path::rounded_rectangle(Point::new(x, y), Size::new(width, height), 6.0.into());
    frame.fill(&tip, tokens.raised);
    frame.stroke(
        &tip,
        Stroke::default()
            .with_color(over(tokens.raised, tokens.line2))
            .with_width(1.0),
    );
    frame.fill_text(CanvasText {
        content: label,
        position: Point::new(x + 8.0, y + height / 2.0),
        color: tokens.text_secondary,
        size: Pixels(font_size),
        line_height: LineHeight::Absolute(Pixels(height)),
        font: appearance.font_for_style(false, false),
        horizontal_alignment: alignment::Horizontal::Left,
        vertical_alignment: alignment::Vertical::Center,
        shaping: Shaping::Advanced,
    });
}

/// Lucide-style stroke icons drawn on a 24-unit grid scaled to `size`.
fn draw_action_icon(
    frame: &mut Frame,
    action: BlockAction,
    center: Point,
    size: f32,
    color: Color,
) {
    let s = size / 24.0;
    let p = |x: f32, y: f32| Point::new(center.x + (x - 12.0) * s, center.y + (y - 12.0) * s);
    let stroke = Stroke::default()
        .with_color(color)
        .with_width(1.5)
        .with_line_cap(iced::widget::canvas::LineCap::Round)
        .with_line_join(iced::widget::canvas::LineJoin::Round);
    let polyline = |points: &[(f32, f32)]| {
        Path::new(|b| {
            if let Some(&(x, y)) = points.first() {
                b.move_to(p(x, y));
            }
            for &(x, y) in &points[1..] {
                b.line_to(p(x, y));
            }
        })
    };

    match action {
        BlockAction::Bookmark => draw_star(frame, center, size, color, false),
        BlockAction::CopyCommand => {
            frame.stroke(
                &Path::rounded_rectangle(
                    p(8.0, 8.0),
                    Size::new(14.0 * s, 14.0 * s),
                    (2.0 * s).into(),
                ),
                stroke,
            );
            frame.stroke(
                &polyline(&[
                    (8.0, 16.0),
                    (2.0, 16.0),
                    (2.0, 2.0),
                    (16.0, 2.0),
                    (16.0, 8.0),
                ]),
                stroke,
            );
        }
        BlockAction::Filter => {
            // Funil, como o "filter" do Lucide.
            frame.stroke(
                &polyline(&[
                    (3.0, 4.0),
                    (21.0, 4.0),
                    (14.0, 12.5),
                    (14.0, 19.0),
                    (10.0, 21.0),
                    (10.0, 12.5),
                    (3.0, 4.0),
                ]),
                stroke,
            );
        }
        BlockAction::CopyOutput => {
            frame.stroke(
                &Path::rounded_rectangle(
                    p(5.0, 3.0),
                    Size::new(14.0 * s, 18.0 * s),
                    (2.0 * s).into(),
                ),
                stroke,
            );
            for (x2, y) in [(15.0, 9.0), (15.0, 13.0), (12.0, 17.0)] {
                frame.stroke(&polyline(&[(9.0, y), (x2, y)]), stroke);
            }
        }
        BlockAction::CopyMarkdown => {
            // Lucide "file-code": folha com chevrons < >.
            frame.stroke(
                &Path::rounded_rectangle(
                    p(5.0, 3.0),
                    Size::new(14.0 * s, 18.0 * s),
                    (2.0 * s).into(),
                ),
                stroke,
            );
            frame.stroke(
                &polyline(&[(10.0, 10.0), (8.0, 13.0), (10.0, 16.0)]),
                stroke,
            );
            frame.stroke(
                &polyline(&[(14.0, 10.0), (16.0, 13.0), (14.0, 16.0)]),
                stroke,
            );
        }
        BlockAction::Rerun => {
            frame.stroke(
                &Path::new(|b| {
                    b.arc(iced::widget::canvas::path::Arc {
                        center: p(12.0, 12.0),
                        radius: 9.0 * s,
                        start_angle: iced::Radians(-3.0 * std::f32::consts::FRAC_PI_4),
                        end_angle: iced::Radians(std::f32::consts::PI),
                    });
                }),
                stroke,
            );
            frame.stroke(&polyline(&[(3.0, 3.0), (3.0, 8.0), (8.0, 8.0)]), stroke);
        }
        BlockAction::More | BlockAction::AllCommands => {
            for x in [5.0, 12.0, 19.0] {
                frame.fill(&Path::circle(p(x, 12.0), 1.6 * s.max(0.5)), color);
            }
        }
        BlockAction::FixWithAgent => {
            // Four-point sparkle plus a small cross, after Lucide "sparkles".
            let (cx, cy, outer, inner) = (10.0, 13.0, 8.0, 2.2);
            let star = (0..8)
                .map(|i| {
                    let angle =
                        i as f32 * std::f32::consts::FRAC_PI_4 - std::f32::consts::FRAC_PI_2;
                    let r = if i % 2 == 0 { outer } else { inner };
                    (cx + r * angle.cos(), cy + r * angle.sin())
                })
                .chain(std::iter::once((cx, cy - outer)))
                .collect::<Vec<_>>();
            frame.stroke(&polyline(&star), stroke);
            frame.stroke(&polyline(&[(19.0, 2.0), (19.0, 8.0)]), stroke);
            frame.stroke(&polyline(&[(16.0, 5.0), (22.0, 5.0)]), stroke);
        }
        BlockAction::ExplainError => {
            // Lucide "circle-help": círculo, ponto de interrogação e o ponto.
            frame.stroke(&Path::circle(p(12.0, 12.0), 9.0 * s), stroke);
            frame.stroke(
                &Path::new(|b| {
                    b.arc(iced::widget::canvas::path::Arc {
                        center: p(12.0, 9.5),
                        radius: 2.8 * s,
                        start_angle: iced::Radians(std::f32::consts::PI),
                        end_angle: iced::Radians(2.4 * std::f32::consts::PI),
                    });
                    b.line_to(p(12.0, 13.6));
                }),
                stroke,
            );
            frame.fill(&Path::circle(p(12.0, 17.0), 1.2 * s.max(0.5)), color);
        }
        BlockAction::Stop => {
            frame.stroke(
                &Path::rounded_rectangle(
                    p(6.0, 6.0),
                    Size::new(12.0 * s, 12.0 * s),
                    (2.0 * s).into(),
                ),
                stroke,
            );
        }
    }
}

/// Estrela de cinco pontas (favorito): contorno, ou cheia quando `filled`.
fn draw_star(frame: &mut Frame, center: Point, size: f32, color: Color, filled: bool) {
    let outer = size * 0.46;
    let inner = outer * 0.45;
    let star = Path::new(|b| {
        for i in 0..10 {
            let radius = if i % 2 == 0 { outer } else { inner };
            let angle = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
            let point = Point::new(
                center.x + radius * angle.cos(),
                center.y + radius * angle.sin(),
            );
            if i == 0 {
                b.move_to(point);
            } else {
                b.line_to(point);
            }
        }
        b.close();
    });
    if filled {
        frame.fill(&star, color);
    } else {
        frame.stroke(
            &star,
            Stroke::default()
                .with_color(color)
                .with_width(1.5)
                .with_line_join(iced::widget::canvas::LineJoin::Round),
        );
    }
}

fn draw_chevron(frame: &mut Frame, center: Point, size: f32, color: Color, up: bool) {
    let half = size / 2.0;
    let flip = if up { -1.0 } else { 1.0 };
    let path = Path::new(|b| {
        b.move_to(Point::new(
            center.x - half * 0.6,
            center.y - flip * half * 0.25,
        ));
        b.line_to(Point::new(center.x, center.y + flip * half * 0.35));
        b.line_to(Point::new(
            center.x + half * 0.6,
            center.y - flip * half * 0.25,
        ));
    });
    frame.stroke(
        &path,
        Stroke::default()
            .with_color(color)
            .with_width(1.3)
            .with_line_cap(iced::widget::canvas::LineCap::Round),
    );
}

/// 3/4 ring whose rotation follows the clock; redrawn on every app tick.
fn draw_spinner(frame: &mut Frame, center: Point, radius: f32, millis: u32, color: Color) {
    let start = (millis as f32 / 1000.0) * std::f32::consts::TAU;
    let faint = Color { a: 0.25, ..color };
    frame.stroke(
        &Path::circle(center, radius),
        Stroke::default().with_color(faint).with_width(1.4),
    );
    frame.stroke(
        &Path::new(|b| {
            b.arc(iced::widget::canvas::path::Arc {
                center,
                radius,
                start_angle: iced::Radians(start),
                end_angle: iced::Radians(start + std::f32::consts::FRAC_PI_2 * 1.5),
            });
        }),
        Stroke::default()
            .with_color(color)
            .with_width(1.4)
            .with_line_cap(iced::widget::canvas::LineCap::Round),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ligatures_use_advanced_shaping_only_for_punctuation_runs() {
        assert_eq!(run_shaping(false, "a => b"), Shaping::Basic);
        assert_eq!(run_shaping(true, "a => b"), Shaping::Advanced);
        assert_eq!(run_shaping(true, "x != y"), Shaping::Advanced);
        assert_eq!(run_shaping(true, "palavras e 123"), Shaping::Basic);
    }

    #[test]
    fn prompt_chips_sit_at_the_right_and_give_way_to_long_input() {
        assert_eq!(
            prompt_chips_x(&[40.0, 60.0], 6.0, 500.0, 100.0),
            Some(394.0)
        );
        assert_eq!(prompt_chips_x(&[40.0, 60.0], 6.0, 500.0, 395.0), None);
        assert_eq!(prompt_chips_x(&[], 6.0, 500.0, 0.0), None);
    }

    #[test]
    fn secret_columns_count_chars_not_bytes() {
        assert_eq!(secret_columns("ação pwd=hunter2 ok"), vec![9..16]);
        assert!(secret_columns("ls -la").is_empty());
    }
    use crate::terminal::{cell_metrics_for_font_size, FONT_SIZE};

    #[test]
    fn dragging_past_an_edge_scrolls_faster_the_farther_it_goes() {
        let lines = |y| drag_scroll_lines(y, 100.0, 500.0, 20.0);
        assert_eq!([lines(100.0), lines(300.0), lines(500.0)], [0, 0, 0]);
        assert_eq!([lines(99.0), lines(79.0), lines(50.0)], [1, 2, 3]);
        assert_eq!([lines(501.0), lines(545.0)], [-1, -3]);
        assert_eq!([lines(-900.0), lines(3000.0)], [10, -10]);
    }

    #[test]
    fn wheel_steps_are_one_per_notch_and_keep_direction() {
        assert_eq!(wheel_steps(3), 1);
        assert_eq!(wheel_steps(-6), -2);
        assert_eq!(wheel_steps(1), 1);
        assert_eq!(wheel_steps(-1), -1);
        assert_eq!(wheel_steps(4), 2);
    }

    #[test]
    fn hyperlink_tip_keeps_host_and_end_of_long_uris() {
        assert_eq!(
            hyperlink_tip_label("https://dev.azure.com", 96),
            "https://dev.azure.com"
        );
        let long = format!("https://dev.azure.com/{}/final.rs", "a".repeat(200));
        let tip = hyperlink_tip_label(&long, 40);
        assert_eq!(tip.chars().count(), 40);
        assert!(tip.starts_with("https://dev.azure.com/"));
        assert!(tip.ends_with("final.rs"));
        assert!(tip.contains('…'));
        // Controles no destino nunca chegam a tela.
        assert_eq!(
            hyperlink_tip_label("https://a.example/\x1b[2J", 96),
            "https://a.example/[2J"
        );
    }

    #[test]
    fn cursor_preference_replaces_default_block_but_program_shape_wins() {
        use CursorShape as Shape;
        use TerminalCursorStyle as Pref;
        // Preference applies over the emulator default (block).
        assert_eq!(
            effective_cursor_shape(Pref::Beam, Shape::Block, true, false, true),
            Some(Shape::Beam)
        );
        assert_eq!(
            effective_cursor_shape(Pref::Underline, Shape::Block, true, false, true),
            Some(Shape::Underline)
        );
        assert_eq!(
            effective_cursor_shape(Pref::Block, Shape::Block, true, false, true),
            Some(Shape::Block)
        );
        // A shape the program explicitly requested wins while it lasts.
        assert_eq!(
            effective_cursor_shape(Pref::Block, Shape::Beam, true, false, true),
            Some(Shape::Beam)
        );
        assert_eq!(
            effective_cursor_shape(Pref::Beam, Shape::Underline, true, false, true),
            Some(Shape::Underline)
        );
        assert_eq!(
            effective_cursor_shape(Pref::Beam, Shape::Hidden, true, false, true),
            None
        );
        // Unfocused panes keep the hollow outline and never blink away.
        assert_eq!(
            effective_cursor_shape(Pref::Beam, Shape::Block, false, true, false),
            Some(Shape::HollowBlock)
        );
        // Blinking hides only the focused cursor in the off phase.
        assert_eq!(
            effective_cursor_shape(Pref::Block, Shape::Block, true, true, false),
            None
        );
        assert_eq!(
            effective_cursor_shape(Pref::Block, Shape::Block, true, true, true),
            Some(Shape::Block)
        );
        assert_eq!(
            effective_cursor_shape(Pref::Block, Shape::Block, true, false, false),
            Some(Shape::Block)
        );
    }

    #[test]
    fn computes_widget_grid_size_subtracting_padding() {
        let mut appearance = TerminalAppearance::default();
        let (cw, ch) = cell_metrics_for_font_size(FONT_SIZE);
        appearance.font_size = FONT_SIZE;
        appearance.cell_width = cw;
        appearance.cell_height = ch;

        let bounds = Rectangle::new(
            Point::ORIGIN,
            Size::new(
                80.0 * cw + TERMINAL_LEFT_PADDING + TERMINAL_PADDING,
                24.0 * ch + TERMINAL_PADDING * 2.0,
            ),
        );
        assert_eq!(
            TerminalWidget::<()>::grid_size_for_bounds(bounds, &appearance),
            GridSize { cols: 80, rows: 24 }
        );
    }

    #[test]
    fn clamps_tiny_widget_bounds_to_minimum_grid() {
        let appearance = TerminalAppearance::default();
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(12.0, 12.0));
        assert_eq!(
            TerminalWidget::<()>::grid_size_for_bounds(bounds, &appearance),
            GridSize { cols: 2, rows: 1 }
        );
    }

    #[test]
    fn larger_font_size_produces_fewer_grid_columns_and_rows() {
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(900.0, 500.0));
        let small = TerminalAppearance::from_config(&orbit_core::AppConfig {
            font_size: 11.0,
            ..Default::default()
        });
        let large = TerminalAppearance::from_config(&orbit_core::AppConfig {
            font_size: 20.0,
            ..Default::default()
        });
        let small_grid = TerminalWidget::<()>::grid_size_for_bounds(bounds, &small);
        let large_grid = TerminalWidget::<()>::grid_size_for_bounds(bounds, &large);
        assert!(small_grid.cols > large_grid.cols);
        assert!(small_grid.rows > large_grid.rows);
    }

    #[test]
    fn block_layout_inserts_gap_and_keeps_last_row_anchored() {
        let layout = BlockRowLayout::from_viewport(
            10,
            4,
            vec![12],
            Vec::new(),
            Vec::new(),
            None,
            20.0,
            BLOCK_GAP_PX,
        );
        let linear = BlockRowLayout::from_viewport(
            10,
            4,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            None,
            20.0,
            BLOCK_GAP_PX,
        );

        assert_eq!(BLOCK_GAP_PX, 32.0);
        assert_eq!(linear.row_y(2), 40.0);
        assert_eq!(layout.row_y(3), 60.0);
        assert_eq!(layout.row_y(1), 20.0 - BLOCK_GAP_PX);
        assert_eq!(layout.row_y(2) - (layout.row_y(1) + 20.0), BLOCK_GAP_PX);
        assert_eq!(layout.row_y(3) - layout.row_y(2), 20.0);
        assert_eq!(layout.row_for_y(35.0), 2);
    }

    #[test]
    fn block_layout_stays_top_aligned_while_cursor_fits() {
        // Two blocks near the top of a fresh 10-row screen: the gap must not push row 0 up.
        let layout = BlockRowLayout::from_viewport(
            0,
            10,
            vec![2],
            Vec::new(),
            Vec::new(),
            Some(3),
            20.0,
            BLOCK_GAP_PX,
        );
        assert_eq!(layout.row_y(0), 0.0);
        assert_eq!(layout.row_y(2), 40.0 + BLOCK_GAP_PX);
    }

    #[test]
    fn collapsed_output_folds_hidden_rows_into_disclosure_row() {
        let output = CollapsedOutput {
            block_id: BlockId::nil(),
            disclosure_line: 5,
            end_line: 15,
            hidden_lines: 10,
            card: false,
            prompt_col: None,
        };
        let layout = BlockRowLayout::from_viewport(
            0,
            20,
            Vec::new(),
            vec![output],
            Vec::new(),
            Some(16),
            20.0,
            BLOCK_GAP_PX,
        );
        assert!(!layout.is_hidden_row(5));
        assert!(layout.is_hidden_row(6));
        assert!(layout.is_hidden_row(14));
        assert!(!layout.is_hidden_row(15));
        assert_eq!(layout.row_y(15), 6.0 * 20.0);
        assert_eq!(layout.disclosure_block_for_row(5), Some(BlockId::nil()));
        assert_ne!(layout.row_for_y(6.0 * 20.0 + 10.0), 10);

        // Off-screen disclosure rows never hide on-screen output.
        let scrolled = BlockRowLayout::from_viewport(
            8,
            6,
            Vec::new(),
            vec![output],
            Vec::new(),
            None,
            20.0,
            BLOCK_GAP_PX,
        );
        assert!((0..6).all(|row| !scrolled.is_hidden_row(row)));
    }

    #[test]
    fn a_card_opens_space_below_the_output_and_can_fold_all_of_it() {
        let id = BlockId::nil();
        let slot = |end_line| CardSlot {
            block_id: id,
            end_line,
            height: 100.0,
            gap: 0.0,
        };
        let layout = |top, rows, folded: Vec<CollapsedOutput>, end, cursor, overscroll| {
            BlockRowLayout::with_cards(
                top,
                rows,
                Vec::new(),
                folded,
                Vec::new(),
                &[slot(end)],
                overscroll,
                cursor,
                20.0,
                0.0,
            )
        };
        let folded = CollapsedOutput {
            block_id: id,
            disclosure_line: 1,
            end_line: 5,
            hidden_lines: 4,
            card: true,
            prompt_col: None,
        };

        // Text above, card, next prompt.
        let plain = layout(0, 20, Vec::new(), 5, Some(6), 0.0);
        assert_eq!(plain.cards, [(id, 100.0, 100.0)]);
        assert_eq!((plain.row_y(4), plain.row_y(5)), (80.0, 200.0));
        assert_eq!(plain.card_bottom(id), Some(200.0));

        // Folded: every line of the output is hidden, the first one included.
        let fold = layout(0, 20, vec![folded], 5, Some(6), 0.0);
        assert!((1..5).all(|row| fold.is_hidden_row(row)));
        assert_eq!(fold.cards, [(id, 20.0, 100.0)]);
        assert_eq!(fold.row_y(5), 120.0);
        assert_eq!(fold.disclosure_block_for_row(1), None);

        // The output goes on past the viewport: the card stays under the command.
        let long = CollapsedOutput {
            end_line: 90,
            ..folded
        };
        let cut = layout(0, 20, vec![long], 90, None, 0.0);
        assert_eq!(cut.cards, [(id, 20.0, 100.0)]);
        assert!(layout(0, 20, Vec::new(), 90, None, 0.0).cards.is_empty());

        // No line break at the end: the last line stays for the prompt, below the card.
        let open = CollapsedOutput {
            end_line: 4,
            prompt_col: Some(7),
            ..folded
        };
        let shared = layout(0, 20, vec![open], 4, Some(4), 0.0);
        assert!((1..4).all(|row| shared.is_hidden_row(row)));
        assert!(!shared.is_hidden_row(4));
        assert_eq!((shared.cards[0].1, shared.row_y(4)), (20.0, 120.0));
        assert_eq!(shared.covered_rows().collect::<Vec<_>>(), [4]);
        assert!(shared.covers(4, 6) && !shared.covers(4, 7) && !shared.covers(3, 0));

        // The command scrolled away: the output shows as text, with the card after it.
        let tail = layout(3, 20, vec![folded], 5, Some(6), 0.0);
        assert!((0..20).all(|row| !tail.is_hidden_row(row)));
        assert_eq!(tail.cards, [(id, 40.0, 100.0)]);
    }

    #[test]
    fn the_wheel_goes_past_what_is_folded() {
        let fold = |start, end, card| CollapsedOutput {
            block_id: BlockId::new_v4(),
            disclosure_line: start,
            end_line: end,
            hidden_lines: 0,
            card,
            prompt_col: None,
        };
        let view = |bottom: i64| (bottom - 29, bottom + 1);
        // Lines 90 to 110 are under a card, and the prompt is in 110.
        let folds = [fold(90, 110, true)];
        assert_eq!(past_folds(3, view(110), 110, &folds), 23);
        assert_eq!(past_folds(-3, view(87), 110, &folds), -23);
        // Away from it, one row is one row.
        assert_eq!(past_folds(3, view(80), 110, &folds), 3);
        assert_eq!(past_folds(-3, view(80), 110, &folds), -3);
        assert_eq!(past_folds(-3, view(110), 110, &folds), 0);
        // The line with "show more" stays on screen.
        let folds = [fold(90, 110, false)];
        assert_eq!(past_folds(1, view(110), 110, &folds), 20);
        assert_eq!(past_folds(-1, view(90), 110, &folds), -20);
        // Longer than the screen: going down opens it at its second line, and there it scrolls.
        let folds = [fold(90, 300, true)];
        assert_eq!(past_folds(-1, view(89), 300, &folds), -31);
        assert_eq!(past_folds(-3, view(120), 300, &folds), -3);
        assert_eq!(past_folds(3, view(200), 300, &folds), 3);
    }

    #[test]
    fn rows_pushed_out_by_a_card_come_back_with_overscroll() {
        let id = BlockId::nil();
        let slot = CardSlot {
            block_id: id,
            end_line: 5,
            height: 100.0,
            gap: 0.0,
        };
        let layout = |overscroll| {
            BlockRowLayout::with_cards(
                0,
                10,
                Vec::new(),
                Vec::new(),
                Vec::new(),
                &[slot],
                overscroll,
                Some(9),
                20.0,
                0.0,
            )
        };
        let bottom = layout(0.0);
        assert_eq!((bottom.pushed_out, bottom.row_y(0)), (100.0, -100.0));
        assert_eq!(bottom.row_y(9), 180.0);
        assert!((0..10).all(|row| !bottom.is_hidden_row(row)));

        let top = layout(f32::MAX);
        assert_eq!((top.overscroll, top.row_y(0)), (100.0, 0.0));
        assert_eq!(top.cards, [(id, 100.0, 100.0)]);
        assert!(!top.is_hidden_row(4));
        assert!((5..10).all(|row| top.is_hidden_row(row)));
    }

    #[test]
    fn expanded_long_output_gets_collapse_row_below_last_line() {
        let output = CollapsedOutput {
            block_id: BlockId::nil(),
            disclosure_line: 5,
            end_line: 15,
            hidden_lines: 10,
            card: false,
            prompt_col: None,
        };
        let layout = BlockRowLayout::from_viewport(
            0,
            20,
            Vec::new(),
            Vec::new(),
            vec![output],
            Some(10),
            20.0,
            BLOCK_GAP_PX,
        );
        // Rows are not hidden; one extra row is inserted before line 15.
        assert!((0..20).all(|row| !layout.is_hidden_row(row)));
        assert_eq!(layout.row_y(14), 14.0 * 20.0);
        assert_eq!(layout.row_y(15), 16.0 * 20.0);
        assert_eq!(layout.collapse_block_at_y(14.5 * 20.0 + 5.0), None);
        assert_eq!(
            layout.collapse_block_at_y(15.0 * 20.0 + 5.0),
            Some(BlockId::nil())
        );
        assert_eq!(layout.collapse_block_at_y(16.0 * 20.0 + 5.0), None);

        // Output ending past the viewport, or short output (no entry), gets no label.
        let cut = BlockRowLayout::from_viewport(
            0,
            10,
            Vec::new(),
            Vec::new(),
            vec![output],
            None,
            20.0,
            BLOCK_GAP_PX,
        );
        assert!(cut.collapse_labels.is_empty());
        let none = BlockRowLayout::from_viewport(
            0,
            20,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            None,
            20.0,
            BLOCK_GAP_PX,
        );
        assert!(none.collapse_labels.is_empty());
    }

    #[test]
    fn action_bar_hit_test_maps_positions_to_actions() {
        let actions = block_actions(BlockStatus::Failed(2));
        assert_eq!(actions[0], BlockAction::FixWithAgent);
        let bar = action_bar_rect(1000.0, 100.0, 20.0, actions.len());
        assert_eq!(bar.width, 4.0 * 28.0 + 4.0);
        assert_eq!(bar.height, 32.0);
        assert_eq!(bar.x + bar.width, 1000.0 - ACTION_BAR_RIGHT_INSET);
        assert_eq!(bar.y, 94.0);

        let center_of = |index: usize| action_button_rect(bar, index).center();
        for (index, action) in [
            BlockAction::FixWithAgent,
            BlockAction::ExplainError,
            BlockAction::Rerun,
            BlockAction::More,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                action_hit_test(bar, actions, center_of(index)),
                Some(action)
            );
        }
        // Bar padding, above the bar and left of it are not buttons.
        assert_eq!(
            action_hit_test(bar, actions, Point::new(bar.x + 1.0, bar.y + 16.0)),
            None
        );
        assert_eq!(
            action_hit_test(bar, actions, Point::new(bar.x + 20.0, bar.y - 1.0)),
            None
        );
        assert_eq!(
            action_hit_test(bar, actions, Point::new(bar.x - 5.0, bar.y + 16.0)),
            None
        );
    }

    #[test]
    fn block_actions_follow_block_status() {
        use BlockAction::*;
        assert_eq!(
            block_actions(BlockStatus::Succeeded),
            &[CopyCommand, CopyOutput, Rerun, More]
        );
        assert_eq!(
            block_actions(BlockStatus::Failed(1)),
            &[FixWithAgent, ExplainError, Rerun, More]
        );
        for status in [BlockStatus::Running, BlockStatus::Pending] {
            assert_eq!(block_actions(status), &[Stop, CopyOutput, More]);
        }
    }

    #[test]
    fn overlay_tokens_are_precomposited_in_srgb() {
        let bg = Color::from_rgb8(0x11, 0x12, 0x14);
        let hover = over(bg, Color::from_rgba(1.0, 1.0, 1.0, 0.035));
        let [r, g, b, a] = hover.into_rgba8();
        assert_eq!((r, g, b, a), (0x19, 0x1A, 0x1C, 255));
    }

    #[test]
    fn sticky_label_keeps_the_first_line_and_cuts_with_an_ellipsis() {
        assert_eq!(sticky_command_label("cargo test", 40), "cargo test");
        assert_eq!(
            sticky_command_label("cargo test --workspace", 10),
            "cargo tes…"
        );
        assert_eq!(sticky_command_label("  ls -la  ", 10), "ls -la");
        assert_eq!(
            sticky_command_label("for f in *\ndo echo $f\ndone", 40),
            "for f in *…"
        );
        assert_eq!(sticky_command_label("\n\n  git log\n", 40), "git log");
        assert_eq!(sticky_command_label("echo", 0), "");
        assert_eq!(sticky_command_label("echo ok", 1), "…");
    }

    #[test]
    fn sticky_strip_pins_long_output_until_the_header_returns() {
        let appearance = TerminalAppearance::from_config(&orbit_core::AppConfig::default());
        let mut session = TerminalSession::new(SessionId::nil(), 80, 10, &appearance);
        let mut script = String::from("\x1b]133;A\x07$ \x1b]133;B\x07seq 120\r\n\x1b]133;C\x07");
        for n in 1..=120 {
            script.push_str(&format!("{n}\r\n"));
        }
        script.push_str("\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07");
        session.feed(script.as_bytes());
        let first = session.blocks().blocks()[0].id;
        session.toggle_block_expanded(first);

        // Bottom of the output: the header scrolled away long ago.
        let layout = BlockRowLayout::for_session(&session, &appearance);
        let (block, strip) =
            sticky_strip(&session, &layout, &appearance, 800.0).expect("pinned header");
        assert_eq!(block.command, "seq 120");
        assert_eq!(strip.height, appearance.cell_height);
        assert_eq!(strip.width, 800.0);

        // Short commands after it: their gaps push the first rows above the canvas, and the
        // strip stays inside it.
        for _ in 0..2 {
            session.feed(b"true\r\n\x1b]133;C\x07\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07");
        }
        let layout = BlockRowLayout::for_session(&session, &appearance);
        assert!(TERMINAL_PADDING + layout.row_y(0) < 0.0);
        let (block, strip) =
            sticky_strip(&session, &layout, &appearance, 800.0).expect("pinned header");
        assert_eq!(block.command, "seq 120");
        assert!(strip.y >= 0.0 && strip.y < appearance.cell_height + TERMINAL_PADDING);

        // Back at the top of the scrollback the real header is on screen.
        session.scroll_display(Scroll::Top);
        let layout = BlockRowLayout::for_session(&session, &appearance);
        assert!(sticky_strip(&session, &layout, &appearance, 800.0).is_none());
    }

    #[test]
    fn running_clock_formats_minutes_and_seconds() {
        assert_eq!(running_clock(0), "0:00");
        assert_eq!(running_clock(42), "0:42");
        assert_eq!(running_clock(125), "2:05");
        assert_eq!(running_clock(-3), "0:00");
    }

    #[test]
    fn bar_target_prefers_hover_then_focus_then_latest_when_always_on() {
        let (a, b, c) = (BlockId::new_v4(), BlockId::new_v4(), BlockId::new_v4());
        // Off: nothing without hover/focus, identical to the old behaviour.
        assert_eq!(pick_bar_target(None, None, false, Some(c)), None);
        assert_eq!(pick_bar_target(Some(a), Some(b), false, Some(c)), Some(a));
        assert_eq!(pick_bar_target(None, Some(b), false, Some(c)), Some(b));
        // On: the latest block shows the bar, but hover and focus still win.
        assert_eq!(pick_bar_target(None, None, true, Some(c)), Some(c));
        assert_eq!(pick_bar_target(Some(a), None, true, Some(c)), Some(a));
        assert_eq!(pick_bar_target(None, Some(b), true, Some(c)), Some(b));
        assert_eq!(pick_bar_target(None, None, true, None), None);
    }

    #[test]
    fn compact_density_shrinks_block_gap() {
        let comfy = BlockRowLayout::from_viewport(
            10,
            4,
            vec![12],
            Vec::new(),
            Vec::new(),
            None,
            20.0,
            32.0,
        );
        let compact = BlockRowLayout::from_viewport(
            10,
            4,
            vec![12],
            Vec::new(),
            Vec::new(),
            None,
            20.0,
            crate::density::DensityMetrics::COMPACT.block_gap_px(),
        );
        assert_eq!(compact.row_y(2) - (compact.row_y(1) + 20.0), 22.0);
        assert!(compact.row_y(1) > comfy.row_y(1));
    }
}

/// Medidor de desempenho do grid (nao roda no CI). Para medir:
/// `cargo test --release -p orbit bench_draw_terminal -- --ignored --nocapture`
#[cfg(test)]
mod bench {
    use std::time::{Duration, Instant};

    use orbit_core::{LinkDetector, SessionId, WorkspaceLinkContext};

    use super::draw_terminal;
    use crate::terminal::perf::{mean, percentile};
    use crate::terminal::{TerminalAppearance, TerminalSession};

    const COLS: u16 = 220;
    const ROWS: u16 = 64;
    const ITERATIONS: usize = 40;

    fn dense_colored_screen() -> Vec<u8> {
        let mut out = String::new();
        for row in 0..(ROWS as usize * 3) {
            let mut line = String::new();
            let mut col = 0usize;
            let mut word = 0usize;
            while col + 12 < COLS as usize {
                let color = 31 + (row + word) % 7;
                let piece = match word % 9 {
                    3 => format!("src/mod_{row}.rs:{word}"),
                    6 => format!("https://example.com/r/{row}/{word}"),
                    _ => format!("token{}", row * 31 + word),
                };
                if (word + row).is_multiple_of(5) {
                    line.push_str(&format!(
                        "\x1b[1;{color};4{}m{piece}\x1b[0m ",
                        (row + word) % 8
                    ));
                } else {
                    line.push_str(&format!("\x1b[{color}m{piece}\x1b[0m "));
                }
                col += piece.len() + 1;
                word += 1;
            }
            out.push_str(&line);
            out.push_str("\r\n");
        }
        out.into_bytes()
    }

    fn plain_screen() -> Vec<u8> {
        let mut out = String::new();
        for row in 0..(ROWS as usize * 3) {
            let words: Vec<String> = (0..30).map(|i| format!("w{}", row * 7 + i)).collect();
            let mut line = words.join(" ");
            line.truncate(COLS as usize - 1);
            out.push_str(&line);
            out.push_str("\r\n");
        }
        out.into_bytes()
    }

    fn measure(name: &str, bytes: &[u8], blocks_mode: bool) -> Duration {
        let appearance = TerminalAppearance::default();
        let mut session = TerminalSession::new(SessionId::nil(), COLS, ROWS, &appearance);
        session.feed(bytes);
        let renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
            iced::Font::MONOSPACE,
            iced::Pixels(14.0),
        ));
        let size = iced::Size::new(
            COLS as f32 * appearance.cell_width + 40.0,
            ROWS as f32 * appearance.cell_height + 40.0,
        );
        let detector = LinkDetector::default();
        let context = WorkspaceLinkContext::default();
        let mut renderer = renderer;
        let (pw, ph) = (size.width as u32, size.height as u32);
        let mut pixmap = tiny_skia::Pixmap::new(pw, ph).expect("pixmap");
        let mut mask = tiny_skia::Mask::new(pw, ph).expect("mask");
        let viewport =
            iced::advanced::graphics::Viewport::with_physical_size(iced::Size::new(pw, ph), 1.0);
        let damage = [iced::Rectangle::with_size(size)];
        let mut times = Vec::with_capacity(ITERATIONS);
        let mut raster_times = Vec::with_capacity(ITERATIONS);
        let mut primitives = 0usize;
        for i in 0..ITERATIONS + 3 {
            let mut frame = iced::widget::canvas::Frame::new(&renderer, size);
            let started = Instant::now();
            draw_terminal(
                &mut frame,
                &session,
                size,
                blocks_mode,
                appearance,
                &detector,
                &context,
                super::Hover::default(),
            );
            let took = started.elapsed();
            let geometry = frame.into_geometry();
            primitives = text_count(&geometry);
            let raster_started = Instant::now();
            iced::advanced::graphics::geometry::Renderer::draw_geometry(&mut renderer, geometry);
            if let iced::Renderer::Secondary(skia) = &mut renderer {
                skia.draw(
                    &mut pixmap.as_mut(),
                    &mut mask,
                    &viewport,
                    &damage,
                    iced::Color::BLACK,
                    &[] as &[&str],
                );
            }
            let raster = raster_started.elapsed();
            if i >= 3 {
                times.push(took);
                raster_times.push(raster);
            }
        }
        println!(
            "{name}: rasterizar (tiny-skia) media {:.3} ms, p95 {:.3} ms, textos por quadro {primitives}",
            mean(&raster_times).unwrap_or_default().as_secs_f64() * 1000.0,
            percentile(&raster_times, 95).unwrap_or_default().as_secs_f64() * 1000.0,
        );
        let avg = mean(&times).unwrap_or_default();
        println!(
            "{name}: media {:.3} ms, p95 {:.3} ms ({COLS}x{ROWS}, {ITERATIONS} quadros)",
            avg.as_secs_f64() * 1000.0,
            percentile(&times, 95).unwrap_or_default().as_secs_f64() * 1000.0,
        );
        avg
    }

    type FallbackGeometry =
        <iced::Renderer as iced::advanced::graphics::geometry::Renderer>::Geometry;

    fn text_count(geometry: &FallbackGeometry) -> usize {
        match geometry {
            FallbackGeometry::Secondary(iced_tiny_skia::Geometry::Live { text, .. }) => text.len(),
            FallbackGeometry::Secondary(iced_tiny_skia::Geometry::Cache(cache)) => cache.text.len(),
            FallbackGeometry::Primary(_) => 0,
        }
    }

    #[test]
    #[ignore = "medidor de desempenho; rode com --ignored --release"]
    fn bench_draw_terminal() {
        measure("grade colorida com links", &dense_colored_screen(), false);
        measure("texto simples", &plain_screen(), false);
        measure("grade colorida, modo blocos", &dense_colored_screen(), true);
    }
}
