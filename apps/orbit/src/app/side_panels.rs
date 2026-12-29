//! Width of the side panels: the left sidebar, whatever it shows, and the panels on the right
//! (Context, the live agent flow and the Flow inspector).
//!
//! Each border can be dragged, and a double click brings the default width back. The width is
//! kept in `state.json`; a panel nobody resized keeps following its own default.

use std::time::Instant;

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{tree, Tree, Widget};
use iced::advanced::{renderer, Clipboard, Renderer as _, Shell};
use iced::event::{self, Event};
use iced::{mouse, window, Background, Border, Element, Length, Rectangle, Renderer, Size, Theme};
use orbit_core::SidePanelWidths;

use super::{ActivityItem, Message, OrbitApp, Task, ToolTabKind, ACTIVITY_BAR_WIDTH};
use crate::theme;
use crate::window_chrome::ClickTracker;

/// What the main pane keeps when a panel is widened or the window shrinks.
const MAIN_MIN: f32 = 360.0;
/// Hairline between two columns.
const DIVIDER: f32 = 1.0;
/// Reach of the drag handle over the panel and over its neighbor. The neighbor gets less because
/// the scrollbar of the terminal and of the editor touches the border.
const GRAB_PANEL: f32 = 5.0;
const GRAB_NEIGHBOR: f32 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidePanel {
    Left,
    AgentFlow,
    Context,
    FlowInspector,
}

impl SidePanel {
    /// Smallest and largest width a drag can reach.
    fn limits(self) -> (f32, f32) {
        match self {
            Self::Left => (200.0, 640.0),
            Self::AgentFlow => (300.0, 900.0),
            Self::Context => (240.0, 640.0),
            Self::FlowInspector => (260.0, 560.0),
        }
    }

    fn slot(self, widths: &mut SidePanelWidths) -> &mut Option<u16> {
        match self {
            Self::Left => &mut widths.left,
            Self::AgentFlow => &mut widths.agent_flow,
            Self::Context => &mut widths.context,
            Self::FlowInspector => &mut widths.flow_inspector,
        }
    }

    /// The width the person chose, within the limits even if `state.json` was edited by hand.
    pub(super) fn chosen(self, mut widths: SidePanelWidths) -> Option<f32> {
        let (min, max) = self.limits();
        self.slot(&mut widths).map(|w| f32::from(w).clamp(min, max))
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Msg {
    Resize(SidePanel, f32),
    Reset(SidePanel),
    Done,
}

/// Width on screen of each column beside the activity rail. A hidden panel has 0.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) struct SideLayout {
    pub left: f32,
    pub agent_flow: f32,
    pub context: f32,
    pub main: f32,
}

/// Fit the open panels, as `(wanted, default)`, in `content`. When there is no room, only what
/// exceeds the default is taken back, in proportion.
fn fit(content: f32, panels: [Option<(f32, f32)>; 3]) -> SideLayout {
    let open = || panels.iter().flatten();
    let dividers = open().count() as f32 * DIVIDER;
    let wanted: f32 = open().map(|(w, _)| w).sum();
    let slack: f32 = open().map(|(w, default)| (w - default).max(0.0)).sum();
    let over = (wanted + dividers + MAIN_MIN - content).clamp(0.0, slack);
    let ratio = if slack > 0.0 { over / slack } else { 0.0 };
    let [left, agent_flow, context] = panels.map(|p| {
        p.map_or(0.0, |(w, default)| {
            (w - (w - default).max(0.0) * ratio).round()
        })
    });
    SideLayout {
        left,
        agent_flow,
        context,
        main: (content - dividers - left - agent_flow - context).max(0.0),
    }
}

/// Width for a border dragged to `raw`, when the panel can take at most `room`. A panel can
/// always go back to its default, even in a window too small for it.
fn dragged(panel: SidePanel, raw: f32, room: f32, default: f32) -> u16 {
    let (min, max) = panel.limits();
    raw.clamp(min, room.max(default).clamp(min, max)).round() as u16
}

impl OrbitApp {
    fn default_width(&self, panel: SidePanel) -> f32 {
        match panel {
            SidePanel::Left => match self.active_activity {
                ActivityItem::Files => 244.0,
                ActivityItem::Git => 264.0,
                _ => 248.0,
            },
            SidePanel::AgentFlow => 420.0,
            SidePanel::Context => 320.0,
            SidePanel::FlowInspector => super::flow_panel::INSPECTOR_WIDTH,
        }
    }

