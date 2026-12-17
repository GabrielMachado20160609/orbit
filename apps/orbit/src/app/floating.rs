//! Painel flutuante sobre o layout: uma aba de terminal desenhada num cartão que flutua
//! acima da janela principal, arrastável pelo cabeçalho.
//!
//! Como as janelas destacadas, a aba continua no `TabManager` do workspace (sessões,
//! PTYs e persistência não mudam); o painel só desenha a grade de painéis dela e recebe
//! o teclado quando está em foco. Há um painel por vez.

use super::*;
use iced::widget::{column, row};
use iced::{Point, Rectangle, Vector};

/// Tamanho do cartão flutuante.
const FLOAT_SIZE: Size = Size::new(640.0, 400.0);
/// Altura do cabeçalho do cartão (área de arrastar).
const FLOAT_HEADER: f32 = 32.0;
/// Margem mínima entre o cartão e a borda da janela.
const FLOAT_MARGIN: f32 = 8.0;

#[derive(Debug, Clone)]
pub(crate) enum FloatMsg {
    FocusPane(pane_grid::Pane),
    ResizePane(pane_grid::ResizeEvent),
    ClosePane(pane_grid::Pane),
    /// Clique no cabeçalho: foca o painel e começa a arrastar.
    DragStart,
    /// Cursor na janela (arrasta, se o cabeçalho estiver pressionado).
    Pointer(Point),
    /// Botão esquerdo pressionado em qualquer lugar: fora do cartão tira o foco dele.
    Pressed,
    DragEnd,
    Hide,
    Dock,
}

/// Estado do painel flutuante.
#[derive(Debug, Default)]
pub(crate) struct FloatingPanel {
    slot: Option<FloatingSlot>,
    /// Última posição do cursor na janela (só acompanhada com foco ou arrastando).
    cursor: Option<Point>,
}

#[derive(Debug, Clone, Copy)]
struct FloatingSlot {
    workspace: WorkspaceId,
    tab: TabId,
    /// Canto superior esquerdo do cartão, em coordenadas da janela.
    position: Point,
    visible: bool,
    focused: bool,
    drag: Drag,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Drag {
    Idle,
    /// Botão pressionado no cabeçalho; o deslocamento vem do primeiro movimento.
    Pressed,
    Moving {
        grab: Vector,
    },
}

impl FloatingPanel {
    pub fn float(&mut self, workspace: WorkspaceId, tab: TabId, window: Size) {
        self.slot = Some(FloatingSlot {
            workspace,
            tab,
            position: default_position(window),
            visible: true,
            focused: true,
            drag: Drag::Idle,
        });
    }

    pub fn tab(&self) -> Option<(WorkspaceId, TabId)> {
        self.slot.map(|s| (s.workspace, s.tab))
    }

    pub fn is_floating(&self, tab: TabId) -> bool {
        self.slot.is_some_and(|s| s.tab == tab)
    }

    pub fn is_visible(&self) -> bool {
        self.slot.is_some_and(|s| s.visible)
    }

    pub fn is_focused(&self) -> bool {
        self.slot.is_some_and(|s| s.visible && s.focused)
    }

    pub fn is_dragging(&self) -> bool {
        self.slot.is_some_and(|s| s.drag != Drag::Idle)
    }

    /// Precisa acompanhar o cursor: arrastando ou com foco (para notar cliques fora).
    pub fn tracks_pointer(&self) -> bool {
        self.is_dragging() || self.is_focused()
    }

    fn contains(&self, point: Point) -> bool {
        self.slot
            .is_some_and(|s| s.visible && Rectangle::new(s.position, FLOAT_SIZE).contains(point))
    }

    /// Clique fora do cartão com o painel em foco (e sem arrastar).
    fn pressed_outside(&self) -> bool {
        self.is_focused()
            && !self.is_dragging()
            && self.cursor.is_some_and(|cursor| !self.contains(cursor))
    }

