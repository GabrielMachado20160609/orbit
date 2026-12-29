use std::f32::consts::FRAC_PI_2;
use std::sync::OnceLock;

use iced::advanced::svg::Svg;
use iced::widget::canvas::{self, path, Canvas, Frame, Geometry, LineCap, LineJoin, Path, Stroke};
use iced::widget::image::Handle;
use iced::widget::svg::Handle as SvgHandle;
use iced::{Color, Element, Length, Point, Radians, Rectangle, Renderer, Size, Theme, Vector};

use crate::theme::tokens_from_theme;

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
    AgentAgy,
    AgentCopilot,
    AgentOpenCode,
    AgentQwen,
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
    /// Planeta com um satélite: a Órbita.
    Orbit,
    /// Submodulo: caixa.
    Package,
    /// Project hosted on a remote Orbit Server.
    Cloud,
    /// Two connected workflow nodes (Flow view).
    Flow,
    Eye,
    EyeOff,
}

/// Marca oficial de um agente. As regras de cada uma estão em `assets/brands/README.md`: elas não
/// são tingidas, e o estado do agente vai num ponto ao lado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Brand {
    /// Fagulha do Claude, em clay.
    Claude,
    /// Blossom da OpenAI: preto no tema claro, branco no escuro.
    OpenAi,
    /// Arco do Antigravity, nas cores do Google.
    Antigravity,
    /// Ícone oficial do GitHub Copilot (Primer Octicons): preto no tema claro, branco no escuro.
    Copilot,
    /// Marca geométrica "O" do OpenCode, adaptada ao tema claro e escuro.
    OpenCode,
    /// Ícone oficial do Qwen Code.
    Qwen,
}

impl Brand {
    fn of(icon: Icon) -> Option<Self> {
        match icon {
            Icon::AgentClaude => Some(Self::Claude),
            Icon::AgentCodex => Some(Self::OpenAi),
            Icon::AgentAgy => Some(Self::Antigravity),
            Icon::AgentCopilot => Some(Self::Copilot),
            Icon::AgentOpenCode => Some(Self::OpenCode),
            Icon::AgentQwen => Some(Self::Qwen),
            _ => None,
        }
    }

    fn draw(self, frame: &mut Frame, area: Rectangle, light: bool) {
        match self {
            Self::Claude => {
                // Arquivo oficial do press kit da Anthropic, sem alteração de cor nem proporção.
                static SPARK: OnceLock<Vec<LogoCommand>> = OnceLock::new();
                let commands = SPARK.get_or_init(|| parse_logo_path(svg_path(CLAUDE_SPARK)));
                let path = logo_path(commands, area.position(), area.width / 94.0);
                frame.fill(&path, Color::from_rgb8(0xD9, 0x77, 0x57));
            }
            Self::OpenAi => {
                static BLOSSOM: OnceLock<Vec<LogoCommand>> = OnceLock::new();
                let commands = BLOSSOM.get_or_init(|| parse_logo_path(svg_path(OPENAI_BLOSSOM)));
                // O arquivo traz uma margem de respiro. Aqui o espaço da linha em volta do ícone já
                // faz esse papel, e o desenho fica do tamanho dos outros.
                let side = area.width * 1.2;
                let origin = area.position() - Vector::new(1.0, 1.0) * (area.width * 0.1);
                let path = logo_path(commands, origin, side / 24.0);
                frame.fill(&path, if light { Color::BLACK } else { Color::WHITE });
            }
            Self::Antigravity => {
                // Logo oficial do site do Antigravity (PNG com fundo transparente), reduzido
                // para 96 px e embutido; as cores são as do arquivo.
                static LOGO: OnceLock<Option<Handle>> = OnceLock::new();
                let image = LOGO.get_or_init(|| {
                    let png = base64::Engine::decode(
                        &base64::engine::general_purpose::STANDARD,
                        ANTIGRAVITY_LOGO_PNG,
                    )
                    .ok()?;
                    png_handle(&png)
                });
                if let Some(image) = image {
                    frame.draw_image(area, image);
                }
            }
            Self::Copilot => {
                // Arquivo oficial `copilot-24.svg` do `@primer/octicons`: preto no tema claro,
                // branco no escuro.
                static COPILOT: OnceLock<SvgHandle> = OnceLock::new();
                let handle = COPILOT.get_or_init(|| SvgHandle::from_memory(GITHUB_COPILOT_SVG));
                frame.draw_svg(
                    area,
                    Svg::new(handle.clone()).color(if light { Color::BLACK } else { Color::WHITE }),
                );
            }
            Self::OpenCode => {
                // Marca geométrica oficial do OpenCode (`packages/identity/mark.svg` e
                // `mark-light.svg`), sem quadrado de fundo.
                static DARK: OnceLock<SvgHandle> = OnceLock::new();
                static LIGHT: OnceLock<SvgHandle> = OnceLock::new();
                let handle = if light {
                    LIGHT.get_or_init(|| {
                        let svg = OPENCODE_MARK_SVG
                            .replace("#FFFFFF", "#17181C")
                            .replace("#5A5858", "#CFCECD");
                        SvgHandle::from_memory(svg.into_bytes())
                    })
                } else {
                    DARK.get_or_init(|| SvgHandle::from_memory(OPENCODE_MARK_SVG.as_bytes()))
                };
                frame.draw_svg(area, handle);
            }
            Self::Qwen => {
                // Ícone oficial do Qwen Code (`icon-128.png` reduzido para 96 px, transparente).
                static LOGO: OnceLock<Option<Handle>> = OnceLock::new();
                let image = LOGO.get_or_init(|| png_handle(QWEN_CODE_PNG));
                if let Some(image) = image {
                    frame.draw_image(area, image);
                }
            }
        }
    }
}

