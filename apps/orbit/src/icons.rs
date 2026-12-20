use std::f32::consts::FRAC_PI_2;
use std::sync::OnceLock;

use iced::widget::canvas::{self, path, Canvas, Frame, Geometry, LineCap, LineJoin, Path, Stroke};
use iced::{Color, Element, Length, Point, Radians, Rectangle, Renderer, Size, Theme, Vector};

/// Vector icon catalog rendered natively via Iced canvas (zero emojis, zero external deps).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Terminal,
    Agent,
    Folder,
    Plus,
    Minus,
    Close,
    Command,
    Settings,
    ChevronLeft,
    ChevronRight,
    Copy,
    Refresh,
    Interrupt,
    Clear,
    Blocks,
    Alert,
    File,
    Save,
    Search,
    ChevronUp,
    ChevronDown,
    FolderOpen,
    FileCode,
    FileMarkdown,
    FileConfig,
    FilePlus,
    FolderPlus,
    Edit,
    Trash,
    Sidebar,
    Link,
    ExternalLink,
    Globe,
    Import,
    Export,
    Image,
    FolderTree,
    FileText,
    GitFork,
    GitBranch,
    WindowMinimize,
    WindowMaximize,
    WindowRestore,
    Smartphone,
    Zap,
    Container,
    AgentClaude,
    AgentCodex,
    AgentGemini,
    AgentAgy,
    Bell,
    Mic,
    GitCommit,
    GitMerge,
    Fetch,
    Pull,
    Push,
    Stash,
    Tag,
    Check,
    /// Diff unificado: linhas empilhadas.
    Rows,
    /// Diff lado a lado: duas colunas.
    Columns,
    Star,
    /// Historico: relogio com seta.
    History,
    GitPullRequest,
    /// Submodulo: caixa.
    Package,
    /// Projeto de um Orbit Server (remoto).
    Cloud,
}

/// Mark used for a known agent CLI in tabs and pane headers (generic shapes, not logos).
pub fn agent_icon(kind: orbit_core::AgentKind) -> Icon {
    match kind {
        orbit_core::AgentKind::Claude => Icon::AgentClaude,
        orbit_core::AgentKind::Codex => Icon::AgentCodex,
        orbit_core::AgentKind::Gemini => Icon::AgentGemini,
        orbit_core::AgentKind::Agy => Icon::AgentAgy,
    }
}

#[cfg(test)]
pub const ALL_ICONS: &[Icon] = &[
    Icon::Terminal,
    Icon::Agent,
    Icon::Folder,
    Icon::Plus,
    Icon::Minus,
    Icon::Close,
    Icon::Command,
    Icon::Settings,
    Icon::ChevronLeft,
    Icon::ChevronRight,
    Icon::Copy,
    Icon::Refresh,
    Icon::Interrupt,
    Icon::Clear,
    Icon::Blocks,
    Icon::Alert,
    Icon::File,
    Icon::Save,
    Icon::Search,
    Icon::ChevronUp,
    Icon::ChevronDown,
    Icon::FolderOpen,
    Icon::FileCode,
    Icon::FileMarkdown,
    Icon::FileConfig,
    Icon::FilePlus,
    Icon::FolderPlus,
    Icon::Edit,
    Icon::Trash,
    Icon::Sidebar,
    Icon::Link,
    Icon::ExternalLink,
    Icon::Globe,
    Icon::Import,
    Icon::Export,
    Icon::Image,
    Icon::FolderTree,
    Icon::FileText,
    Icon::GitFork,
    Icon::GitBranch,
    Icon::WindowMinimize,
    Icon::WindowMaximize,
    Icon::WindowRestore,
    Icon::Smartphone,
    Icon::Bell,
    Icon::Mic,
    Icon::Zap,
    Icon::Container,
    Icon::AgentClaude,
    Icon::AgentCodex,
    Icon::AgentGemini,
    Icon::AgentAgy,
    Icon::GitCommit,
    Icon::GitMerge,
    Icon::Fetch,
    Icon::Pull,
    Icon::Push,
    Icon::Stash,
    Icon::Tag,
    Icon::Check,
    Icon::Rows,
    Icon::Columns,
    Icon::Star,
    Icon::History,
    Icon::GitPullRequest,
    Icon::Package,
    Icon::Cloud,
];

/// Render a crisp monochrome vector icon sized on a 16x16 design grid.
pub fn icon<'a, Message: 'a>(kind: Icon, size: f32, color: Color) -> Element<'a, Message> {
    Canvas::new(IconCanvas { kind, color })
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .into()
}

/// Render the two-tone Orbit vector mark (tilted orbital ring, luminous core, satellite).
///
/// Kept for brand hero surfaces (about/splash); the welcome screen uses the thinner [`brand_ring`].
#[allow(dead_code)]
pub fn orbit_mark<'a, Message: 'a>(
    size: f32,
    ring_color: Color,
    core_color: Color,
    satellite_color: Color,
) -> Element<'a, Message> {
    Canvas::new(OrbitMarkCanvas {
        ring_color,
        core_color,
        satellite_color,
    })
    .width(Length::Fixed(size))
    .height(Length::Fixed(size))
    .into()
}

/// The Orbit brand logo (planet ring, chevron and orbital ring), traced from the
/// approved artwork as a single path and filled with the theme color.
///
/// The path lives in `assets/icons/orbit-logo.path` (viewBox `0 0 100 100`) and the
/// same geometry is exported as `assets/icons/orbit-logo.svg` (`currentColor`).
pub fn orbit_logo<'a, Message: 'a>(size: f32, color: Color) -> Element<'a, Message> {
    Canvas::new(OrbitLogoCanvas { color })
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .into()
}

/// One path command of the logo, in the 0..100 viewBox.
#[derive(Debug, Clone, Copy, PartialEq)]
enum LogoCommand {
    Move(f32, f32),
    Line(f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    Close,
}

const ORBIT_LOGO_PATH: &str = include_str!("../../../assets/icons/orbit-logo.path");

/// Parsed logo commands, computed once for the lifetime of the process.
fn logo_commands() -> &'static [LogoCommand] {
    static COMMANDS: OnceLock<Vec<LogoCommand>> = OnceLock::new();
    COMMANDS.get_or_init(|| parse_logo_path(ORBIT_LOGO_PATH))
}

