//! Custom window chrome for the undecorated Orbit window (minimal layout v2, section 4.1).
//!
//! - Resize edges: thin `mouse_area`s around the window. On Windows the press is handed to the
//!   OS (`WM_NCLBUTTONDOWN` with the matching hit-test code, same as winit's
//!   `drag_resize_window`), so native snapping and cursor feedback keep working. Elsewhere a
//!   manual resize session tracks the cursor and issues `move_to` + `resize`.
//! - Double click detection for the title bar (toggle maximize).
//! - [`PanelFrame`]: masks the four outer corners of the rounded content panel with the chrome
//!   color (children that paint edge-to-edge, like the terminal canvas, would otherwise square
//!   them off) and draws the 1px light-mode ring on top of the content.

use std::time::{Duration, Instant};

use iced::mouse;
use iced::widget::canvas::{self, fill, Fill, Frame, Geometry, Path, Stroke};
use iced::widget::{column, mouse_area, row, Canvas, Space};
use iced::window::raw_window_handle::WindowHandle;
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};

/// Thickness of the invisible resize band along each window edge.
pub const RESIZE_BORDER: f32 = 5.0;
/// Length of the diagonal hot zone at each corner.
pub const RESIZE_CORNER: f32 = 12.0;
/// Smallest window size (kept in sync with `window::Settings::min_size`).
pub const MIN_WINDOW_SIZE: Size = Size::new(840.0, 520.0);
/// Maximum delay between two title-bar presses to count as a double click.
pub const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(400);

/// Window edge or corner grabbed for resizing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeEdge {
    North,
    South,
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

impl ResizeEdge {
    pub fn interaction(self) -> mouse::Interaction {
        match self {
            Self::North | Self::South => mouse::Interaction::ResizingVertically,
            Self::East | Self::West => mouse::Interaction::ResizingHorizontally,
            Self::NorthEast | Self::SouthWest => mouse::Interaction::ResizingDiagonallyUp,
            Self::NorthWest | Self::SouthEast => mouse::Interaction::ResizingDiagonallyDown,
        }
    }

    fn west(self) -> bool {
        matches!(self, Self::West | Self::NorthWest | Self::SouthWest)
    }

    fn east(self) -> bool {
        matches!(self, Self::East | Self::NorthEast | Self::SouthEast)
    }

    fn north(self) -> bool {
        matches!(self, Self::North | Self::NorthEast | Self::NorthWest)
    }

    fn south(self) -> bool {
        matches!(self, Self::South | Self::SouthEast | Self::SouthWest)
    }
}

/// Invisible resize handles laid over the whole window. Only the edge strips capture input;
/// the center is empty space, so everything underneath keeps receiving events.
pub fn resize_overlay<'a, Message: Clone + 'a>(
    on_press: impl Fn(ResizeEdge) -> Message,
) -> Element<'a, Message> {
    let handle = |edge: ResizeEdge, width: Length, height: Length| -> Element<'a, Message> {
        mouse_area(Space::new(width, height))
            .on_press(on_press(edge))
            .interaction(edge.interaction())
            .into()
    };
    let b = Length::Fixed(RESIZE_BORDER);
    let c = Length::Fixed(RESIZE_CORNER);

    let top = row![
        handle(ResizeEdge::NorthWest, c, b),
        handle(ResizeEdge::North, Length::Fill, b),
        handle(ResizeEdge::NorthEast, c, b),
    ];
    let middle = row![
        handle(ResizeEdge::West, b, Length::Fill),
        Space::new(Length::Fill, Length::Fill),
        handle(ResizeEdge::East, b, Length::Fill),
    ]
    .height(Length::Fill);
    let bottom = row![
        handle(ResizeEdge::SouthWest, c, b),
        handle(ResizeEdge::South, Length::Fill, b),
        handle(ResizeEdge::SouthEast, c, b),
    ];

    column![top, middle, bottom]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// Detects double clicks from a stream of press instants.
#[derive(Debug, Default, Clone, Copy)]
pub struct ClickTracker {
    last: Option<Instant>,
}

impl ClickTracker {
    /// Register a press. Returns `true` when it completes a double click (the tracker then
    /// resets, so a third quick press starts a new sequence).
    pub fn register(&mut self, now: Instant) -> bool {
        match self.last {
            Some(prev) if now.saturating_duration_since(prev) <= DOUBLE_CLICK_WINDOW => {
                self.last = None;
                true
            }
            _ => {
                self.last = Some(now);
                false
            }
        }
    }
}