    pub(super) fn side_layout(&self) -> SideLayout {
        let focus = self.focus_mode.is_on();
        let mut content = self.window_size.width - theme::dim::PANEL_MARGIN_RIGHT;
        if focus {
            // The rail is replaced by the same margin the canvas has on the right.
            content -= theme::dim::PANEL_MARGIN_RIGHT;
        } else {
            content -= ACTIVITY_BAR_WIDTH;
            if self.config.vertical_tabs {
                content -= super::vertical_tabs::VERTICAL_TABS_WIDTH + DIVIDER;
            }
        }
        let panel = |panel: SidePanel, open: bool| {
            open.then(|| {
                let default = self.default_width(panel);
                (panel.chosen(self.side_widths).unwrap_or(default), default)
            })
        };
        fit(
            content.max(0.0),
            [
                panel(SidePanel::Left, self.sidebar_shown()),
                panel(SidePanel::AgentFlow, self.agent_flow_shown()),
                panel(SidePanel::Context, self.inspector_visible && !focus),
            ],
        )
    }

    pub(super) fn handle_side_panel(&mut self, msg: Msg) -> Task<Message> {
        match msg {
            Msg::Resize(panel, raw) => {
                let on = self.side_layout();
                let room = match panel {
                    SidePanel::Left => on.left + on.main - MAIN_MIN,
                    SidePanel::AgentFlow => on.agent_flow + on.main - MAIN_MIN,
                    SidePanel::Context => on.context + on.main - MAIN_MIN,
                    SidePanel::FlowInspector => super::flow_panel::inspector_room(on.main),
                };
                let width = dragged(panel, raw, room, self.default_width(panel));
                *panel.slot(&mut self.side_widths) = Some(width);
            }
            Msg::Reset(panel) => {
                *panel.slot(&mut self.side_widths) = None;
                self.persist_state();
            }
            Msg::Done => self.persist_state(),
        }
        Task::none()
    }

    /// Drag handles over the borders of the open panels. Goes on top of the content panel.
    pub(super) fn view_side_edges(&self) -> Element<'_, Message> {
        let on = self.side_layout();
        let mut edges = Vec::new();
        if on.left > 0.0 {
            edges.push(Edge {
                panel: SidePanel::Left,
                offset: on.left,
                width: on.left,
            });
        }
        let mut right = 0.0;
        for (panel, width) in [
            (SidePanel::Context, on.context),
            (SidePanel::AgentFlow, on.agent_flow),
        ] {
            if width > 0.0 {
                right += width + DIVIDER;
                edges.push(Edge {
                    panel,
                    offset: right,
                    width,
                });
            }
        }
        if self.tool_tab_active(ToolTabKind::Orchestrator) {
            if let Some(width) = self.flow_inspector_width(on.main) {
                edges.push(Edge {
                    panel: SidePanel::FlowInspector,
                    offset: right + width + DIVIDER,
                    width,
                });
            }
        }
        Element::new(SideEdges { edges })
    }
}

/// Border of one open panel.
#[derive(Debug, Clone, Copy)]
struct Edge {
    panel: SidePanel,
    /// From the side of the window the panel is on to the left of the hairline.
    offset: f32,
    width: f32,
}

impl Edge {
    fn hairline(&self, bounds: Rectangle) -> f32 {
        match self.panel {
            SidePanel::Left => bounds.x + self.offset,
            _ => bounds.x + bounds.width - self.offset,
        }
    }

    fn grabs(&self, bounds: Rectangle, x: f32) -> bool {
        let line = self.hairline(bounds);
        let (before, after) = match self.panel {
            SidePanel::Left => (GRAB_PANEL, GRAB_NEIGHBOR),
            _ => (GRAB_NEIGHBOR, GRAB_PANEL),
        };
        (line - before..line + DIVIDER + after).contains(&x)
    }
}

struct SideEdges {
    edges: Vec<Edge>,
}

#[derive(Debug, Clone, Copy)]
struct Drag {
    panel: SidePanel,
    start_x: f32,
    start_width: f32,
}

#[derive(Debug, Default)]
struct State {
    drag: Option<Drag>,
    clicks: ClickTracker,
    /// The button went down on something else, like a text selection that crosses a border. The
    /// handles stay out of the way until the pointer moves again with the button up.
    button_down: bool,
    busy: bool,
}

impl SideEdges {
    fn hovered(&self, state: &State, bounds: Rectangle, cursor: mouse::Cursor) -> Option<Edge> {
        if state.busy {
            return None;
        }
        let at = cursor.position_over(bounds)?;
        self.edges.iter().find(|e| e.grabs(bounds, at.x)).copied()
    }
}