const OPENAI_BLOSSOM: &str = include_str!("../../../assets/brands/openai-blossom.svg");
const CLAUDE_SPARK: &str = include_str!("../../../assets/brands/claude-spark.svg");
const GITHUB_COPILOT_SVG: &[u8] = include_bytes!("../../../assets/brands/github-copilot.svg");
const OPENCODE_MARK_SVG: &str = include_str!("../../../assets/brands/opencode-mark.svg");
const QWEN_CODE_PNG: &[u8] = include_bytes!("../../../assets/brands/qwen-code.png");

/// PNG oficial `antigravity-logo.png` de antigravity.google, reduzido para 96 px, em base64.
const ANTIGRAVITY_LOGO_PNG: &str = concat!(
    "iVBORw0KGgoAAAANSUhEUgAAAGAAAABgCAYAAADimHc4AAAWIUlEQVR42u2df6xkZ3nfP8/zvuecmXvXu7axHZpUCQ2WTXeN",
    "IXbcOiT0LhCb1iQxIsxtkStEiuREJZVpi3+scTo7hRQ7QN0iosimlUoSEL1DlWIIuErAe/lh2cFrYzdeERqhpGkabPPD9u69",
    "M3PO+z5P/zhn7i5tQGW9e3dtz/fq1XtGd7Vz5vnxfX6ddy4ssMACCyywwAILLLDAAgsssMACCyywwALbAnm23riD4Ec/hbD1",
    "aoGTJvQh6sOV6EP0//mdIz5ciWuDQVhI6gRjOETdv1voX/v351c+PH+n33jpLv/nl/f/b+/w4VAXFHQCsLZGWF0lA3zzd350",
    "dy8XV9uG/j029XyZhLOYijINTxd18fVQ631e+++V/+mBLwP4YBBkPM4LBRwn7hmuxFeN1tPXP/6iHzsrlCPbtDft0ljappKO",
    "CLahMFXiLFA2AWkCsw2Hmd49rX145vi+PzrdlXDaKsDXBkFWx/lPP/OSN+xwfmsJOe/wd0CmkmQqIjMVmajIVNGpus7UZSYu",
    "tYRdlDKbemON71v6+Jfe70OUEX46BurTkifvuWclyuo4P/KZi36l7BX/ZUJx3mMbmqZEn0mMtRShkahJoySNkkLUpCFkjdE0",
    "ypM55xpivyzfd+T1r/y3MsIYDNRPQ4M77W7IfRBExvnLn730TTt78tHZ4Ww+g9CI6gzCTJCZojNFp4JOFZ0JYSbtXkNoQGrx",
    "kDzvDGU8stm8+4xPfP7X7llZia9aX08LBXxP4aMi2Be/+IqXV+L32swqmzohqWoN0gn5qMCVOBN0KoRaiDNHOwXEBrTGQ5a8",
    "UzQ+NUtvOvOu9Y+dbjFBTiPhCwzlwJ8dKNP/svuXinDx5KmUQ9YgrUWjDehMCZ0CwhRirYQa4lSItRNnEBonJIiNo41bzwSy",
    "PyVp9vL+J7/0FwgiYIsYcAzG44GKjOzwX4Ybip3LF3/rSEhTqcKG99jwPpv02PQeE3psSo+JVEy1XTMpmYWCWgvqEGlCJGmg",
    "0UAOQTcdX4rFWTXV7SL4eDCQhQd8V6E11P37Rz7+/BUvKsr4SM6ylKcuJBVJgjSKNoI2gtSt1cca4gyKmVDUTlE7sXbK2trf",
    "pUzRODEZoXFitnwGGmYpXXHGXZ/9w9OFiuLpoIA9ew6JCPa7Xyhvjv1qx5Fv5+SuERfEFVxQD6hDcAiuRCAKFOqUCkmdKEZW",
    "owyOWcDVcLF2t4xJoMHf5Qw/x/j0SElPuQcMfagjGfmH7v35Fwcp/ntOWjW1CEnxpJADkhRpBG2UUHcBt6G1/AbKGorGKGuj",
    "aoyyMcomU9RG0WSKZMSciU3Ou1RDndLrdn3i7k+fDl5wyj1gD4cEsNp7b1ta7vU2vpWSeYhOwFzBAmICFlCUAATR1voFSoEs",
    "TsLIksliZDFMEhYybt1yxUXJqkzd/iXwaXbv9ue1B7gjIvj77x2cHSi+6l6cU0/xlKNaVjxFPAVI2saBFJBGiI0SE5SNUzRy",
    "1PJro5cSZWNUTaJKmapJFClTpkyREjFn77u51+my8z71qQfXBoOwegq94JR6wP4DKwHWk3v1Rlnun3v425azh5A8YFa0PO4B",
    "CAgBdUVQIkp0aIACaMRIYiTNmGSyZkwzrg2uCdOEa8JVcU95l4Z4xKZvBR4cPL89wEVEePcXf+kLoer99MbT5JRjSCmQrcCa",
    "iOcAKSI5QqNoUkISYiMUCcqGlvOTUaVMr2m9oNckqtR0e6JMDVVqiDn5Djehab6Ror3kxePxUw5yqvpEp8wDhj5UEbF/fe+1",
    "L02ul28cUW8sarKCZJGcC7JFPEfcAmIRPKAeCKYUCA3QCDTaekCm9QDrrN60xkPCvME8gAecJEdyk8+uyhfabPIPgP98YGUl",
    "cIpaFKeOgg6ggNVZ31gs7wjTzZwaK2KrgFb4ZgXuJWYBckQ8IBYIKLULBUKBk/E2+HbUY5YwbTAt2j00uDe41xgN5sFrFa+D",
    "/UPgY3v37jXW159nFOQua+NVfeC8Fz5IsXzx4SNu2UptUkHKFZZaL7Bc4im2CsgRaQJqQkhCkZWYnDI7ZTaqJtPLiV7O9FJD",
    "LzX0c0Mv1fRSQ5VrermhTLUveRZtpk+j6YKLP/YfHxsOhzoajba9PXFKWhGDtUFAxL989o+8rJH+RUc21BvraZ161LlPnXvM",
    "rM/M+u1rW2JmS0xznyl9Zr7E1JeZ+DITlpnIMhOWmOgym7rc7UvdWmYzLDMJS0zDEpPQZxr7ckSqXPbP3GleXQnI3gOnRhan",
    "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",
);