/// Parses the subset of SVG path syntax emitted by potrace (`M`, `m`, `L`, `l`, `C`, `c`, `Z`).
fn parse_logo_path(data: &str) -> Vec<LogoCommand> {
    let mut commands = Vec::new();
    let mut tokens = PathTokens::new(data);
    let mut cursor = (0.0_f32, 0.0_f32);
    let mut start = cursor;
    while let Some(token) = tokens.next_token() {
        let (command, relative) = match token {
            PathToken::Command('M') => ('M', false),
            PathToken::Command('m') => ('M', true),
            PathToken::Command('L') => ('L', false),
            PathToken::Command('l') => ('L', true),
            PathToken::Command('C') => ('C', false),
            PathToken::Command('c') => ('C', true),
            PathToken::Command('Z') | PathToken::Command('z') => {
                commands.push(LogoCommand::Close);
                cursor = start;
                continue;
            }
            PathToken::Number(_) | PathToken::Command(_) => continue,
        };
        let mut first = true;
        while let Some(values) = tokens.next_values(if command == 'C' { 6 } else { 2 }) {
            let offset = if relative { cursor } else { (0.0, 0.0) };
            if command == 'C' {
                let value = LogoCommand::Cubic(
                    values[0] + offset.0,
                    values[1] + offset.1,
                    values[2] + offset.0,
                    values[3] + offset.1,
                    values[4] + offset.0,
                    values[5] + offset.1,
                );
                cursor = (values[4] + offset.0, values[5] + offset.1);
                commands.push(value);
            } else {
                let point = (values[0] + offset.0, values[1] + offset.1);
                cursor = point;
                commands.push(if command == 'M' && first {
                    start = point;
                    LogoCommand::Move(point.0, point.1)
                } else {
                    LogoCommand::Line(point.0, point.1)
                });
            }
            first = false;
        }
    }
    commands
}

enum PathToken {
    Command(char),
    Number(f32),
}

struct PathTokens<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    /// Token read ahead while probing for the next number.
    pending: Option<PathToken>,
}

impl<'a> PathTokens<'a> {
    fn new(data: &'a str) -> Self {
        Self {
            chars: data.chars().peekable(),
            pending: None,
        }
    }

    fn next_token(&mut self) -> Option<PathToken> {
        if let Some(token) = self.pending.take() {
            return Some(token);
        }
        loop {
            match self.chars.peek() {
                Some(c) if c.is_whitespace() || *c == ',' => {
                    self.chars.next();
                }
                Some(c) if c.is_ascii_alphabetic() => {
                    return self.chars.next().map(PathToken::Command);
                }
                Some(_) => {
                    let mut number = String::new();
                    while let Some(c) = self.chars.peek() {
                        if c.is_ascii_digit() || matches!(c, '.' | '-' | '+') {
                            number.push(*c);
                            self.chars.next();
                        } else {
                            break;
                        }
                    }
                    return number.parse().ok().map(PathToken::Number);
                }
                None => return None,
            }
        }
    }

    /// Reads up to `count` consecutive numbers, stopping (and preserving) the next command.
    fn next_values(&mut self, count: usize) -> Option<[f32; 6]> {
        let mut values = [0.0_f32; 6];
        for slot in values.iter_mut().take(count) {
            match self.next_token() {
                Some(PathToken::Number(value)) => *slot = value,
                Some(token) => {
                    self.pending = Some(token);
                    return None;
                }
                None => return None,
            }
        }
        Some(values)
    }
}

struct OrbitLogoCanvas {
    color: Color,
}

impl<Message> canvas::Program<Message> for OrbitLogoCanvas {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let side = bounds.width.min(bounds.height);
        let scale = side / 100.0;
        let ox = (bounds.width - side) * 0.5;
        let oy = (bounds.height - side) * 0.5;
        let map = |x: f32, y: f32| Point::new(ox + x * scale, oy + y * scale);

        let path = Path::new(|builder| {
            for command in logo_commands() {
                match *command {
                    LogoCommand::Move(x, y) => builder.move_to(map(x, y)),
                    LogoCommand::Line(x, y) => builder.line_to(map(x, y)),
                    LogoCommand::Cubic(x1, y1, x2, y2, x, y) => {
                        builder.bezier_curve_to(map(x1, y1), map(x2, y2), map(x, y));
                    }
                    LogoCommand::Close => builder.close(),
                }
            }
        });
        frame.fill(&path, self.color);
        vec![frame.into_geometry()]
    }
}

struct IconCanvas {
    kind: Icon,
    color: Color,
}

impl<Message> canvas::Program<Message> for IconCanvas {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let side = bounds.width.min(bounds.height);
        let ox = (bounds.width - side) * 0.5;
        let oy = (bounds.height - side) * 0.5;
        let scale = side / 16.0;
        let stroke_w = (1.5 * scale).clamp(1.15, 2.2);

        let stroke = Stroke::default()
            .with_color(self.color)
            .with_width(stroke_w)
            .with_line_cap(LineCap::Round)
            .with_line_join(LineJoin::Round);

        let p = |x: f32, y: f32| Point::new(ox + x * scale, oy + y * scale);
        let sz = |w: f32, h: f32| Size::new(w * scale, h * scale);

