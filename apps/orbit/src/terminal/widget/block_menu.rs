//! Overflow menu of the block action bar: the `…` button opens it anchored under the bar.
//!
//! It is an iced overlay of the terminal widget, so it draws above other panes and is never
//! cut by the canvas. While it is open it is modal: the terminal below gets no mouse events.

use iced::advanced::text::Renderer as _;
use iced::advanced::{overlay, Overlay};
use iced::{Border, Shadow};

use super::*;

const MENU_WIDTH: f32 = 216.0;
const MENU_PADDING: f32 = 5.0;
const MENU_ROW_HEIGHT: f32 = 32.0;
const MENU_RADIUS: f32 = 12.0;
const MENU_ROW_RADIUS: f32 = 8.0;
const MENU_TEXT_SIZE: f32 = 13.0;
/// Gap between the bar and the menu.
const MENU_GAP: f32 = 4.0;
/// Smallest distance from the menu to the window edges.
const MENU_MARGIN: f32 = 6.0;

/// Open menu of a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct BlockMenu {
    pub(super) block: BlockId,
    /// Fixed when the menu opens: a command that finishes meanwhile must not move the rows
    /// under the mouse.
    actions: &'static [BlockAction],
    highlighted: Option<usize>,
}

impl BlockMenu {
    pub(super) fn new(block: BlockId, status: BlockStatus) -> Self {
        Self {
            block,
            actions: block_menu_actions(status),
            highlighted: None,
        }
    }

    /// Moves the highlight one row down or up, wrapping around.
    fn step(&mut self, down: bool) {
        let count = self.actions.len();
        self.highlighted = Some(match (self.highlighted, down) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(row), true) => (row + 1) % count,
            (Some(row), false) => (row + count - 1) % count,
        });
    }
}

/// Actions behind the `…` button: everything the bar does not show for `status`, then the
/// command palette with the block selected.
pub(super) fn block_menu_actions(status: BlockStatus) -> &'static [BlockAction] {
    use BlockAction::*;
    match status {
        BlockStatus::Failed(_) => &[
            CopyCommand,
            CopyOutput,
            CopyMarkdown,
            Filter,
            Bookmark,
            AllCommands,
        ],
        BlockStatus::Running | BlockStatus::Pending => {
            &[CopyCommand, CopyMarkdown, Filter, Bookmark, AllCommands]
        }
        BlockStatus::Succeeded => &[CopyMarkdown, Filter, Bookmark, AllCommands],
    }
}

/// Menu rectangle for a bar at `bar`, both in window coordinates: right-aligned below the bar,
/// above it when there is no room, and always inside the window when it fits.
fn menu_rect(bar: Rectangle, rows: usize, window: Size) -> Rectangle {
    let size = Size::new(
        MENU_WIDTH,
        rows as f32 * MENU_ROW_HEIGHT + MENU_PADDING * 2.0,
    );
    let below = bar.y + bar.height + MENU_GAP;
    let above = bar.y - MENU_GAP - size.height;
    let y = if below + size.height > window.height - MENU_MARGIN && above >= MENU_MARGIN {
        above
    } else {
        below
    };
    let inside = |at: f32, length: f32, limit: f32| {
        at.min(limit - MENU_MARGIN - length)
            .max(MENU_MARGIN.min(at.max(0.0)))
    };
    Rectangle::new(
        Point::new(
            inside(bar.x + bar.width - size.width, size.width, window.width),
            inside(y, size.height, window.height),
        ),
        size,
    )
}

fn row_rect(menu: Rectangle, row: usize) -> Rectangle {
    Rectangle {
        x: menu.x + MENU_PADDING,
        y: menu.y + MENU_PADDING + row as f32 * MENU_ROW_HEIGHT,
        width: menu.width - MENU_PADDING * 2.0,
        height: MENU_ROW_HEIGHT,
    }
}

fn row_at(menu: Rectangle, rows: usize, point: Point) -> Option<usize> {
    (0..rows).find(|row| row_rect(menu, *row).contains(point))
}