/// O `d` do único `<path>` de um SVG.
fn svg_path(svg: &str) -> &str {
    svg.split_once(" d=\"")
        .and_then(|(_, rest)| rest.split_once('"'))
        .map_or("", |(d, _)| d)
}

fn png_handle(png: &[u8]) -> Option<Handle> {
    let image = image::load_from_memory(png).ok()?.to_rgba8();
    let (width, height) = image.dimensions();
    Some(Handle::from_rgba(width, height, image.into_raw()))
}

/// Mark used for a known agent CLI in tabs and pane headers.
pub fn agent_icon(kind: orbit_core::AgentKind) -> Icon {
    match kind {
        orbit_core::AgentKind::Claude => Icon::AgentClaude,
        orbit_core::AgentKind::Codex => Icon::AgentCodex,
        orbit_core::AgentKind::Agy => Icon::AgentAgy,
        orbit_core::AgentKind::Copilot => Icon::AgentCopilot,
        orbit_core::AgentKind::OpenCode => Icon::AgentOpenCode,
        orbit_core::AgentKind::Qwen => Icon::AgentQwen,
    }
}

/// Draw the mark of an agent, or the picture chosen for it in Settings > Appearance, directly into
/// an Iced canvas [`Frame`].
pub fn draw_agent_brand(
    frame: &mut Frame,
    kind: orbit_core::AgentKind,
    area: Rectangle,
    light: bool,
) {
    if crate::look_art::draw_replacement(frame, kind, area, light) {
        return;
    }
    if let Some(brand) = Brand::of(agent_icon(kind)) {
        brand.draw(frame, area, light);
    }
}