        match self.kind {
            Icon::Terminal => {
                // Rounded prompt frame + chevron `>` + cursor bar `_`
                let frame_path =
                    Path::rounded_rectangle(p(1.5, 2.5), sz(13.0, 11.0), (2.2 * scale).into());
                frame.stroke(&frame_path, stroke);

                let chevron = Path::new(|b| {
                    b.move_to(p(4.4, 6.2));
                    b.line_to(p(6.9, 8.2));
                    b.line_to(p(4.4, 10.2));
                    b.move_to(p(8.4, 10.2));
                    b.line_to(p(11.6, 10.2));
                });
                frame.stroke(&chevron, stroke);
            }
            Icon::Agent => {
                // Clean 4-point geometric spark + orbital dot
                let spark = Path::new(|b| {
                    b.move_to(p(7.5, 2.0));
                    b.quadratic_curve_to(p(7.5, 7.5), p(13.0, 7.5));
                    b.quadratic_curve_to(p(7.5, 7.5), p(7.5, 13.0));
                    b.quadratic_curve_to(p(7.5, 7.5), p(2.0, 7.5));
                    b.quadratic_curve_to(p(7.5, 7.5), p(7.5, 2.0));
                    b.close();
                });
                frame.stroke(&spark, stroke);
                frame.fill(&Path::circle(p(12.8, 12.6), 1.35 * scale), self.color);
            }
            Icon::Folder => {
                let folder = Path::new(|b| {
                    b.move_to(p(2.0, 4.4));
                    b.line_to(p(6.1, 4.4));
                    b.line_to(p(7.5, 6.0));
                    b.line_to(p(13.8, 6.0));
                    b.line_to(p(13.8, 12.6));
                    b.line_to(p(2.0, 12.6));
                    b.close();
                });
                frame.stroke(&folder, stroke);
            }
            Icon::Plus => {
                let plus = Path::new(|b| {
                    b.move_to(p(8.0, 3.2));
                    b.line_to(p(8.0, 12.8));
                    b.move_to(p(3.2, 8.0));
                    b.line_to(p(12.8, 8.0));
                });
                frame.stroke(&plus, stroke);
            }
            Icon::Minus => {
                let minus = Path::new(|b| {
                    b.move_to(p(3.2, 8.0));
                    b.line_to(p(12.8, 8.0));
                });
                frame.stroke(&minus, stroke);
            }
            Icon::Close => {
                let x_path = Path::new(|b| {
                    b.move_to(p(4.2, 4.2));
                    b.line_to(p(11.8, 11.8));
                    b.move_to(p(11.8, 4.2));
                    b.line_to(p(4.2, 11.8));
                });
                frame.stroke(&x_path, stroke);
            }
            Icon::Command => {
                // Crisp search / command palette lens
                frame.stroke(&Path::circle(p(7.1, 7.1), 4.3 * scale), stroke);
                let handle = Path::new(|b| {
                    b.move_to(p(10.3, 10.3));
                    b.line_to(p(13.6, 13.6));
                });
                frame.stroke(&handle, stroke);
            }
            Icon::Settings => {
                // Minimalist 3-row sliders (cleaner and sharper than gear teeth at 13-15px)
                let lines = Path::new(|b| {
                    b.move_to(p(2.4, 4.2));
                    b.line_to(p(13.6, 4.2));
                    b.move_to(p(2.4, 8.0));
                    b.line_to(p(13.6, 8.0));
                    b.move_to(p(2.4, 11.8));
                    b.line_to(p(13.6, 11.8));
                });
                frame.stroke(&lines, stroke);
                frame.fill(&Path::circle(p(5.6, 4.2), 1.65 * scale), self.color);
                frame.fill(&Path::circle(p(10.6, 8.0), 1.65 * scale), self.color);
                frame.fill(&Path::circle(p(6.8, 11.8), 1.65 * scale), self.color);
            }
            Icon::ChevronLeft => {
                let ch = Path::new(|b| {
                    b.move_to(p(10.0, 3.6));
                    b.line_to(p(5.6, 8.0));
                    b.line_to(p(10.0, 12.4));
                });
                frame.stroke(&ch, stroke);
            }
            Icon::ChevronRight => {
                let ch = Path::new(|b| {
                    b.move_to(p(6.0, 3.6));
                    b.line_to(p(10.4, 8.0));
                    b.line_to(p(6.0, 12.4));
                });
                frame.stroke(&ch, stroke);
            }
            Icon::Copy => {
                let front =
                    Path::rounded_rectangle(p(5.5, 5.5), sz(8.0, 8.5), (1.6 * scale).into());
                frame.stroke(&front, stroke);
                let back = Path::new(|b| {
                    b.move_to(p(3.8, 10.5));
                    b.line_to(p(3.0, 10.5));
                    b.line_to(p(3.0, 2.5));
                    b.line_to(p(10.5, 2.5));
                    b.line_to(p(10.5, 3.8));
                });
                frame.stroke(&back, stroke);
            }
            Icon::Refresh => {
                let arc = Path::new(|b| {
                    b.arc(path::Arc {
                        center: p(8.0, 8.0),
                        radius: 4.8 * scale,
                        start_angle: Radians(-FRAC_PI_2 + 0.45),
                        end_angle: Radians(std::f32::consts::TAU - FRAC_PI_2 - 0.15),
                    });
                });
                frame.stroke(&arc, stroke);
                let head = Path::new(|b| {
                    b.move_to(p(9.9, 2.4));
                    b.line_to(p(12.3, 4.4));
                    b.line_to(p(9.5, 5.5));
                });
                frame.stroke(&head, stroke);
            }
            Icon::Interrupt => {
                // Stop square inside ring
                frame.stroke(&Path::circle(p(8.0, 8.0), 5.6 * scale), stroke);
                let stop = Path::rounded_rectangle(p(5.8, 5.8), sz(4.4, 4.4), (0.8 * scale).into());
                frame.fill(&stop, self.color);
            }
            Icon::Clear => {
                // Three staggered erase lines
                let lines = Path::new(|b| {
                    b.move_to(p(3.0, 4.4));
                    b.line_to(p(13.0, 4.4));
                    b.move_to(p(4.6, 8.0));
                    b.line_to(p(13.0, 8.0));
                    b.move_to(p(6.4, 11.6));
                    b.line_to(p(13.0, 11.6));
                });
                frame.stroke(&lines, stroke);
            }
            Icon::Blocks => {
                let top = Path::rounded_rectangle(p(2.4, 2.4), sz(11.2, 4.4), (1.3 * scale).into());
                let bot = Path::rounded_rectangle(p(2.4, 9.2), sz(11.2, 4.4), (1.3 * scale).into());
                frame.stroke(&top, stroke);
                frame.stroke(&bot, stroke);
            }
            Icon::Mic => {
                let capsule =
                    Path::rounded_rectangle(p(6.0, 2.0), sz(4.0, 7.4), (2.0 * scale).into());
                frame.stroke(&capsule, stroke);
                let cradle = Path::new(|b| {
                    b.move_to(p(3.8, 7.6));
                    b.quadratic_curve_to(p(3.8, 11.8), p(8.0, 11.8));
                    b.quadratic_curve_to(p(12.2, 11.8), p(12.2, 7.6));
                    b.move_to(p(8.0, 11.8));
                    b.line_to(p(8.0, 14.0));
                    b.move_to(p(5.8, 14.0));
                    b.line_to(p(10.2, 14.0));
                });
                frame.stroke(&cradle, stroke);
            }
            Icon::Bell => {
                let body = Path::new(|b| {
                    b.move_to(p(3.2, 11.6));
                    b.line_to(p(4.6, 10.0));
                    b.line_to(p(4.6, 7.0));
                    b.quadratic_curve_to(p(4.6, 3.4), p(8.0, 3.4));
                    b.quadratic_curve_to(p(11.4, 3.4), p(11.4, 7.0));
                    b.line_to(p(11.4, 10.0));
                    b.line_to(p(12.8, 11.6));
                    b.close();
                    b.move_to(p(8.0, 2.0));
                    b.line_to(p(8.0, 3.4));
                });
                frame.stroke(&body, stroke);
                let clapper = Path::new(|b| {
                    b.move_to(p(6.6, 13.4));
                    b.quadratic_curve_to(p(8.0, 14.8), p(9.4, 13.4));
                });
                frame.stroke(&clapper, stroke);
            }
            Icon::Alert => {
                let tri = Path::new(|b| {
                    b.move_to(p(8.0, 2.4));
                    b.line_to(p(13.8, 13.0));
                    b.line_to(p(2.2, 13.0));
                    b.close();
                });
                frame.stroke(&tri, stroke);
                let stem = Path::new(|b| {
                    b.move_to(p(8.0, 6.2));
                    b.line_to(p(8.0, 9.2));
                });
                frame.stroke(&stem, stroke);
                frame.fill(&Path::circle(p(8.0, 11.2), 0.9 * scale), self.color);
            }
            Icon::File => {
                // Clean document outline with folded corner and two text lines
                let doc = Path::new(|b| {
                    b.move_to(p(3.4, 2.0));
                    b.line_to(p(9.6, 2.0));
                    b.line_to(p(12.8, 5.2));
                    b.line_to(p(12.8, 14.0));
                    b.line_to(p(3.4, 14.0));
                    b.close();
                    b.move_to(p(9.4, 2.0));
                    b.line_to(p(9.4, 5.4));
                    b.line_to(p(12.8, 5.4));
                });
                frame.stroke(&doc, stroke);
                let lines = Path::new(|b| {
                    b.move_to(p(5.4, 8.4));
                    b.line_to(p(10.6, 8.4));
                    b.move_to(p(5.4, 11.2));
                    b.line_to(p(9.2, 11.2));
                });
                frame.stroke(&lines, stroke);
            }
            Icon::Save => {
                // Minimalist floppy/diskette glyph
                let body = Path::new(|b| {
                    b.move_to(p(2.6, 2.4));
                    b.line_to(p(11.0, 2.4));
                    b.line_to(p(13.4, 4.8));
                    b.line_to(p(13.4, 13.6));
                    b.line_to(p(2.6, 13.6));
                    b.close();
                });
                frame.stroke(&body, stroke);
                let inner = Path::new(|b| {
                    b.move_to(p(5.0, 2.4));
                    b.line_to(p(5.0, 6.0));
                    b.line_to(p(10.4, 6.0));
                    b.line_to(p(10.4, 2.4));
                    b.move_to(p(4.8, 13.6));
                    b.line_to(p(4.8, 9.2));
                    b.line_to(p(11.2, 9.2));
                    b.line_to(p(11.2, 13.6));
                });
                frame.stroke(&inner, stroke);
            }
            Icon::Search => {
                frame.stroke(&Path::circle(p(7.1, 7.1), 4.3 * scale), stroke);
                let handle = Path::new(|b| {
                    b.move_to(p(10.3, 10.3));
                    b.line_to(p(13.6, 13.6));
                });
                frame.stroke(&handle, stroke);
            }
            Icon::ChevronUp => {
                let ch = Path::new(|b| {
                    b.move_to(p(3.6, 10.0));
                    b.line_to(p(8.0, 5.6));
                    b.line_to(p(12.4, 10.0));
                });
                frame.stroke(&ch, stroke);
            }
            Icon::ChevronDown => {
                let ch = Path::new(|b| {
                    b.move_to(p(3.6, 6.0));
                    b.line_to(p(8.0, 10.4));
                    b.line_to(p(12.4, 6.0));
                });
                frame.stroke(&ch, stroke);
            }
            Icon::FolderOpen => {
                let back = Path::new(|b| {
                    b.move_to(p(2.0, 12.6));
                    b.line_to(p(2.0, 4.4));
                    b.line_to(p(6.1, 4.4));
                    b.line_to(p(7.5, 6.0));
                    b.line_to(p(13.0, 6.0));
                    b.line_to(p(13.0, 7.6));
                });
                frame.stroke(&back, stroke);
                let front = Path::new(|b| {
                    b.move_to(p(2.0, 12.6));
                    b.line_to(p(3.8, 7.8));
                    b.line_to(p(14.4, 7.8));
                    b.line_to(p(12.6, 12.6));
                    b.close();
                });
                frame.stroke(&front, stroke);
            }
            Icon::FileCode => {
                let doc = Path::new(|b| {
                    b.move_to(p(3.4, 2.0));
                    b.line_to(p(9.6, 2.0));
                    b.line_to(p(12.8, 5.2));
                    b.line_to(p(12.8, 14.0));
                    b.line_to(p(3.4, 14.0));
                    b.close();
                });
                frame.stroke(&doc, stroke);
                let code = Path::new(|b| {
                    b.move_to(p(6.6, 7.6));
                    b.line_to(p(4.9, 9.5));
                    b.line_to(p(6.6, 11.4));
                    b.move_to(p(9.4, 7.6));
                    b.line_to(p(11.1, 9.5));
                    b.line_to(p(9.4, 11.4));
                });
                frame.stroke(&code, stroke);
            }
            Icon::FileMarkdown => {
                let doc = Path::new(|b| {
                    b.move_to(p(3.4, 2.0));
                    b.line_to(p(9.6, 2.0));
                    b.line_to(p(12.8, 5.2));
                    b.line_to(p(12.8, 14.0));
                    b.line_to(p(3.4, 14.0));
                    b.close();
                });
                frame.stroke(&doc, stroke);
                let m = Path::new(|b| {
                    b.move_to(p(5.2, 11.6));
                    b.line_to(p(5.2, 7.6));
                    b.line_to(p(8.0, 10.2));
                    b.line_to(p(10.8, 7.6));
                    b.line_to(p(10.8, 11.6));
                });
                frame.stroke(&m, stroke);
            }
            Icon::FileConfig => {
                let doc = Path::new(|b| {
                    b.move_to(p(3.4, 2.0));
                    b.line_to(p(9.6, 2.0));
                    b.line_to(p(12.8, 5.2));
                    b.line_to(p(12.8, 14.0));
                    b.line_to(p(3.4, 14.0));
                    b.close();
                });
                frame.stroke(&doc, stroke);
                frame.stroke(&Path::circle(p(8.1, 9.6), 2.0 * scale), stroke);
            }
            Icon::FilePlus => {
                let doc = Path::new(|b| {
                    b.move_to(p(3.4, 2.0));
                    b.line_to(p(9.4, 2.0));
                    b.line_to(p(12.6, 5.2));
                    b.line_to(p(12.6, 14.0));
                    b.line_to(p(3.4, 14.0));
                    b.close();
                });
                frame.stroke(&doc, stroke);
                let plus = Path::new(|b| {
                    b.move_to(p(8.0, 7.4));
                    b.line_to(p(8.0, 11.8));
                    b.move_to(p(5.8, 9.6));
                    b.line_to(p(10.2, 9.6));
                });
                frame.stroke(&plus, stroke);
            }
            Icon::FolderPlus => {
                let folder = Path::new(|b| {
                    b.move_to(p(2.0, 4.4));
                    b.line_to(p(6.1, 4.4));
                    b.line_to(p(7.5, 6.0));
                    b.line_to(p(13.8, 6.0));
                    b.line_to(p(13.8, 12.6));
                    b.line_to(p(2.0, 12.6));
                    b.close();
                });
                frame.stroke(&folder, stroke);
                let plus = Path::new(|b| {
                    b.move_to(p(8.0, 7.7));
                    b.line_to(p(8.0, 11.1));
                    b.move_to(p(6.3, 9.4));
                    b.line_to(p(9.7, 9.4));
                });
                frame.stroke(&plus, stroke);
            }
            Icon::Edit => {
                let pen = Path::new(|b| {
                    b.move_to(p(3.0, 13.0));
                    b.line_to(p(4.0, 9.8));
                    b.line_to(p(10.8, 3.0));
                    b.line_to(p(13.0, 5.2));
                    b.line_to(p(6.2, 12.0));
                    b.close();
                });
                frame.stroke(&pen, stroke);
            }
            Icon::Trash => {
                let lid = Path::new(|b| {
                    b.move_to(p(2.8, 4.4));
                    b.line_to(p(13.2, 4.4));
                    b.move_to(p(6.0, 4.4));
                    b.line_to(p(6.0, 2.8));
                    b.line_to(p(10.0, 2.8));
                    b.line_to(p(10.0, 4.4));
                });
                frame.stroke(&lid, stroke);
                let bin = Path::new(|b| {
                    b.move_to(p(4.2, 4.4));
                    b.line_to(p(4.8, 13.2));
                    b.line_to(p(11.2, 13.2));
                    b.line_to(p(11.8, 4.4));
                    b.move_to(p(6.8, 7.0));
                    b.line_to(p(6.8, 10.8));
                    b.move_to(p(9.2, 7.0));
                    b.line_to(p(9.2, 10.8));
                });
                frame.stroke(&bin, stroke);
            }
            Icon::Sidebar => {
                let frame_path =
                    Path::rounded_rectangle(p(2.0, 2.6), sz(12.0, 10.8), (2.0 * scale).into());
                frame.stroke(&frame_path, stroke);
                let divider = Path::new(|b| {
                    b.move_to(p(6.0, 2.6));
                    b.line_to(p(6.0, 13.4));
                });
                frame.stroke(&divider, stroke);
            }
            Icon::Link => {
                let left = Path::new(|b| {
                    b.move_to(p(6.8, 10.2));
                    b.line_to(p(4.8, 12.2));
                    b.line_to(p(3.2, 10.6));
                    b.line_to(p(5.2, 8.6));
                });
                let right = Path::new(|b| {
                    b.move_to(p(9.2, 5.8));
                    b.line_to(p(11.2, 3.8));
                    b.line_to(p(12.8, 5.4));
                    b.line_to(p(10.8, 7.4));
                });
                let bridge = Path::new(|b| {
                    b.move_to(p(6.2, 9.8));
                    b.line_to(p(9.8, 6.2));
                });
                frame.stroke(&left, stroke);
                frame.stroke(&right, stroke);
                frame.stroke(&bridge, stroke);
            }
            Icon::ExternalLink => {
                let box_path = Path::new(|b| {
                    b.move_to(p(9.0, 3.0));
                    b.line_to(p(3.0, 3.0));
                    b.line_to(p(3.0, 13.0));
                    b.line_to(p(13.0, 13.0));
                    b.line_to(p(13.0, 7.0));
                });
                let arrow = Path::new(|b| {
                    b.move_to(p(7.5, 8.5));
                    b.line_to(p(13.0, 3.0));
                    b.move_to(p(9.5, 3.0));
                    b.line_to(p(13.0, 3.0));
                    b.line_to(p(13.0, 6.5));
                });
                frame.stroke(&box_path, stroke);
                frame.stroke(&arrow, stroke);
            }
            Icon::Globe => {
                let circle = Path::circle(p(8.0, 8.0), 5.6 * scale);
                let meridian = Path::new(|b| {
                    b.ellipse(path::arc::Elliptical {
                        center: p(8.0, 8.0),
                        radii: Vector::new(2.5 * scale, 5.6 * scale),
                        rotation: Radians(0.0),
                        start_angle: Radians(0.0),
                        end_angle: Radians(std::f32::consts::TAU),
                    });
                });
                let equator = Path::new(|b| {
                    b.move_to(p(2.6, 8.0));
                    b.line_to(p(13.4, 8.0));
                });
                frame.stroke(&circle, stroke);
                frame.stroke(&meridian, stroke);
                frame.stroke(&equator, stroke);
            }
            Icon::Import => {
                // Arrow pointing down into tray
                let tray = Path::new(|b| {
                    b.move_to(p(2.5, 10.2));
                    b.line_to(p(2.5, 13.0));
                    b.line_to(p(13.5, 13.0));
                    b.line_to(p(13.5, 10.2));
                });
                let arrow = Path::new(|b| {
                    b.move_to(p(8.0, 2.5));
                    b.line_to(p(8.0, 9.8));
                    b.move_to(p(5.2, 7.2));
                    b.line_to(p(8.0, 10.0));
                    b.line_to(p(10.8, 7.2));
                });
                frame.stroke(&tray, stroke);
                frame.stroke(&arrow, stroke);
            }
            Icon::Export => {
                // Arrow pointing up out of tray
                let tray = Path::new(|b| {
                    b.move_to(p(2.5, 10.2));
                    b.line_to(p(2.5, 13.0));
                    b.line_to(p(13.5, 13.0));
                    b.line_to(p(13.5, 10.2));
                });
                let arrow = Path::new(|b| {
                    b.move_to(p(8.0, 9.8));
                    b.line_to(p(8.0, 2.5));
                    b.move_to(p(5.2, 5.2));
                    b.line_to(p(8.0, 2.4));
                    b.line_to(p(10.8, 5.2));
                });
                frame.stroke(&tray, stroke);
                frame.stroke(&arrow, stroke);
            }
            Icon::Image => {
                // Minimalist rounded photo frame + mountain ridge + sun dot
                let frame_path =
                    Path::rounded_rectangle(p(2.0, 2.5), sz(12.0, 11.0), (2.0 * scale).into());
                frame.stroke(&frame_path, stroke);

                let mountain = Path::new(|b| {
                    b.move_to(p(2.5, 11.8));
                    b.line_to(p(6.2, 8.0));
                    b.line_to(p(9.0, 10.6));
                    b.line_to(p(11.1, 8.7));
                    b.line_to(p(13.6, 11.8));
                });
                frame.stroke(&mountain, stroke);
                frame.fill(&Path::circle(p(10.6, 5.6), 1.15 * scale), self.color);
            }
            Icon::FolderTree => {
                // Lucide-style folder-tree: vertical trunk + two child folder nodes
                let trunk = Path::new(|b| {
                    b.move_to(p(2.4, 2.2));
                    b.line_to(p(2.4, 11.8));
                    b.move_to(p(2.4, 5.2));
                    b.line_to(p(6.2, 5.2));
                    b.move_to(p(2.4, 11.8));
                    b.line_to(p(6.2, 11.8));
                });
                frame.stroke(&trunk, stroke);

                let top_folder =
                    Path::rounded_rectangle(p(6.5, 2.4), sz(7.2, 4.6), (1.2 * scale).into());
                let bottom_folder =
                    Path::rounded_rectangle(p(6.5, 9.2), sz(7.2, 4.6), (1.2 * scale).into());
                frame.stroke(&top_folder, stroke);
                frame.stroke(&bottom_folder, stroke);
            }
            Icon::FileText => {
                // Lucide-style file-text: page outline with folded corner and text lines
                let page = Path::new(|b| {
                    b.move_to(p(3.2, 2.0));
                    b.line_to(p(9.6, 2.0));
                    b.line_to(p(12.8, 5.2));
                    b.line_to(p(12.8, 14.0));
                    b.line_to(p(3.2, 14.0));
                    b.close();
                    b.move_to(p(9.6, 2.0));
                    b.line_to(p(9.6, 5.2));
                    b.line_to(p(12.8, 5.2));
                });
                frame.stroke(&page, stroke);

                let lines = Path::new(|b| {
                    b.move_to(p(5.4, 8.2));
                    b.line_to(p(10.6, 8.2));
                    b.move_to(p(5.4, 11.0));
                    b.line_to(p(10.6, 11.0));
                });
                frame.stroke(&lines, stroke);
            }
            Icon::GitFork => {
                // Lucide-style git-fork: two top nodes merging into one bottom node
                let r = 1.75 * scale;
                frame.stroke(&Path::circle(p(4.4, 3.8), r), stroke);
                frame.stroke(&Path::circle(p(11.6, 3.8), r), stroke);
                frame.stroke(&Path::circle(p(8.0, 12.2), r), stroke);

                let stems = Path::new(|b| {
                    b.move_to(p(4.4, 5.6));
                    b.quadratic_curve_to(p(4.4, 8.4), p(8.0, 8.4));
                    b.move_to(p(11.6, 5.6));
                    b.quadratic_curve_to(p(11.6, 8.4), p(8.0, 8.4));
                    b.move_to(p(8.0, 8.4));
                    b.line_to(p(8.0, 10.4));
                });
                frame.stroke(&stems, stroke);
            }
            Icon::GitBranch => {
                // Lucide-style git-branch: left trunk + curved branch to upper-right node
                let r = 1.75 * scale;
                frame.stroke(&Path::circle(p(4.4, 3.6), r), stroke);
                frame.stroke(&Path::circle(p(4.4, 12.4), r), stroke);
                frame.stroke(&Path::circle(p(11.8, 5.0), r), stroke);

                let lines = Path::new(|b| {
                    b.move_to(p(4.4, 5.4));
                    b.line_to(p(4.4, 10.6));
                    b.move_to(p(11.8, 6.8));
                    b.quadratic_curve_to(p(11.8, 11.0), p(6.2, 11.8));
                });
                frame.stroke(&lines, stroke);
            }
            Icon::GitCommit => {
                // Lucide `git-commit-horizontal`
                frame.stroke(&Path::circle(p(8.0, 8.0), 2.8 * scale), stroke);
                let line = Path::new(|b| {
                    b.move_to(p(1.5, 8.0));
                    b.line_to(p(5.2, 8.0));
                    b.move_to(p(10.8, 8.0));
                    b.line_to(p(14.5, 8.0));
                });
                frame.stroke(&line, stroke);
            }
            Icon::GitMerge => {
                // Lucide `git-merge`
                let r = 1.75 * scale;
                frame.stroke(&Path::circle(p(4.4, 3.6), r), stroke);
                frame.stroke(&Path::circle(p(11.8, 11.6), r), stroke);
                let lines = Path::new(|b| {
                    b.move_to(p(4.4, 5.4));
                    b.line_to(p(4.4, 14.2));
                    b.move_to(p(4.4, 5.6));
                    b.quadratic_curve_to(p(4.6, 11.4), p(10.0, 11.6));
                });
                frame.stroke(&lines, stroke);
            }
            Icon::Fetch => {
                // Nuvem com seta para baixo
                let cloud = Path::new(|b| {
                    b.move_to(p(4.6, 11.0));
                    b.bezier_curve_to(p(1.4, 11.0), p(1.2, 6.8), p(4.4, 6.6));
                    b.bezier_curve_to(p(4.9, 3.0), p(10.4, 2.4), p(11.4, 5.8));
                    b.bezier_curve_to(p(14.8, 5.8), p(15.4, 10.8), p(11.6, 11.0));
                });
                let arrow = Path::new(|b| {
                    b.move_to(p(8.0, 7.4));
                    b.line_to(p(8.0, 14.2));
                    b.move_to(p(5.9, 12.2));
                    b.line_to(p(8.0, 14.3));
                    b.line_to(p(10.1, 12.2));
                });
                frame.stroke(&cloud, stroke);
                frame.stroke(&arrow, stroke);
            }
            Icon::Pull => {
                // Seta para baixo sobre uma barra
                let arrow = Path::new(|b| {
                    b.move_to(p(8.0, 1.8));
                    b.line_to(p(8.0, 10.6));
                    b.move_to(p(4.4, 7.2));
                    b.line_to(p(8.0, 10.8));
                    b.line_to(p(11.6, 7.2));
                    b.move_to(p(3.0, 14.0));
                    b.line_to(p(13.0, 14.0));
                });
                frame.stroke(&arrow, stroke);
            }
            Icon::Push => {
                // Seta para cima saindo de uma barra
                let arrow = Path::new(|b| {
                    b.move_to(p(8.0, 12.0));
                    b.line_to(p(8.0, 2.2));
                    b.move_to(p(4.4, 5.6));
                    b.line_to(p(8.0, 2.0));
                    b.line_to(p(11.6, 5.6));
                    b.move_to(p(3.0, 14.0));
                    b.line_to(p(13.0, 14.0));
                });
                frame.stroke(&arrow, stroke);
            }
            Icon::Stash => {
                // Lucide `archive`
                let lid = Path::rounded_rectangle(p(1.8, 2.6), sz(12.4, 3.4), (1.0 * scale).into());
                let body = Path::new(|b| {
                    b.move_to(p(2.8, 6.0));
                    b.line_to(p(2.8, 12.6));
                    b.quadratic_curve_to(p(2.8, 13.6), p(3.8, 13.6));
                    b.line_to(p(12.2, 13.6));
                    b.quadratic_curve_to(p(13.2, 13.6), p(13.2, 12.6));
                    b.line_to(p(13.2, 6.0));
                    b.move_to(p(6.4, 8.8));
                    b.line_to(p(9.6, 8.8));
                });
                frame.stroke(&lid, stroke);
                frame.stroke(&body, stroke);
            }
            Icon::Tag => {
                // Lucide `tag`
                let tag = Path::new(|b| {
                    b.move_to(p(2.0, 2.6));
                    b.line_to(p(2.0, 7.6));
                    b.line_to(p(8.6, 14.2));
                    b.line_to(p(14.2, 8.6));
                    b.line_to(p(7.6, 2.0));
                    b.line_to(p(2.6, 2.0));
                    b.close();
                });
                frame.stroke(&tag, stroke);
                frame.fill(&Path::circle(p(5.2, 5.2), 1.05 * scale), self.color);
            }
            Icon::Check => {
                let check = Path::new(|b| {
                    b.move_to(p(3.0, 8.4));
                    b.line_to(p(6.4, 11.8));
                    b.line_to(p(13.0, 4.4));
                });
                frame.stroke(&check, stroke);
            }
            Icon::Rows => {
                let box_path =
                    Path::rounded_rectangle(p(2.0, 2.6), sz(12.0, 10.8), (2.0 * scale).into());
                frame.stroke(&box_path, stroke);
                for y in [6.2, 9.8] {
                    let line = Path::new(|b| {
                        b.move_to(p(2.0, y));
                        b.line_to(p(14.0, y));
                    });
                    frame.stroke(&line, stroke);
                }
            }
            Icon::Columns => {
                let box_path =
                    Path::rounded_rectangle(p(2.0, 2.6), sz(12.0, 10.8), (2.0 * scale).into());
                frame.stroke(&box_path, stroke);
                let divider = Path::new(|b| {
                    b.move_to(p(8.0, 2.6));
                    b.line_to(p(8.0, 13.4));
                });
                frame.stroke(&divider, stroke);
            }
            Icon::Star => {
                let star = Path::new(|b| {
                    for i in 0..10 {
                        let r = if i % 2 == 0 { 6.4 } else { 2.7 };
                        let a = -FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
                        let pt = p(8.0 + r * a.cos(), 8.4 + r * a.sin());
                        if i == 0 {
                            b.move_to(pt);
                        } else {
                            b.line_to(pt);
                        }
                    }
                    b.close();
                });
                frame.stroke(&star, stroke);
            }
            Icon::History => {
                let arc = Path::new(|b| {
                    b.arc(path::Arc {
                        center: p(8.4, 8.0),
                        radius: 5.6 * scale,
                        start_angle: Radians(-2.6),
                        end_angle: Radians(2.9),
                    });
                });
                frame.stroke(&arc, stroke);
                let head = Path::new(|b| {
                    b.move_to(p(1.6, 4.2));
                    b.line_to(p(3.4, 6.0));
                    b.line_to(p(5.4, 4.6));
                });
                frame.stroke(&head, stroke);
                let hands = Path::new(|b| {
                    b.move_to(p(8.4, 5.0));
                    b.line_to(p(8.4, 8.2));
                    b.line_to(p(10.4, 9.4));
                });
                frame.stroke(&hands, stroke);
            }
            Icon::GitPullRequest => {
                frame.stroke(&Path::circle(p(4.2, 3.6), 1.6 * scale), stroke);
                frame.stroke(&Path::circle(p(4.2, 12.4), 1.6 * scale), stroke);
                frame.stroke(&Path::circle(p(11.8, 12.4), 1.6 * scale), stroke);
                let left = Path::new(|b| {
                    b.move_to(p(4.2, 5.2));
                    b.line_to(p(4.2, 10.8));
                });
                frame.stroke(&left, stroke);
                let right = Path::new(|b| {
                    b.move_to(p(11.8, 10.8));
                    b.line_to(p(11.8, 6.6));
                    b.quadratic_curve_to(p(11.8, 4.2), p(9.4, 4.2));
                    b.line_to(p(7.6, 4.2));
                });
                frame.stroke(&right, stroke);
                let arrow = Path::new(|b| {
                    b.move_to(p(9.0, 2.6));
                    b.line_to(p(7.4, 4.2));
                    b.line_to(p(9.0, 5.8));
                });
                frame.stroke(&arrow, stroke);
            }
            Icon::Cloud => {
                // Base reta e tres bojos, como a nuvem do Lucide.
                let cloud = Path::new(|b| {
                    b.move_to(p(4.6, 12.6));
                    b.line_to(p(11.8, 12.6));
                    b.bezier_curve_to(p(13.6, 12.6), p(14.8, 11.3), p(14.8, 9.8));
                    b.bezier_curve_to(p(14.8, 8.3), p(13.7, 7.1), p(12.2, 7.0));
                    b.bezier_curve_to(p(11.6, 4.9), p(9.9, 3.5), p(7.9, 3.5));
                    b.bezier_curve_to(p(5.6, 3.5), p(3.8, 5.3), p(3.7, 7.5));
                    b.bezier_curve_to(p(2.3, 7.9), p(1.3, 9.1), p(1.3, 10.4));
                    b.bezier_curve_to(p(1.3, 11.6), p(2.6, 12.6), p(4.6, 12.6));
                    b.close();
                });
                frame.stroke(&cloud, stroke);
            }
            Icon::Package => {
                let outline = Path::new(|b| {
                    b.move_to(p(8.0, 1.8));
                    b.line_to(p(14.0, 4.8));
                    b.line_to(p(14.0, 11.2));
                    b.line_to(p(8.0, 14.2));
                    b.line_to(p(2.0, 11.2));
                    b.line_to(p(2.0, 4.8));
                    b.close();
                });
                frame.stroke(&outline, stroke);
                let inner = Path::new(|b| {
                    b.move_to(p(2.0, 4.8));
                    b.line_to(p(8.0, 7.8));
                    b.line_to(p(14.0, 4.8));
                    b.move_to(p(8.0, 7.8));
                    b.line_to(p(8.0, 14.2));
                });
                frame.stroke(&inner, stroke);
            }
            Icon::Smartphone => {
                let body =
                    Path::rounded_rectangle(p(4.2, 1.6), sz(7.6, 12.8), (1.8 * scale).into());
                let home = Path::new(|b| {
                    b.move_to(p(7.0, 11.8));
                    b.line_to(p(9.0, 11.8));
                });
                frame.stroke(&body, stroke);
                frame.stroke(&home, stroke);
            }
            Icon::Container => {
                // Lucide `box`
                let outline = Path::new(|b| {
                    b.move_to(p(8.0, 1.5));
                    b.line_to(p(13.8, 4.8));
                    b.line_to(p(13.8, 11.2));
                    b.line_to(p(8.0, 14.5));
                    b.line_to(p(2.2, 11.2));
                    b.line_to(p(2.2, 4.8));
                    b.close();
                });
                let inner = Path::new(|b| {
                    b.move_to(p(2.4, 4.9));
                    b.line_to(p(8.0, 8.1));
                    b.line_to(p(13.6, 4.9));
                    b.move_to(p(8.0, 8.1));
                    b.line_to(p(8.0, 14.4));
                });
                frame.stroke(&outline, stroke);
                frame.stroke(&inner, stroke);
            }
            Icon::AgentClaude => {
                // Lucide `asterisk`
                let star = Path::new(|b| {
                    b.move_to(p(8.0, 3.0));
                    b.line_to(p(8.0, 13.0));
                    b.move_to(p(12.33, 5.5));
                    b.line_to(p(3.67, 10.5));
                    b.move_to(p(3.67, 5.5));
                    b.line_to(p(12.33, 10.5));
                });
                frame.stroke(&star, stroke);
            }
            Icon::AgentCodex => {
                // Lucide `code-xml`
                let code = Path::new(|b| {
                    b.move_to(p(11.6, 11.0));
                    b.line_to(p(14.6, 8.0));
                    b.line_to(p(11.6, 5.0));
                    b.move_to(p(4.4, 5.0));
                    b.line_to(p(1.4, 8.0));
                    b.line_to(p(4.4, 11.0));
                    b.move_to(p(9.6, 2.8));
                    b.line_to(p(6.4, 13.2));
                });
                frame.stroke(&code, stroke);
            }
            Icon::AgentGemini => {
                // Lucide `sparkles`: large four-point star + small cross
                let star = Path::new(|b| {
                    b.move_to(p(6.8, 2.6));
                    b.quadratic_curve_to(p(6.8, 9.2), p(13.0, 9.2));
                    b.quadratic_curve_to(p(6.8, 9.2), p(6.8, 15.0));
                    b.quadratic_curve_to(p(6.8, 9.2), p(0.6, 9.2));
                    b.quadratic_curve_to(p(6.8, 9.2), p(6.8, 2.6));
                    b.close();
                    b.move_to(p(13.2, 1.4));
                    b.line_to(p(13.2, 4.6));
                    b.move_to(p(11.6, 3.0));
                    b.line_to(p(14.8, 3.0));
                });
                frame.stroke(&star, stroke);
            }
            Icon::AgentAgy => {
                // Arrow rising off a ground line (anti-gravity)
                let rise = Path::new(|b| {
                    b.move_to(p(8.0, 11.0));
                    b.line_to(p(8.0, 2.6));
                    b.move_to(p(4.8, 5.8));
                    b.line_to(p(8.0, 2.6));
                    b.line_to(p(11.2, 5.8));
                    b.move_to(p(3.0, 13.6));
                    b.line_to(p(13.0, 13.6));
                });
                frame.stroke(&rise, stroke);
            }
            Icon::Zap => {
                // Lucide `zap`
                let bolt = Path::new(|b| {
                    b.move_to(p(9.2, 1.6));
                    b.line_to(p(3.4, 9.0));
                    b.line_to(p(8.0, 9.0));
                    b.line_to(p(6.8, 14.4));
                    b.line_to(p(12.6, 7.0));
                    b.line_to(p(8.0, 7.0));
                    b.line_to(p(9.2, 1.6));
                });
                frame.stroke(&bolt, stroke);
            }
            Icon::WindowMinimize => {
                // Lucide `minus`
                let line = Path::new(|b| {
                    b.move_to(p(3.5, 8.0));
                    b.line_to(p(12.5, 8.0));
                });
                frame.stroke(&line, stroke);
            }
            Icon::WindowMaximize => {
                // Lucide `square`
                let square =
                    Path::rounded_rectangle(p(3.0, 3.0), sz(10.0, 10.0), (1.6 * scale).into());
                frame.stroke(&square, stroke);
            }
            Icon::WindowRestore => {
                // Lucide `copy`-like restore: front square + offset back corner
                let front =
                    Path::rounded_rectangle(p(3.0, 5.5), sz(7.5, 7.5), (1.4 * scale).into());
                frame.stroke(&front, stroke);
                let back = Path::new(|b| {
                    b.move_to(p(5.5, 3.6));
                    b.line_to(p(5.5, 3.0));
                    b.line_to(p(13.0, 3.0));
                    b.line_to(p(13.0, 10.5));
                    b.line_to(p(12.4, 10.5));
                });
                frame.stroke(&back, stroke);
            }
        }