/// What the menu needs from the terminal widget to draw itself and report clicks.
pub(super) struct BlockMenuOverlay<'b, Message> {
    pub(super) menu: &'b mut Option<BlockMenu>,
    /// The action bar, in window coordinates.
    pub(super) bar: Rectangle,
    pub(super) bookmarked: bool,
    pub(super) appearance: TerminalAppearance,
    pub(super) session_id: SessionId,
    pub(super) on_event: fn(SessionId, TerminalEvent) -> Message,
}

impl<Message> BlockMenuOverlay<'_, Message> {
    fn close(&mut self, shell: &mut Shell<'_, Message>) {
        *self.menu = None;
        shell.publish((self.on_event)(
            self.session_id,
            TerminalEvent::HoverChanged,
        ));
    }

    fn choose(&mut self, row: usize, shell: &mut Shell<'_, Message>) {
        let Some((block, action)) = self
            .menu
            .as_ref()
            .and_then(|menu| Some((menu.block, *menu.actions.get(row)?)))
        else {
            return;
        };
        self.close(shell);
        shell.publish((self.on_event)(
            self.session_id,
            TerminalEvent::BlockAction(block, action),
        ));
    }
}

impl<Message> Overlay<Message, Theme, Renderer> for BlockMenuOverlay<'_, Message> {
    fn layout(&mut self, _renderer: &Renderer, bounds: Size) -> layout::Node {
        let rows = self.menu.as_ref().map_or(0, |menu| menu.actions.len());
        let rect = menu_rect(self.bar, rows, bounds);
        layout::Node::new(rect.size()).move_to(rect.position())
    }

    fn on_event(
        &mut self,
        event: Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
    ) -> event::Status {
        let bounds = layout.bounds();
        let Some(menu) = self.menu.as_mut() else {
            return event::Status::Ignored;
        };
        let under_mouse = cursor
            .position()
            .and_then(|at| row_at(bounds, menu.actions.len(), at));
        match event {
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                menu.highlighted = under_mouse;
                event::Status::Captured
            }
            Event::Mouse(mouse::Event::ButtonPressed(button)) => {
                match under_mouse {
                    Some(row) if button == mouse::Button::Left => self.choose(row, shell),
                    _ if cursor.is_over(bounds) => {}
                    _ => self.close(shell),
                }
                event::Status::Captured
            }
            Event::Mouse(mouse::Event::WheelScrolled { .. }) => {
                if !cursor.is_over(bounds) {
                    self.close(shell);
                }
                event::Status::Captured
            }
            Event::Window(window::Event::Unfocused) => {
                self.close(shell);
                event::Status::Ignored
            }
            Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) => {
                use keyboard::key::Named;
                match key {
                    keyboard::Key::Named(Named::ArrowDown) => menu.step(true),
                    keyboard::Key::Named(Named::ArrowUp) => menu.step(false),
                    keyboard::Key::Named(Named::Escape) => self.close(shell),
                    keyboard::Key::Named(Named::Enter) => {
                        if let Some(row) = menu.highlighted {
                            self.choose(row, shell);
                        } else {
                            self.close(shell);
                        }
                    }
                    keyboard::Key::Named(
                        Named::Shift | Named::Control | Named::Alt | Named::Super,
                    ) => return event::Status::Ignored,
                    // Dismiss on any other key without leaking the keystroke to the PTY.
                    _ => self.close(shell),
                }
                event::Status::Captured
            }
            // A release must still end a selection or a mouse report started before the menu.
            _ => event::Status::Ignored,
        }
    }

    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let rows = self.menu.as_ref().map_or(0, |menu| menu.actions.len());
        match cursor
            .position()
            .and_then(|at| row_at(layout.bounds(), rows, at))
        {
            Some(_) => mouse::Interaction::Pointer,
            None => mouse::Interaction::Idle,
        }
    }

    /// Modal: nothing below reacts to the mouse while the menu is open.
    fn is_over(&self, _layout: Layout<'_>, _renderer: &Renderer, _cursor: Point) -> bool {
        true
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
    ) {
        let Some(menu) = self.menu.as_ref() else {
            return;
        };
        let bounds = layout.bounds();
        let tokens = &self.appearance.tokens;
        renderer.fill_quad(
            renderer::Quad {
                bounds,
                border: Border {
                    color: over(tokens.raised, tokens.line2),
                    width: 1.0,
                    radius: MENU_RADIUS.into(),
                },
                shadow: Shadow {
                    color: tokens.shadow,
                    offset: Vector::new(0.0, 8.0),
                    blur_radius: 24.0,
                },
            },
            tokens.raised,
        );

        let font = renderer.default_font();
        let mut frame = Frame::new(renderer, bounds.size());
        let local = Rectangle::with_size(bounds.size());
        for (index, action) in menu.actions.iter().enumerate() {
            let row = row_rect(local, index);
            let highlighted = menu.highlighted == Some(index);
            if highlighted {
                frame.fill(
                    &Path::rounded_rectangle(row.position(), row.size(), MENU_ROW_RADIUS.into()),
                    over(tokens.raised, tokens.sel),
                );
            }
            let color = if highlighted {
                tokens.text_primary
            } else {
                tokens.text_secondary
            };
            let bookmarked = *action == BlockAction::Bookmark && self.bookmarked;
            let icon = Point::new(row.x + 9.0 + ACTION_ICON_SIZE / 2.0, row.center_y());
            if bookmarked {
                draw_star(&mut frame, icon, ACTION_ICON_SIZE, tokens.accent, true);
            } else {
                draw_action_icon(&mut frame, *action, icon, ACTION_ICON_SIZE, color);
            }
            frame.fill_text(CanvasText {
                content: action.label_for(bookmarked).to_string(),
                position: Point::new(row.x + 9.0 + ACTION_ICON_SIZE + 10.0, row.center_y()),
                color,
                size: Pixels(MENU_TEXT_SIZE),
                line_height: LineHeight::Absolute(Pixels(MENU_ROW_HEIGHT)),
                font,
                horizontal_alignment: alignment::Horizontal::Left,
                vertical_alignment: alignment::Vertical::Center,
                shaping: Shaping::Advanced,
            });
        }
        let geometry = frame.into_geometry();
        renderer.with_layer(bounds, |renderer| {
            renderer.with_translation(Vector::new(bounds.x, bounds.y), |renderer| {
                renderer.draw_geometry(geometry);
            });
        });
    }
}