    pub fn set_focused(&mut self, focused: bool) {
        if let Some(slot) = &mut self.slot {
            slot.focused = focused && slot.visible;
        }
    }

    pub fn set_visible(&mut self, visible: bool) {
        if let Some(slot) = &mut self.slot {
            slot.visible = visible;
            slot.focused = visible;
            slot.drag = Drag::Idle;
        }
    }

    pub fn clear(&mut self) {
        self.slot = None;
    }

    fn position(&self) -> Option<Point> {
        self.slot.map(|s| s.position)
    }

    fn drag_start(&mut self) {
        if let Some(slot) = &mut self.slot {
            slot.drag = Drag::Pressed;
            slot.focused = true;
        }
    }

    /// Move o cartão acompanhando o cursor, sem deixar o cabeçalho sair da janela.
    fn drag_move(&mut self, cursor: Point, window: Size) {
        let Some(slot) = &mut self.slot else {
            return;
        };
        let grab = match slot.drag {
            Drag::Idle => return,
            Drag::Pressed => {
                let grab = cursor - slot.position;
                slot.drag = Drag::Moving { grab };
                grab
            }
            Drag::Moving { grab } => grab,
        };
        slot.position = clamp_position(cursor - grab, window);
    }

    fn drag_end(&mut self) {
        if let Some(slot) = &mut self.slot {
            slot.drag = Drag::Idle;
        }
    }
}

/// Posição inicial: canto inferior direito, com margem.
fn default_position(window: Size) -> Point {
    clamp_position(
        Point::new(
            window.width - FLOAT_SIZE.width - 48.0,
            window.height - FLOAT_SIZE.height - 64.0,
        ),
        window,
    )
}

fn clamp_position(p: Point, window: Size) -> Point {
    let max_x = (window.width - FLOAT_SIZE.width - FLOAT_MARGIN).max(FLOAT_MARGIN);
    let max_y = (window.height - FLOAT_HEADER - FLOAT_MARGIN).max(FLOAT_MARGIN);
    Point::new(
        p.x.clamp(FLOAT_MARGIN, max_x),
        p.y.clamp(FLOAT_MARGIN, max_y),
    )
}

/// Cursor e cliques enquanto o painel tem foco ou está sendo arrastado.
pub(super) fn listen_float_pointer(
    event: Event,
    _status: event::Status,
    _window: window::Id,
) -> Option<Message> {
    match event {
        Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
            Some(Message::Floating(FloatMsg::Pointer(position)))
        }
        Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)) => {
            Some(Message::Floating(FloatMsg::Pressed))
        }
        Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left))
        | Event::Mouse(iced::mouse::Event::CursorLeft) => {
            Some(Message::Floating(FloatMsg::DragEnd))
        }
        _ => None,
    }
}

impl OrbitApp {
    fn floating_tab(&self) -> Option<&TerminalTab> {
        let (workspace, tab) = self.floating.tab()?;
        self.workspace_tabs.get(&workspace)?.tab_by_id(tab)
    }

    fn floating_tab_mut(&mut self) -> Option<&mut TerminalTab> {
        let (workspace, tab) = self.floating.tab()?;
        self.workspace_tabs.get_mut(&workspace)?.tab_mut_by_id(tab)
    }

    /// Sessão que recebe o teclado quando o painel flutuante está em foco.
    pub(super) fn floating_focused_session(&self) -> Option<SessionId> {
        if !self.floating.is_focused() {
            return None;
        }
        self.floating_tab()?.focused_session()
    }