        vec![frame.into_geometry()]
    }
}

#[allow(dead_code)]
struct OrbitMarkCanvas {
    ring_color: Color,
    core_color: Color,
    satellite_color: Color,
}

impl<Message> canvas::Program<Message> for OrbitMarkCanvas {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let side = bounds.width.min(bounds.height);
        let center = Point::new(bounds.width * 0.5, bounds.height * 0.5);
        let stroke_w = (side * 0.085).clamp(1.4, 3.4);

        let ring_stroke = Stroke::default()
            .with_color(self.ring_color)
            .with_width(stroke_w)
            .with_line_cap(LineCap::Round);

        // Soft indigo halo
        frame.fill(
            &Path::circle(center, side * 0.42),
            Color::from_rgba(
                self.ring_color.r,
                self.ring_color.g,
                self.ring_color.b,
                0.14,
            ),
        );

        // Tilted orbital ellipse
        let rotation = -28.0_f32.to_radians();
        let ellipse = Path::new(|b| {
            b.ellipse(path::arc::Elliptical {
                center,
                radii: Vector::new(side * 0.41, side * 0.18),
                rotation: Radians(rotation),
                start_angle: Radians(0.0),
                end_angle: Radians(std::f32::consts::TAU),
            });
        });
        frame.stroke(&ellipse, ring_stroke);