/// Manual (non-native) resize in progress, in logical screen coordinates.
///
/// The rectangle is computed from the absolute cursor position (not from accumulated deltas),
/// so dropped or coalesced motion events never make the window lag behind the pointer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResizeSession {
    pub edge: ResizeEdge,
    pub start_pos: Point,
    pub start_size: Size,
    /// Last window position we commanded, used to turn window-local cursor coordinates into
    /// screen coordinates while the window itself moves (west/north edges).
    pub current_pos: Point,
}

/// Distance between the pointer and the window edge while grabbing a resize strip.
const GRIP: f32 = RESIZE_BORDER * 0.5;

impl ResizeSession {
    pub fn new(edge: ResizeEdge, pos: Point, size: Size) -> Self {
        Self {
            edge,
            start_pos: pos,
            start_size: size,
            current_pos: pos,
        }
    }

    /// Feed a window-local cursor position and get the new window rectangle.
    pub fn update(&mut self, local_cursor: Point, min: Size) -> Option<(Point, Size)> {
        let screen_x = self.current_pos.x + local_cursor.x;
        let screen_y = self.current_pos.y + local_cursor.y;
        let right = self.start_pos.x + self.start_size.width;
        let bottom = self.start_pos.y + self.start_size.height;
        // Express the pointer as a delta of the grabbed edge from its original location.
        let dx = if self.edge.west() {
            screen_x - GRIP - self.start_pos.x
        } else if self.edge.east() {
            screen_x + GRIP - right
        } else {
            0.0
        };
        let dy = if self.edge.north() {
            screen_y - GRIP - self.start_pos.y
        } else if self.edge.south() {
            screen_y + GRIP - bottom
        } else {
            0.0
        };
        let (pos, size) = resize_rect(self.edge, self.start_pos, self.start_size, dx, dy, min);
        self.current_pos = pos;
        Some((pos, size))
    }
}

/// Starts a window move only once the pointer actually moves after a title-bar press.
///
/// Requesting the OS move on the press itself races with the release on X11 (the window
/// manager may start the move after the button is already up and then swallow the next click,
/// e.g. the one after a double click), so the press is armed and promoted on the first motion.
#[derive(Debug, Default, Clone, Copy)]
pub struct DragArm {
    armed: bool,
}

impl DragArm {
    pub fn arm(&mut self) {
        self.armed = true;
    }

    pub fn disarm(&mut self) {
        self.armed = false;
    }

    pub fn is_armed(&self) -> bool {
        self.armed
    }

    /// Pointer moved: returns `true` exactly once per armed press.
    pub fn take_on_motion(&mut self) -> bool {
        std::mem::take(&mut self.armed)
    }
}

/// Window rectangle after dragging `edge` by `(dx, dy)`, keeping the opposite edges fixed and
/// never shrinking below `min`.
pub fn resize_rect(
    edge: ResizeEdge,
    pos: Point,
    size: Size,
    dx: f32,
    dy: f32,
    min: Size,
) -> (Point, Size) {
    let mut x = pos.x;
    let mut y = pos.y;
    let mut w = size.width;
    let mut h = size.height;

    if edge.east() {
        w = (size.width + dx).max(min.width);
    }
    if edge.west() {
        w = (size.width - dx).max(min.width);
        x = pos.x + size.width - w;
    }
    if edge.south() {
        h = (size.height + dy).max(min.height);
    }
    if edge.north() {
        h = (size.height - dy).max(min.height);
        y = pos.y + size.height - h;
    }

    (Point::new(x, y), Size::new(w, h))
}

/// Hand an edge press to Windows so the OS runs its native resize loop (with snapping).
///
/// Returns `false` when the native path is unavailable, so the caller falls back to a manual
/// [`ResizeSession`].
#[cfg(windows)]
pub fn begin_native_resize(handle: WindowHandle<'_>, edge: ResizeEdge) -> bool {
    use iced::window::raw_window_handle::RawWindowHandle;
    use windows_sys::Win32::Foundation::{HWND, POINT};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, PostMessageW, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTLEFT, HTRIGHT, HTTOP,
        HTTOPLEFT, HTTOPRIGHT, WM_NCLBUTTONDOWN,
    };

    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return false;
    };
    let hwnd = win32.hwnd.get() as HWND;
    let hit = match edge {
        ResizeEdge::North => HTTOP,
        ResizeEdge::South => HTBOTTOM,
        ResizeEdge::East => HTRIGHT,
        ResizeEdge::West => HTLEFT,
        ResizeEdge::NorthEast => HTTOPRIGHT,
        ResizeEdge::NorthWest => HTTOPLEFT,
        ResizeEdge::SouthEast => HTBOTTOMRIGHT,
        ResizeEdge::SouthWest => HTBOTTOMLEFT,
    };
    // SAFETY: plain Win32 calls on the window owned by this (event loop) thread.
    unsafe {
        let mut point = POINT { x: 0, y: 0 };
        GetCursorPos(&mut point);
        let lparam = (((point.y as u16 as u32) << 16) | (point.x as u16 as u32)) as isize;
        ReleaseCapture();
        PostMessageW(hwnd, WM_NCLBUTTONDOWN, hit as usize, lparam) != 0
    }
}