    /// Comando "Painel flutuante": mostra ou esconde o painel que já existe; sem painel,
    /// faz a aba de terminal ativa flutuar sobre o layout.
    pub(super) fn toggle_floating_panel(&mut self) -> Task<Message> {
        if self.floating.tab().is_some() {
            let show = !self.floating.is_visible();
            self.floating.set_visible(show);
            self.sync_terminal_focus();
            return Task::none();
        }
        let Some(tab) = self.active_tab() else {
            return Task::none();
        };
        if !tab.is_terminal() || self.detached.window_for_tab(tab.id).is_some() {
            self.block_notice =
                Some(tr("Só abas de terminal desta janela podem flutuar.").to_string());
            return Task::none();
        }
        let tab_id = tab.id;
        self.floating
            .float(self.active_workspace, tab_id, self.window_size);

        // A janela principal passa para a aba vizinha.
        if let Some(tabs) = self.workspace_tabs.get_mut(&self.active_workspace) {
            if tabs.len() > 1 {
                tabs.next_tab();
            }
        }
        self.sync_active_tool_tab();
        self.sync_terminal_focus();
        Task::none()
    }

    /// Devolve a aba flutuante para o layout, já selecionada.
    fn dock_floating_panel(&mut self) {
        if let Some((workspace, tab)) = self.floating.tab() {
            if let Some(tabs) = self.workspace_tabs.get_mut(&workspace) {
                tabs.select_tab(tab);
            }
        }
        self.floating.clear();
        self.sync_active_tool_tab();
        self.sync_terminal_focus();
        self.persist_state();
    }

    /// Solta o painel quando a aba dele deixou de existir.
    pub(super) fn prune_floating_panel(&mut self) {
        let Some((workspace, tab)) = self.floating.tab() else {
            return;
        };
        let alive = self
            .workspace_tabs
            .get(&workspace)
            .is_some_and(|tabs| tabs.tab_by_id(tab).is_some());
        if !alive {
            self.floating.clear();
            self.sync_terminal_focus();
        }
    }

    pub(super) fn handle_floating(&mut self, msg: FloatMsg) -> Task<Message> {
        match msg {
            FloatMsg::FocusPane(pane) => {
                if let Some(tab) = self.floating_tab_mut() {
                    tab.focus_pane(pane);
                }
                self.floating.set_focused(true);
                self.sync_terminal_focus();
                self.persist_state();
            }
            FloatMsg::ResizePane(event) => {
                if let Some(tab) = self.floating_tab_mut() {
                    tab.resize_pane(event);
                }
                self.persist_state();
            }
            FloatMsg::ClosePane(pane) => {
                let session = self
                    .floating_tab()
                    .and_then(|tab| tab.terminal_parts())
                    .and_then(|(panes, _, _)| panes.get(pane).copied());
                if let Some(session) = session {
                    self.close_floating_session(session);
                }
            }
            FloatMsg::DragStart => {
                self.floating.drag_start();
                self.sync_terminal_focus();
            }
            FloatMsg::Pointer(cursor) => {
                self.floating.cursor = Some(cursor);
                self.floating.drag_move(cursor, self.window_size);
            }
            FloatMsg::Pressed => {
                if self.floating.pressed_outside() {
                    self.floating.set_focused(false);
                    self.sync_terminal_focus();
                }
            }
            FloatMsg::DragEnd => self.floating.drag_end(),
            FloatMsg::Hide => {
                self.floating.set_visible(false);
                self.sync_terminal_focus();
            }
            FloatMsg::Dock => self.dock_floating_panel(),
        }
        Task::none()
    }

    fn close_floating_session(&mut self, session: SessionId) {
        let Some((workspace, _)) = self.floating.tab() else {
            return;
        };
        let outcome = self
            .workspace_tabs
            .get_mut(&workspace)
            .and_then(|tabs| tabs.close_session(session));
        if let Some(outcome) = outcome {
            self.cleanup_sessions(&outcome.closed_sessions);
            self.persist_state();
        }
        self.prune_floating_panel();
        self.sync_terminal_focus();
    }