        // Central luminous core
        frame.fill(&Path::circle(center, side * 0.165), self.core_color);

        // Orbital satellite on upper-right edge of the tilted ellipse
        let sat_angle = -0.22_f32;
        let ex = side * 0.41 * sat_angle.cos();
        let ey = side * 0.18 * sat_angle.sin();
        let sat_x = center.x + ex * rotation.cos() - ey * rotation.sin();
        let sat_y = center.y + ex * rotation.sin() + ey * rotation.cos();
        frame.fill(
            &Path::circle(Point::new(sat_x, sat_y), side * 0.085),
            self.satellite_color,
        );

        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orbit_logo_path_parses_into_closed_subpaths_inside_the_view_box() {
        let commands = logo_commands();
        assert!(
            commands.len() > 10,
            "logo path should trace several segments"
        );
        let closes = commands
            .iter()
            .filter(|c| **c == LogoCommand::Close)
            .count();
        assert_eq!(closes, 4, "closes={closes} total={}", commands.len());
        let in_box = |value: f32| (-6.0..=106.0).contains(&value);
        for command in commands {
            match *command {
                LogoCommand::Move(x, y) | LogoCommand::Line(x, y) => {
                    assert!(
                        in_box(x) && in_box(y),
                        "point ({x}, {y}) outside the viewBox"
                    );
                }
                LogoCommand::Cubic(x1, y1, x2, y2, x, y) => {
                    assert!(
                        [x1, y1, x2, y2, x, y].iter().all(|v| in_box(*v)),
                        "cubic control point outside the viewBox"
                    );
                }
                LogoCommand::Close => {}
            }
        }
    }

    #[test]
    fn icon_catalog_covers_all_ui_variants_without_duplicates() {
        assert_eq!(ALL_ICONS.len(), 67);
        for (i, a) in ALL_ICONS.iter().enumerate() {
            for (j, b) in ALL_ICONS.iter().enumerate() {
                if i != j {
                    assert_ne!(a, b);
                }
            }
        }
    }
}