fn agent_of(icon: Icon) -> Option<orbit_core::AgentKind> {
    orbit_core::AgentKind::ALL
        .iter()
        .copied()
        .find(|kind| agent_icon(*kind) == icon)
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
    Icon::AgentAgy,
    Icon::AgentCopilot,
    Icon::AgentOpenCode,
    Icon::AgentQwen,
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
    Icon::Orbit,
    Icon::Package,
    Icon::Cloud,
    Icon::Flow,
    Icon::Eye,
    Icon::EyeOff,
];

/// Render a crisp monochrome vector icon sized on a 16x16 design grid.
pub fn icon<'a, Message: 'a>(kind: Icon, size: f32, color: Color) -> Element<'a, Message> {
    Canvas::new(IconCanvas { kind, color })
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

/// Parses the subset of SVG path syntax the logos use (`M`, `L`, `H`, `V`, `C` and `Z`, absolute
/// or relative).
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
            PathToken::Command('H') => ('H', false),
            PathToken::Command('h') => ('H', true),
            PathToken::Command('V') => ('V', false),
            PathToken::Command('v') => ('V', true),
            PathToken::Command('Z') | PathToken::Command('z') => {
                commands.push(LogoCommand::Close);
                cursor = start;
                continue;
            }
            PathToken::Number(_) | PathToken::Command(_) => continue,
        };
        if matches!(command, 'H' | 'V') {
            while let Some([value, ..]) = tokens.next_values(1) {
                let axis = if command == 'H' {
                    &mut cursor.0
                } else {
                    &mut cursor.1
                };
                *axis = if relative { *axis + value } else { value };
                commands.push(LogoCommand::Line(cursor.0, cursor.1));
            }
            continue;
        }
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