/// Non-Windows platforms resize through a manual [`ResizeSession`].
#[cfg(not(windows))]
pub fn begin_native_resize(_handle: WindowHandle<'_>, _edge: ResizeEdge) -> bool {
    false
}

/// Alpha do DWM para a opacidade pedida: `None` quando a janela deve voltar a ser opaca
/// (sem o estilo de janela em camadas, que tem custo de composicao).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn layered_window_alpha(opacity: f32) -> Option<u8> {
    if !opacity.is_finite() || opacity >= 1.0 {
        return None;
    }
    Some((opacity.max(0.0) * 255.0).round() as u8)
}

/// Opacidade da janela inteira no Windows. O wgpu do Iced 0.13 so cria superficie opaca
/// ali, entao em vez do canal alfa por pixel (Linux e macOS) a janela vira uma janela em
/// camadas (`WS_EX_LAYERED`) e o DWM aplica a mesma opacidade a tudo, texto incluso.
/// Vale na hora, sem recriar a janela. Devolve `false` se a janela nao for Win32.
#[cfg(windows)]
pub fn set_window_alpha(handle: WindowHandle<'_>, opacity: f32) -> bool {
    use iced::window::raw_window_handle::RawWindowHandle;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
        GWL_EXSTYLE, LWA_ALPHA, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SWP_NOZORDER, WS_EX_LAYERED,
    };

    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return false;
    };
    let hwnd = win32.hwnd.get() as HWND;
    let layered = WS_EX_LAYERED as isize;
    // SAFETY: chamadas Win32 simples na janela criada por esta thread (o loop de eventos).
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let ok = match layered_window_alpha(opacity) {
            Some(alpha) => {
                if style & layered == 0 {
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | layered);
                }
                SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA) != 0
            }
            None => {
                if style & layered != 0 {
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style & !layered);
                }
                true
            }
        };
        // O DWM so recompõe a janela com o novo estilo depois de um aviso de moldura.
        SetWindowPos(
            hwnd,
            0 as HWND,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        ok
    }
}

/// Fora do Windows a opacidade usa o canal alfa da superficie (`window::Settings::transparent`).
#[cfg(not(windows))]
pub fn set_window_alpha(_handle: WindowHandle<'_>, _opacity: f32) -> bool {
    false
}

/// Canvas overlay that rounds the content panel's outer corners and draws its ring.
#[derive(Debug, Clone, Copy)]
pub struct PanelFrame {
    pub chrome: Color,
    pub ring: Option<Color>,
    pub radius: f32,
}

impl PanelFrame {
    pub fn view<'a, Message: 'a>(self) -> Element<'a, Message> {
        Canvas::new(self)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

impl<Message> canvas::Program<Message> for PanelFrame {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let size = bounds.size();
        let r = self.radius.min(size.width * 0.5).min(size.height * 0.5);
        if r > 0.0 && self.chrome.a > 0.0 {
            let corners = Path::new(|b| {
                b.rectangle(Point::ORIGIN, size);
                b.rounded_rectangle(Point::ORIGIN, size, r.into());
            });
            frame.fill(
                &corners,
                Fill {
                    style: canvas::Style::Solid(self.chrome),
                    rule: fill::Rule::EvenOdd,
                },
            );
        }
        if let Some(ring) = self.ring {
            let ring_path = Path::rounded_rectangle(
                Point::new(0.5, 0.5),
                Size::new((size.width - 1.0).max(0.0), (size.height - 1.0).max(0.0)),
                (r - 0.5).max(0.0).into(),
            );
            frame.stroke(
                &ring_path,
                Stroke::default().with_color(ring).with_width(1.0),
            );
        }
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Size = MIN_WINDOW_SIZE;

    #[test]
    fn layered_alpha_drops_the_layer_when_opaque() {
        assert_eq!(layered_window_alpha(1.0), None);
        assert_eq!(layered_window_alpha(1.5), None);
        assert_eq!(layered_window_alpha(f32::NAN), None);
        assert_eq!(layered_window_alpha(0.8), Some(204));
        assert_eq!(layered_window_alpha(0.5), Some(128));
        assert_eq!(layered_window_alpha(-1.0), Some(0));
    }