    /// Atalhos que valem para o painel flutuante quando ele tem o foco. `None` deixa o
    /// atalho seguir para a janela principal.
    pub(super) fn floating_shortcut(&mut self, shortcut: AppShortcut) -> Option<Task<Message>> {
        let session = self.floating_focused_session()?;
        match shortcut {
            AppShortcut::ClosePane => self.close_floating_session(session),
            AppShortcut::ToggleBlocksMode => {
                let next = self.session_display_mode(session).toggle();
                self.session_display_modes.insert(session, next);
                if let Some(term) = self.terminals.get_mut(&session) {
                    term.invalidate_cache();
                }
            }
            AppShortcut::SelectPrevBlock | AppShortcut::SelectNextBlock => {
                if let Some(term) = self.terminals.get_mut(&session) {
                    if shortcut == AppShortcut::SelectPrevBlock {
                        term.select_prev_block();
                    } else {
                        term.select_next_block();
                    }
                }
            }
            _ => return None,
        }
        Some(Task::none())
    }

    /// Cartão flutuante, posicionado sobre o layout. `None` quando não há painel visível.
    pub(super) fn view_floating_panel(&self) -> Option<Element<'_, Message>> {
        if !self.floating.is_visible() {
            return None;
        }
        let tab = self.floating_tab()?;
        let position = self.floating.position()?;
        let tokens = self.active_tokens;
        let focused = self.floating.is_focused();

        let title = self.tab_display_title(tab);
        let header_button = |icon: Icon, msg: FloatMsg| {
            button(
                container(icons::icon(icon, 12.0, tokens.text_muted))
                    .center_x(Length::Fixed(22.0))
                    .center_y(Length::Fixed(22.0)),
            )
            .width(Length::Fixed(22.0))
            .height(Length::Fixed(22.0))
            .padding(0)
            .style(theme::icon_ghost_button)
            .on_press(Message::Floating(msg))
        };
        let grab = mouse_area(
            container(
                row![
                    icons::icon(
                        Icon::Terminal,
                        12.0,
                        if focused {
                            tokens.accent
                        } else {
                            tokens.text_muted
                        }
                    ),
                    text(truncate_single_line(&title, 48))
                        .size(12)
                        .font(tokens.font_medium())
                        .color(if focused {
                            tokens.text_primary
                        } else {
                            tokens.text_secondary
                        })
                        .wrapping(Wrapping::None),
                ]
                .spacing(7)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .center_y(Length::Fill),
        )
        .on_press(Message::Floating(FloatMsg::DragStart))
        .interaction(iced::mouse::Interaction::Grab);

        let header = container(
            row![
                grab,
                header_button(Icon::WindowMinimize, FloatMsg::Hide),
                header_button(Icon::Sidebar, FloatMsg::Dock),
            ]
            .spacing(2)
            .align_y(Alignment::Center),
        )
        .padding([0, 6])
        .width(Length::Fill)
        .height(Length::Fixed(FLOAT_HEADER))
        .style(theme::pane_header_container(focused));

        let grid = self.view_pane_grid(
            tab,
            self.input_overlay_active() || !focused,
            |pane| Message::Floating(FloatMsg::FocusPane(pane)),
            |event| Message::Floating(FloatMsg::ResizePane(event)),
            |pane| Message::Floating(FloatMsg::ClosePane(pane)),
        )?;

        let card = container(column![header, grid])
            .width(Length::Fixed(FLOAT_SIZE.width))
            .height(Length::Fixed(FLOAT_SIZE.height))
            .clip(true)
            .style(theme::palette_card);

        Some(
            container(card)
                .padding(Padding {
                    top: position.y,
                    left: position.x,
                    right: 0.0,
                    bottom: 0.0,
                })
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
        )
    }