fn logo_path(commands: &[LogoCommand], origin: Point, scale: f32) -> Path {
    let map = |x: f32, y: f32| Point::new(origin.x + x * scale, origin.y + y * scale);
    Path::new(|builder| {
        for command in commands {
            match *command {
                LogoCommand::Move(x, y) => builder.move_to(map(x, y)),
                LogoCommand::Line(x, y) => builder.line_to(map(x, y)),
                LogoCommand::Cubic(x1, y1, x2, y2, x, y) => {
                    builder.bezier_curve_to(map(x1, y1), map(x2, y2), map(x, y));
                }
                LogoCommand::Close => builder.close(),
            }
        }
    })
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
        let path = logo_path(logo_commands(), Point::new(ox, oy), scale);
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
        theme: &Theme,
        bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let side = bounds.width.min(bounds.height);
        let ox = (bounds.width - side) * 0.5;
        let oy = (bounds.height - side) * 0.5;
        if let Some(agent) = agent_of(self.kind) {
            let area = Rectangle::new(Point::new(ox, oy), Size::new(side, side));
            draw_agent_brand(&mut frame, agent, area, tokens_from_theme(theme).is_light);
            return vec![frame.into_geometry()];
        }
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
            Icon::Eye | Icon::EyeOff => {
                let lids = Path::new(|b| {
                    b.move_to(p(1.6, 8.0));
                    b.quadratic_curve_to(p(8.0, 0.8), p(14.4, 8.0));
                    b.quadratic_curve_to(p(8.0, 15.2), p(1.6, 8.0));
                    b.close();
                });
                frame.stroke(&lids, stroke);
                frame.stroke(&Path::circle(p(8.0, 8.0), 2.0 * scale), stroke);
                if self.kind == Icon::EyeOff {
                    frame.stroke(&Path::line(p(3.2, 13.4), p(12.8, 2.6)), stroke);
                }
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
            Icon::Orbit => {
                let logo_scale = side / 100.0;
                let path = logo_path(logo_commands(), Point::new(ox, oy), logo_scale);
                frame.fill(&path, self.color);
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
            Icon::Flow => {
                // Two rounded workflow nodes connected by an L-curve (24->16 grid).
                let top_node =
                    Path::rounded_rectangle(p(2.0, 2.0), sz(4.7, 4.7), (1.3 * scale).into());
                let bottom_node =
                    Path::rounded_rectangle(p(9.3, 9.3), sz(4.7, 4.7), (1.3 * scale).into());
                let connector = Path::new(|b| {
                    b.move_to(p(6.7, 4.35));
                    b.line_to(p(9.3, 4.35));
                    b.quadratic_curve_to(p(11.3, 4.35), p(11.3, 6.35));
                    b.line_to(p(11.3, 9.3));
                });
                frame.stroke(&top_node, stroke);
                frame.stroke(&bottom_node, stroke);
                frame.stroke(&connector, stroke);
            }
            // Official brand marks, drawn above.
            Icon::AgentClaude
            | Icon::AgentCodex
            | Icon::AgentAgy
            | Icon::AgentCopilot
            | Icon::AgentOpenCode
            | Icon::AgentQwen => {}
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
    fn every_agent_has_its_whole_official_mark() {
        let blossom = parse_logo_path(svg_path(OPENAI_BLOSSOM));
        assert!(blossom.len() > 50, "{}", blossom.len());
        assert!(blossom.iter().all(|command| match *command {
            LogoCommand::Move(x, y) | LogoCommand::Line(x, y) => inside(x, y),
            LogoCommand::Cubic(a, b, c, d, x, y) => inside(a, b) && inside(c, d) && inside(x, y),
            LogoCommand::Close => true,
        }));
        let spark = parse_logo_path(svg_path(CLAUDE_SPARK));
        assert!(spark.len() > 20, "{}", spark.len());
        let brand = |kind| Brand::of(agent_icon(kind));
        assert_eq!(brand(orbit_core::AgentKind::Claude), Some(Brand::Claude));
        assert_eq!(brand(orbit_core::AgentKind::Codex), Some(Brand::OpenAi));
        assert_eq!(brand(orbit_core::AgentKind::Agy), Some(Brand::Antigravity));
        assert_eq!(brand(orbit_core::AgentKind::Copilot), Some(Brand::Copilot));
        assert_eq!(
            brand(orbit_core::AgentKind::OpenCode),
            Some(Brand::OpenCode)
        );
        assert_eq!(brand(orbit_core::AgentKind::Qwen), Some(Brand::Qwen));
        for &kind in orbit_core::AgentKind::ALL {
            assert!(
                brand(kind).is_some(),
                "missing official brand mark for {kind:?}"
            );
        }
        assert!(GITHUB_COPILOT_SVG.starts_with(b"<svg"));
        assert!(OPENCODE_MARK_SVG.contains("viewBox=\"0 0 384 384\""));
        assert!(png_handle(QWEN_CODE_PNG).is_some());
    }

    /// Dentro do quadro de 24 por 24, com a margem do arquivo oficial.
    fn inside(x: f32, y: f32) -> bool {
        (2.0..=22.0).contains(&x) && (2.0..=22.0).contains(&y)
    }

    #[test]
    fn path_parser_follows_horizontal_and_vertical_lines() {
        assert_eq!(
            parse_logo_path("M1 2H5V6h-1v2Z"),
            [
                LogoCommand::Move(1.0, 2.0),
                LogoCommand::Line(5.0, 2.0),
                LogoCommand::Line(5.0, 6.0),
                LogoCommand::Line(4.0, 6.0),
                LogoCommand::Line(4.0, 8.0),
                LogoCommand::Close,
            ]
        );
    }

    #[test]
    fn icon_catalog_covers_all_ui_variants_without_duplicates() {
        assert_eq!(ALL_ICONS.len(), 73);
        for (i, a) in ALL_ICONS.iter().enumerate() {
            for (j, b) in ALL_ICONS.iter().enumerate() {
                if i != j {
                    assert_ne!(a, b);
                }
            }
        }
    }
}