    #[test]
    fn east_and_south_grow_without_moving() {
        let (pos, size) = resize_rect(
            ResizeEdge::SouthEast,
            Point::new(100.0, 50.0),
            Size::new(1000.0, 700.0),
            40.0,
            -20.0,
            MIN,
        );
        assert_eq!(pos, Point::new(100.0, 50.0));
        assert_eq!(size, Size::new(1040.0, 680.0));
    }

    #[test]
    fn west_and_north_keep_opposite_edge_fixed() {
        let (pos, size) = resize_rect(
            ResizeEdge::NorthWest,
            Point::new(100.0, 50.0),
            Size::new(1000.0, 700.0),
            -30.0,
            25.0,
            MIN,
        );
        assert_eq!(pos, Point::new(70.0, 75.0));
        assert_eq!(size, Size::new(1030.0, 675.0));
        assert_eq!(pos.x + size.width, 1100.0);
        assert_eq!(pos.y + size.height, 750.0);
    }

    #[test]
    fn resize_clamps_to_min_size_and_pins_far_edge() {
        let (pos, size) = resize_rect(
            ResizeEdge::West,
            Point::new(0.0, 0.0),
            Size::new(900.0, 600.0),
            500.0,
            0.0,
            MIN,
        );
        assert_eq!(size.width, MIN.width);
        assert_eq!(pos.x + size.width, 900.0);

        let (_, size) = resize_rect(
            ResizeEdge::North,
            Point::new(0.0, 0.0),
            Size::new(900.0, 600.0),
            0.0,
            400.0,
            MIN,
        );
        assert_eq!(size.height, MIN.height);
    }

    #[test]
    fn session_follows_absolute_cursor_while_window_moves() {
        let mut session = ResizeSession::new(
            ResizeEdge::West,
            Point::new(200.0, 100.0),
            Size::new(1000.0, 700.0),
        );
        // Pointer at local x = GRIP => edge stays where it was.
        let (pos, size) = session.update(Point::new(GRIP, 300.0), MIN).unwrap();
        assert_eq!(pos, Point::new(200.0, 100.0));
        assert_eq!(size.width, 1000.0);
        // Drag 50px left: local coordinates are still relative to the original origin.
        let (pos, size) = session.update(Point::new(GRIP - 50.0, 300.0), MIN).unwrap();
        assert_eq!(pos, Point::new(150.0, 100.0));
        assert_eq!(size.width, 1050.0);
        // The window moved to x=150, so the same screen point is now local x=GRIP.
        let (pos, size) = session.update(Point::new(GRIP, 300.0), MIN).unwrap();
        assert_eq!(pos.x, 150.0);
        assert_eq!(size.width, 1050.0);
    }

    #[test]
    fn session_south_east_ignores_dropped_events() {
        let mut session = ResizeSession::new(
            ResizeEdge::SouthEast,
            Point::new(100.0, 100.0),
            Size::new(1100.0, 700.0),
        );
        // Only the final event arrives: the size still matches the pointer exactly.
        let (pos, size) = session
            .update(Point::new(1200.0 - GRIP, 750.0 - GRIP), MIN)
            .unwrap();
        assert_eq!(pos, Point::new(100.0, 100.0));
        assert_eq!(size, Size::new(1200.0, 750.0));
    }

    #[test]
    fn drag_arm_promotes_once_on_motion() {
        let mut arm = DragArm::default();
        assert!(!arm.take_on_motion());
        arm.arm();
        assert!(arm.is_armed());
        assert!(arm.take_on_motion());
        assert!(!arm.take_on_motion());
        arm.arm();
        arm.disarm();
        assert!(!arm.take_on_motion());
    }

    #[test]
    fn click_tracker_detects_double_click_within_window() {
        let mut tracker = ClickTracker::default();
        let t0 = Instant::now();
        assert!(!tracker.register(t0));
        assert!(tracker.register(t0 + Duration::from_millis(250)));
        // Sequence resets after a double click.
        assert!(!tracker.register(t0 + Duration::from_millis(300)));
        // Too slow: not a double click.
        assert!(!tracker.register(t0 + Duration::from_millis(1200)));
    }

    #[test]
    fn edges_map_to_resize_cursors() {
        assert_eq!(
            ResizeEdge::East.interaction(),
            mouse::Interaction::ResizingHorizontally
        );
        assert_eq!(
            ResizeEdge::South.interaction(),
            mouse::Interaction::ResizingVertically
        );
        assert_eq!(
            ResizeEdge::NorthEast.interaction(),
            mouse::Interaction::ResizingDiagonallyUp
        );
        assert_eq!(
            ResizeEdge::SouthEast.interaction(),
            mouse::Interaction::ResizingDiagonallyDown
        );
    }
}