    /// Aviso no layout quando a aba selecionada está no painel flutuante.
    pub(super) fn view_floating_placeholder(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let (label, msg) = if self.floating.is_visible() {
            (tr("Esconder painel"), Message::Floating(FloatMsg::Hide))
        } else {
            (
                tr("Mostrar painel"),
                Message::ExecuteCommand(Command::ToggleFloatingPanel),
            )
        };
        let mut actions = row![button(text(label).size(12).font(tokens.font_regular()))
            .padding([5, 12])
            .style(theme::secondary_button)
            .on_press(msg)]
        .spacing(8);
        actions = actions.push(
            button(
                text(tr("Encaixar aqui"))
                    .size(12)
                    .font(tokens.font_medium()),
            )
            .padding([5, 12])
            .style(theme::primary_button)
            .on_press(Message::Floating(FloatMsg::Dock)),
        );
        container(
            column![
                icons::icon(Icon::WindowRestore, 22.0, tokens.text_muted),
                text(tr("Esta aba está no painel flutuante"))
                    .size(15)
                    .font(tokens.font_medium())
                    .color(tokens.text_primary),
                ui_text(tr("O terminal continua rodando no painel."), tokens)
                    .size(12)
                    .color(tokens.text_muted),
                actions,
            ]
            .spacing(8)
            .align_x(Alignment::Center),
        )
        .padding(20)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    const WINDOW: Size = Size::new(1280.0, 800.0);

    #[test]
    fn floats_in_the_bottom_right_and_follows_the_drag() {
        let mut panel = FloatingPanel::default();
        let tab = Uuid::new_v4();
        panel.float(Uuid::new_v4(), tab, WINDOW);
        assert!(panel.is_floating(tab) && panel.is_visible() && panel.is_focused());
        let start = panel.position().unwrap();
        assert_eq!(
            start,
            Point::new(1280.0 - 640.0 - 48.0, 800.0 - 400.0 - 64.0)
        );

        // Sem pressionar o cabeçalho, mover o cursor não arrasta.
        panel.drag_move(Point::new(10.0, 10.0), WINDOW);
        assert_eq!(panel.position(), Some(start));

        panel.drag_start();
        panel.drag_move(start + Vector::new(20.0, 10.0), WINDOW);
        assert_eq!(panel.position(), Some(start));
        panel.drag_move(start + Vector::new(-80.0, -40.0), WINDOW);
        assert_eq!(panel.position(), Some(start + Vector::new(-100.0, -50.0)));
        panel.drag_end();
        assert!(!panel.is_dragging());
    }

    #[test]
    fn drag_keeps_the_header_inside_the_window() {
        let mut panel = FloatingPanel::default();
        panel.float(Uuid::new_v4(), Uuid::new_v4(), WINDOW);
        panel.drag_start();
        panel.drag_move(Point::new(700.0, 400.0), WINDOW);
        panel.drag_move(Point::new(-500.0, -500.0), WINDOW);
        assert_eq!(
            panel.position(),
            Some(Point::new(FLOAT_MARGIN, FLOAT_MARGIN))
        );
        panel.drag_move(Point::new(5000.0, 5000.0), WINDOW);
        let p = panel.position().unwrap();
        assert_eq!(p.x, WINDOW.width - FLOAT_SIZE.width - FLOAT_MARGIN);
        assert_eq!(p.y, WINDOW.height - FLOAT_HEADER - FLOAT_MARGIN);
    }

    #[test]
    fn click_outside_the_card_is_detected_only_with_focus() {
        let mut panel = FloatingPanel::default();
        panel.float(Uuid::new_v4(), Uuid::new_v4(), WINDOW);
        let inside = panel.position().unwrap() + Vector::new(10.0, 10.0);
        panel.cursor = Some(inside);
        assert!(!panel.pressed_outside());
        panel.cursor = Some(Point::new(5.0, 5.0));
        assert!(panel.pressed_outside());
        panel.set_focused(false);
        assert!(!panel.pressed_outside());
    }

    #[test]
    fn hiding_drops_focus_and_showing_restores_it() {
        let mut panel = FloatingPanel::default();
        panel.float(Uuid::new_v4(), Uuid::new_v4(), WINDOW);
        panel.set_visible(false);
        assert!(!panel.is_visible() && !panel.is_focused());
        panel.set_focused(true);
        assert!(!panel.is_focused(), "escondido não recebe foco");
        panel.set_visible(true);
        assert!(panel.is_focused());
        panel.clear();
        assert!(panel.tab().is_none());
    }
}