impl Widget<Message, Theme, Renderer> for SideEdges {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();
        let style = theme::pane_grid_style(theme);
        let (edge, line) = match state.drag {
            Some(drag) => (
                self.edges.iter().find(|e| e.panel == drag.panel).copied(),
                style.picked_split,
            ),
            None => (self.hovered(state, bounds, cursor), style.hovered_split),
        };
        if let Some(edge) = edge {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle {
                        x: edge.hairline(bounds) + (DIVIDER - line.width) / 2.0,
                        width: line.width,
                        ..bounds
                    },
                    border: Border::default(),
                    shadow: Default::default(),
                },
                Background::Color(line.color),
            );
        }
    }

    fn on_event(
        &mut self,
        tree: &mut Tree,
        event: Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _: &Rectangle,
    ) -> event::Status {
        let state = tree.state.downcast_mut::<State>();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let Some((edge, at)) = self
                    .hovered(state, layout.bounds(), cursor)
                    .zip(cursor.position())
                else {
                    state.button_down = true;
                    state.busy = true;
                    state.clicks = ClickTracker::default();
                    return event::Status::Ignored;
                };
                if state.clicks.register(Instant::now()) {
                    state.drag = None;
                    shell.publish(Message::SidePanel(Msg::Reset(edge.panel)));
                } else {
                    state.drag = Some(Drag {
                        panel: edge.panel,
                        start_x: at.x,
                        start_width: edge.width,
                    });
                }
                event::Status::Captured
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if let Some(drag) = state.drag {
                    let moved = position.x - drag.start_x;
                    if moved != 0.0 {
                        state.clicks = ClickTracker::default();
                    }
                    let width = match drag.panel {
                        SidePanel::Left => drag.start_width + moved,
                        _ => drag.start_width - moved,
                    };
                    shell.publish(Message::SidePanel(Msg::Resize(drag.panel, width)));
                    return event::Status::Captured;
                }
                state.busy = state.button_down;
                event::Status::Ignored
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Window(window::Event::Unfocused) => {
                state.button_down = false;
                if state.drag.take().is_some() {
                    shell.publish(Message::SidePanel(Msg::Done));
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
        _: &Rectangle,
        _: &Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<State>();
        if state.drag.is_some() || self.hovered(state, layout.bounds(), cursor).is_some() {
            mouse::Interaction::ResizingHorizontally
        } else {
            mouse::Interaction::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panels_nobody_resized_keep_their_default_in_any_window() {
        for content in [1870.0, 980.0, 700.0] {
            let on = fit(content, [Some((248.0, 248.0)), None, Some((320.0, 320.0))]);
            assert_eq!((on.left, on.agent_flow, on.context), (248.0, 0.0, 320.0));
            assert_eq!(on.main, content - 570.0);
        }
        assert_eq!(fit(1230.0, [None, None, None]).main, 1230.0);
    }

    #[test]
    fn widened_panels_give_room_back_when_the_window_shrinks() {
        let panels = [Some((600.0, 248.0)), None, Some((500.0, 320.0))];
        let wide = fit(1870.0, panels);
        assert_eq!((wide.left, wide.context), (600.0, 500.0));
        let medium = fit(1300.0, panels);
        assert!((248.0..600.0).contains(&medium.left));
        assert!((320.0..500.0).contains(&medium.context));
        assert!(medium.main >= MAIN_MIN - 1.0, "{medium:?}");
        let small = fit(800.0, panels);
        assert_eq!((small.left, small.context), (248.0, 320.0));
    }

    #[test]
    fn a_panel_narrower_than_its_default_stays_as_chosen() {
        assert_eq!(fit(700.0, [Some((200.0, 248.0)), None, None]).left, 200.0);
    }

    #[test]
    fn dragging_respects_the_limits_and_the_main_pane() {
        assert_eq!(dragged(SidePanel::Left, 20.0, 900.0, 248.0), 200);
        assert_eq!(dragged(SidePanel::Left, 333.4, 900.0, 248.0), 333);
        assert_eq!(dragged(SidePanel::Left, 2000.0, 900.0, 248.0), 640);
        assert_eq!(dragged(SidePanel::Left, 2000.0, 400.0, 248.0), 400);
        // No room at all: it can still go back to the default.
        assert_eq!(dragged(SidePanel::Left, 2000.0, -50.0, 248.0), 248);
    }

    #[test]
    fn widths_edited_by_hand_stay_within_the_limits() {
        let widths = SidePanelWidths {
            left: Some(9),
            context: Some(60_000),
            ..SidePanelWidths::default()
        };
        assert_eq!(SidePanel::Left.chosen(widths), Some(200.0));
        assert_eq!(SidePanel::Context.chosen(widths), Some(640.0));
        assert_eq!(SidePanel::AgentFlow.chosen(widths), None);
    }

    #[test]
    fn handles_sit_on_the_border_and_mostly_over_the_panel() {
        let bounds = Rectangle {
            x: 44.0,
            y: 0.0,
            width: 1000.0,
            height: 600.0,
        };
        let left = Edge {
            panel: SidePanel::Left,
            offset: 248.0,
            width: 248.0,
        };
        assert_eq!(left.hairline(bounds), 292.0);
        assert!(left.grabs(bounds, 287.0) && left.grabs(bounds, 294.0));
        assert!(!left.grabs(bounds, 286.0) && !left.grabs(bounds, 296.0));
        let right = Edge {
            panel: SidePanel::Context,
            offset: 321.0,
            width: 320.0,
        };
        assert_eq!(right.hairline(bounds), 723.0);
        assert!(right.grabs(bounds, 721.0) && right.grabs(bounds, 728.0));
        assert!(!right.grabs(bounds, 720.0) && !right.grabs(bounds, 730.0));
    }
}