impl<'b, Message: 'b> From<BlockMenuOverlay<'b, Message>>
    for overlay::Element<'b, Message, Theme, Renderer>
{
    fn from(menu: BlockMenuOverlay<'b, Message>) -> Self {
        overlay::Element::new(Box::new(menu))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Size = Size::new(840.0, 520.0);

    fn bar(x: f32, y: f32) -> Rectangle {
        Rectangle::new(Point::new(x, y), Size::new(116.0, 32.0))
    }

    #[test]
    fn bar_and_menu_together_offer_every_action_once() {
        use BlockAction::*;
        let always = [CopyCommand, CopyOutput, CopyMarkdown, Filter, Bookmark];
        for (status, extra) in [
            (
                BlockStatus::Failed(1),
                &[FixWithAgent, ExplainError, Rerun][..],
            ),
            (BlockStatus::Running, &[Stop][..]),
            (BlockStatus::Pending, &[Stop][..]),
            (BlockStatus::Succeeded, &[Rerun][..]),
        ] {
            let shown: Vec<_> = block_actions(status)
                .iter()
                .chain(block_menu_actions(status))
                .collect();
            for action in always.iter().chain(extra).chain(&[More, AllCommands]) {
                let times = shown.iter().filter(|other| **other == action).count();
                assert_eq!(times, 1, "{action:?} for {status:?}");
            }
            assert_eq!(shown.len(), always.len() + extra.len() + 2);
        }
    }

    #[test]
    fn menu_opens_below_the_bar_and_flips_up_near_the_bottom() {
        let top = bar(696.0, 100.0);
        let menu = menu_rect(top, 4, WINDOW);
        assert_eq!(menu.y, top.y + top.height + MENU_GAP);
        assert_eq!(menu.x + menu.width, top.x + top.width);

        let bottom = bar(696.0, 470.0);
        let menu = menu_rect(bottom, 6, WINDOW);
        assert_eq!(menu.y + menu.height, bottom.y - MENU_GAP);
    }

    #[test]
    fn menu_stays_inside_the_window() {
        for at in [(0.0, 0.0), (20.0, 250.0), (800.0, 500.0), (400.0, -10.0)] {
            let menu = menu_rect(bar(at.0, at.1), 6, WINDOW);
            assert!(menu.x >= 0.0 && menu.y >= 0.0, "{at:?}: {menu:?}");
            assert!(menu.x + menu.width <= WINDOW.width, "{at:?}: {menu:?}");
            assert!(menu.y + menu.height <= WINDOW.height, "{at:?}: {menu:?}");
        }
    }

    struct Harness {
        menu: Option<BlockMenu>,
        messages: Vec<TerminalEvent>,
    }

    impl Harness {
        fn new() -> Self {
            Self {
                menu: Some(BlockMenu::new(uuid::Uuid::new_v4(), BlockStatus::Succeeded)),
                messages: Vec::new(),
            }
        }

        /// Sends `event` with the mouse at `at`, relative to the menu's corner.
        fn send(&mut self, event: Event, at: Point) -> event::Status {
            let mut renderer = Renderer::Secondary(iced_tiny_skia::Renderer::new(
                iced::Font::DEFAULT,
                Pixels(14.0),
            ));
            let mut overlay = BlockMenuOverlay {
                menu: &mut self.menu,
                bar: bar(600.0, 100.0),
                bookmarked: false,
                appearance: TerminalAppearance::default(),
                session_id: uuid::Uuid::new_v4(),
                on_event: |_, event| event,
            };
            let node = overlay.layout(&renderer, WINDOW);
            let corner = node.bounds().position();
            let status = overlay.on_event(
                event,
                Layout::new(&node),
                mouse::Cursor::Available(Point::new(corner.x + at.x, corner.y + at.y)),
                &renderer,
                &mut iced::advanced::clipboard::Null,
                &mut Shell::new(&mut self.messages),
            );
            let _ = &mut renderer;
            status
        }

        fn chosen(&self) -> Option<BlockAction> {
            self.messages.iter().find_map(|message| match message {
                TerminalEvent::BlockAction(_, action) => Some(*action),
                _ => None,
            })
        }
    }

    fn click() -> Event {
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
    }

    fn press(key: keyboard::key::Named) -> Event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(key),
            modified_key: keyboard::Key::Named(key),
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
        })
    }

    #[test]
    fn click_on_a_row_runs_it_and_closes() {
        let mut harness = Harness::new();
        let second = Point::new(40.0, MENU_PADDING + MENU_ROW_HEIGHT * 1.5);
        assert_eq!(harness.send(click(), second), event::Status::Captured);
        assert_eq!(harness.chosen(), Some(BlockAction::Filter));
        assert!(harness.menu.is_none());
    }

    #[test]
    fn click_outside_only_closes() {
        let mut harness = Harness::new();
        let outside = Point::new(-50.0, 40.0);
        assert_eq!(harness.send(click(), outside), event::Status::Captured);
        assert_eq!(harness.chosen(), None);
        assert!(harness.menu.is_none());
    }

    #[test]
    fn keyboard_moves_chooses_and_closes() {
        use keyboard::key::Named;
        let away = Point::new(-50.0, 40.0);
        let mut harness = Harness::new();
        harness.send(press(Named::ArrowUp), away);
        harness.send(press(Named::ArrowDown), away);
        assert_eq!(harness.menu.and_then(|menu| menu.highlighted), Some(0));
        harness.send(press(Named::Enter), away);
        assert_eq!(harness.chosen(), Some(BlockAction::CopyMarkdown));

        let mut harness = Harness::new();
        assert_eq!(
            harness.send(press(Named::Escape), away),
            event::Status::Captured
        );
        assert!(harness.menu.is_none());
        assert_eq!(harness.chosen(), None);

        // Enter without a highlighted row closes the menu without leaking to the PTY.
        let mut harness = Harness::new();
        assert_eq!(
            harness.send(press(Named::Enter), away),
            event::Status::Captured
        );
        assert!(harness.menu.is_none());
        assert_eq!(harness.chosen(), None);

        // Other keys close the menu and are captured so they never leak to the PTY.
        let mut harness = Harness::new();
        assert_eq!(
            harness.send(press(Named::Tab), away),
            event::Status::Captured
        );
        assert!(harness.menu.is_none());
    }
}
