use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Mutex, OnceLock, RwLock};

use iced::font::{Family, Stretch, Style as FontStyle, Weight};
use iced::widget::{
    button, container, pane_grid, rule, scrollable, slider, text_editor, text_input,
};
use iced::{theme::Palette, Background, Border, Color, Font, Shadow, Theme, Vector};
use orbit_core::{
    window_panel_alpha_for_overlay, BackgroundScope, HexColor, ResolvedTheme, DEFAULT_THEME_RADIUS,
    DEFAULT_UI_FONT_FAMILY,
};
use orbit_term::TerminalPalette;

/// Embedded Inter UI typography (SIL OFL 1.1, license in `assets/fonts/OFL-Inter.txt`).
pub const INTER_REGULAR: &[u8] = include_bytes!("../../../assets/fonts/Inter-Regular.ttf");
pub const INTER_MEDIUM: &[u8] = include_bytes!("../../../assets/fonts/Inter-Medium.ttf");
pub const INTER_SEMIBOLD: &[u8] = include_bytes!("../../../assets/fonts/Inter-SemiBold.ttf");
pub const INTER_BOLD: &[u8] = include_bytes!("../../../assets/fonts/Inter-Bold.ttf");

pub const UI_FONT_FAMILY: &str = DEFAULT_UI_FONT_FAMILY;

pub const UI_FONT_REGULAR: Font = Font {
    family: Family::Name(UI_FONT_FAMILY),
    weight: Weight::Normal,
    stretch: Stretch::Normal,
    style: FontStyle::Normal,
};

/// Consistent spacing scale (4px rhythm) used across sidebar, tab bar, modals and cards.
#[allow(dead_code)]
pub mod space {
    pub const XXS: f32 = 4.0;
    pub const XS: f32 = 6.0;
    pub const SM: f32 = 8.0;
    pub const MD: f32 = 12.0;
    pub const LG: f32 = 16.0;
    pub const XL: f32 = 24.0;
}

/// Resolve a UI font family string from a TOML theme into an Iced [`Family`].
///
/// Built-in names avoid allocation; custom system font names are cached in a small bounded
/// interner (max 64 entries) so hot-reloading themes never leaks unbounded memory.
pub fn resolve_ui_font_family(name: &str) -> Family {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(UI_FONT_FAMILY) {
        return Family::Name(UI_FONT_FAMILY);
    }
    if trimmed.eq_ignore_ascii_case("sans-serif") || trimmed.eq_ignore_ascii_case("sans") {
        return Family::SansSerif;
    }
    if trimmed.eq_ignore_ascii_case("serif") {
        return Family::Serif;
    }
    if trimmed.eq_ignore_ascii_case("monospace") || trimmed.eq_ignore_ascii_case("mono") {
        return Family::Monospace;
    }
    if trimmed.eq_ignore_ascii_case("JetBrains Mono") {
        return Family::Name("JetBrains Mono");
    }

    static INTERNED_UI_FAMILIES: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let map = INTERNED_UI_FAMILIES.get_or_init(|| Mutex::new(HashMap::new()));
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

    Family::Name(UI_FONT_FAMILY)
}

/// Semantic UI + terminal tokens resolved from the active TOML theme.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeTokens {
    pub bg_root: Color,
    pub bg_chrome: Color,
    pub bg_sidebar: Color,
    pub bg_surface: Color,
    pub bg_surface_alt: Color,
    pub bg_surface_pressed: Color,
    pub bg_input: Color,
    pub divider: Color,
    pub border_subtle: Color,
    pub border_strong: Color,
    pub border_active: Color,
    pub text_primary: Color,
    pub text_secondary: Color,
    pub text_muted: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub accent_pressed: Color,
    pub accent_soft: Color,
    pub on_accent: Color,
    pub success: Color,
    pub danger: Color,
    pub warning: Color,
    pub warning_hover: Color,
    pub warning_pressed: Color,
    pub on_warning: Color,
    pub backdrop: Color,
    pub shadow: Color,
    pub is_light: bool,
    pub radius_base: f32,
    pub ui_font_family: Family,
    pub terminal_palette: TerminalPalette,
    pub transparent_terminal_bg: bool,
    pub panel_surface_alpha: f32,
    // Minimal layout v2 tokens (DESIGN-MINIMAL.md section 2). `bg_chrome` is `chrome`,
    // `bg_root` is `bg` (content panel), `text_primary/secondary/muted` are `fg`, `fg-2`, `fg-3`.
    /// `raised`: palette, popovers, graph nodes, tooltips.
    pub raised: Color,
    /// `hover`: translucent row/control hover overlay.
    pub hover: Color,
    /// `sel`: active tab, selected item, control background.
    pub sel: Color,
    /// `line`: 1px hairline between columns.
    pub line: Color,
    /// `line-2`: node edges, slider track, graph edges.
    pub line2: Color,
    /// `fg-4`: line numbers, breadcrumb separators.
    pub fg4: Color,
    /// `accent-soft`: translucent accent (14% dark / 10% light).
    pub accent_tint: Color,
    pub syntax_string: Color,
    pub syntax_number: Color,
}

/// Minimal layout v2 overlay tokens shared by any dark or light theme.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayTokens {
    pub hover: Color,
    pub sel: Color,
    pub line: Color,
    pub line2: Color,
}

/// Translucent hover/selection/hairline overlays (section 2.1 / 2.2): white ink on dark
/// themes, black ink on light themes, so they read correctly over any custom background.
pub const fn overlay_tokens(is_light: bool) -> OverlayTokens {
    if is_light {
        OverlayTokens {
            hover: Color::from_rgba(0.0, 0.0, 0.0, 0.035),
            sel: Color::from_rgba(0.0, 0.0, 0.0, 0.055),
            line: Color::from_rgba(0.0, 0.0, 0.0, 0.07),
            line2: Color::from_rgba(0.0, 0.0, 0.0, 0.11),
        }
    } else {
        OverlayTokens {
            hover: Color::from_rgba(1.0, 1.0, 1.0, 0.035),
            sel: Color::from_rgba(1.0, 1.0, 1.0, 0.06),
            line: Color::from_rgba(1.0, 1.0, 1.0, 0.06),
            line2: Color::from_rgba(1.0, 1.0, 1.0, 0.10),
        }
    }
}

/// `accent-soft` = accent at 14% (dark) / 10% (light).
pub fn accent_tint_for(accent: Color, is_light: bool) -> Color {
    with_alpha(accent, if is_light { 0.10 } else { 0.14 })
}

/// `fg-4`, derived by pulling `fg-3` toward the panel background.
pub fn fg4_for(muted: Color, panel: Color) -> Color {
    mix(muted, panel, 0.43)
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color::from_rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

/// Corner radii scale (section 2.6).
#[allow(dead_code)]
pub mod radius {
    /// Tree items, kbd.
    pub const TREE: f32 = 6.0;
    /// Tabs.
    pub const TAB: f32 = 7.0;
    /// Buttons, controls, rows.
    pub const CONTROL: f32 = 8.0;
    /// Activity bar buttons.
    pub const RAIL_BUTTON: f32 = 9.0;
    /// Content panel, graph nodes.
    pub const PANEL: f32 = 10.0;
    /// Command palette.
    pub const PALETTE: f32 = 12.0;
}

/// Fixed chrome dimensions (section 2.8).
#[allow(dead_code)]
pub mod dim {
    pub const TOPBAR_HEIGHT: f32 = 40.0;
    pub const RAIL_WIDTH: f32 = 52.0;
    pub const RAIL_BUTTON: f32 = 36.0;
    pub const RAIL_ICON: f32 = 18.0;
    pub const STATUS_HEIGHT: f32 = 28.0;
    pub const EXPLORER_WIDTH: f32 = 244.0;
    pub const INSPECTOR_WIDTH: f32 = 300.0;
    pub const SETTINGS_NAV_WIDTH: f32 = 220.0;
    pub const PALETTE_WIDTH: f32 = 640.0;
    pub const PALETTE_TOP: f32 = 96.0;
    pub const PALETTE_FIELD: f32 = 56.0;
    /// Chrome gap beside the canvas (right side, and left side in focus mode).
    pub const PANEL_MARGIN_RIGHT: f32 = 8.0;
    /// Chrome gap above and below the canvas.
    pub const PANEL_MARGIN_Y: f32 = 4.0;
    pub const TAB_HEIGHT: f32 = 28.0;
    pub const WINDOW_BUTTON_WIDTH: f32 = 46.0;
    pub const WINDOW_ICON: f32 = 14.0;
    pub const UI_ICON: f32 = 16.0;
    pub const SEARCH_PILL_WIDTH: f32 = 240.0;
}

/// Type scale in logical pixels (section 2.4): the sizes text may use.
/// Neighbouring steps used to be half a pixel apart (11, 11.5, 12, 12.5,
/// 13), which reads as inconsistent rather than as hierarchy, so every step
/// is now a whole pixel and the `text_sizes_stay_on_the_scale` test keeps
/// new code on it.
#[allow(dead_code)]
pub mod type_scale {
    /// Badges and tiny captions.
    pub const CAPTION: f32 = 10.0;
    /// Group labels, shortcut hints, small metadata.
    pub const LABEL: f32 = 11.0;
    /// Status bar, descriptions, breadcrumbs, secondary rows.
    pub const META: f32 = 12.0;
    /// UI body, commands, code.
    pub const BODY: f32 = 13.0;
    /// Search and prompt fields.
    pub const INPUT: f32 = 14.0;
    /// Panel, dialog and inspector titles.
    pub const FIELD: f32 = 15.0;
    /// Screen titles (Orchestrator, Settings) and toggles.
    pub const SCREEN_TITLE: f32 = 18.0;
    /// Pairing codes.
    pub const CODE: f32 = 22.0;
    /// Welcome title.
    pub const HERO: f32 = 28.0;

    /// Every step, smallest first.
    pub const ALL: [f32; 9] = [
        CAPTION,
        LABEL,
        META,
        BODY,
        INPUT,
        FIELD,
        SCREEN_TITLE,
        CODE,
        HERO,
    ];
}

impl ThemeTokens {
    /// Convert a resolved `orbit_core::ResolvedTheme` into render-ready Iced tokens.
    pub fn from_resolved(resolved: &ResolvedTheme) -> Self {
        let overlay = overlay_tokens(resolved.is_light);
        let panel = hex_to_color(resolved.bg_root);
        let muted = hex_to_color(resolved.text_muted);
        let (fg4, syntax_string, syntax_number) =
            if resolved.is_builtin && resolved.id == orbit_core::LIGHT_THEME_ID {
                (
                    rgb(0xBF, 0xBA, 0xB0),
                    rgb(0x2B, 0x75, 0x50),
                    rgb(0x8D, 0x5F, 0x0A),
                )
            } else if resolved.is_builtin && resolved.id == orbit_core::DEFAULT_THEME_ID {
                (
                    rgb(0x4B, 0x4D, 0x57),
                    rgb(0xA3, 0xCF, 0xA0),
                    rgb(0xE0, 0xB3, 0x5B),
                )
            } else if resolved.is_builtin && resolved.id == orbit_core::AURORA_THEME_ID {
                (
                    rgb(0x51, 0x53, 0x72),
                    rgb(0x9F, 0xD6, 0xB4),
                    rgb(0xE8, 0xBD, 0x72),
                )
            } else {
                (
                    fg4_for(muted, panel),
                    mix(
                        hex_to_color(resolved.success),
                        hex_to_color(resolved.text_primary),
                        0.35,
                    ),
                    hex_to_color(resolved.warning),
                )
            };
        Self {
            bg_root: hex_to_color(resolved.bg_root),
            bg_chrome: hex_to_color(resolved.bg_chrome),
            bg_sidebar: hex_to_color(resolved.bg_sidebar),
            bg_surface: hex_to_color(resolved.bg_surface),
            bg_surface_alt: hex_to_color(resolved.bg_surface_alt),
            bg_surface_pressed: hex_to_color(resolved.bg_surface_pressed),
            bg_input: hex_to_color(resolved.bg_input),
            divider: hex_to_color(resolved.divider),
            border_subtle: hex_to_color(resolved.border_subtle),
            border_strong: hex_to_color(resolved.border_strong),
            border_active: hex_to_color(resolved.border_active),
            text_primary: hex_to_color(resolved.text_primary),
            text_secondary: hex_to_color(resolved.text_secondary),
            text_muted: hex_to_color(resolved.text_muted),
            accent: hex_to_color(resolved.accent),
            accent_hover: hex_to_color(resolved.accent_hover),
            accent_pressed: hex_to_color(resolved.accent_pressed),
            accent_soft: hex_to_color(resolved.accent_soft),
            on_accent: hex_to_color(resolved.on_accent),
            success: hex_to_color(resolved.success),
            danger: hex_to_color(resolved.danger),
            warning: hex_to_color(resolved.warning),
            warning_hover: hex_to_color(resolved.warning_hover),
            warning_pressed: hex_to_color(resolved.warning_pressed),
            on_warning: hex_to_color(resolved.on_warning),
            backdrop: hex_to_color(resolved.backdrop),
            shadow: hex_to_color(resolved.shadow),
            is_light: resolved.is_light,
            radius_base: resolved.radius_base.clamp(0.0, 16.0),
            ui_font_family: resolve_ui_font_family(&resolved.ui_font),
            terminal_palette: TerminalPalette::from_resolved_theme(resolved),
            transparent_terminal_bg: false,
            panel_surface_alpha: 1.0,
            raised: hex_to_color(resolved.bg_surface),
            hover: overlay.hover,
            sel: overlay.sel,
            line: overlay.line,
            line2: overlay.line2,
            fg4,
            accent_tint: accent_tint_for(hex_to_color(resolved.accent), resolved.is_light),
            syntax_string,
            syntax_number,
        }
    }

    /// Apply active background-image transparency rules (terminal cells & whole-window panels).
    pub fn with_background_effects(
        mut self,
        active: bool,
        scope: BackgroundScope,
        overlay: f32,
    ) -> Self {
        if active {
            self.transparent_terminal_bg = true;
            self.panel_surface_alpha = match scope {
                BackgroundScope::Terminal => 1.0,
                BackgroundScope::Window => window_panel_alpha_for_overlay(overlay),
            };
        } else {
            self.transparent_terminal_bg = false;
            self.panel_surface_alpha = 1.0;
        }
        self
    }

    /// Janela translucida: paineis com a opacidade pedida e terminal sem fundo proprio,
    /// para a area de trabalho aparecer atras. `opacity >= 1.0` nao muda nada.
    pub fn with_window_opacity(mut self, opacity: f32) -> Self {
        if opacity < 1.0 {
            self.transparent_terminal_bg = true;
            self.panel_surface_alpha = self.panel_surface_alpha.min(opacity.max(0.0));
        }
        self
    }

    pub fn radius_xs(self) -> f32 {
        (self.radius_base * (4.0 / 6.0)).round().clamp(0.0, 12.0)
    }

    pub fn radius_sm(self) -> f32 {
        self.radius_base.clamp(0.0, 16.0)
    }

    pub fn radius_md(self) -> f32 {
        (self.radius_base * (8.0 / 6.0)).round().clamp(0.0, 20.0)
    }

    pub fn radius_lg(self) -> f32 {
        (self.radius_base * 2.0).round().clamp(0.0, 24.0)
    }

    pub fn font_regular(self) -> Font {
        Font {
            family: self.ui_font_family,
            weight: Weight::Normal,
            stretch: Stretch::Normal,
            style: FontStyle::Normal,
        }
    }

    pub fn font_medium(self) -> Font {
        Font {
            family: self.ui_font_family,
            weight: Weight::Medium,
            stretch: Stretch::Normal,
            style: FontStyle::Normal,
        }
    }

    pub fn font_semibold(self) -> Font {
        Font {
            family: self.ui_font_family,
            weight: Weight::Semibold,
            stretch: Stretch::Normal,
            style: FontStyle::Normal,
        }
    }
}

pub fn hex_to_color(hex: HexColor) -> Color {
    Color::from_rgba8(hex.r, hex.g, hex.b, f32::from(hex.a) / 255.0)
}

const fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::from_rgb(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0)
}

/// Fallback Orbit Obsidian tokens (used when an unregistered Iced `Theme` is passed).
pub const DARK: ThemeTokens = ThemeTokens {
    bg_root: rgb(17, 18, 22),
    bg_chrome: rgb(9, 9, 12),
    bg_sidebar: rgb(14, 15, 19),
    bg_surface: rgb(24, 26, 32),
    bg_surface_alt: rgb(27, 29, 36),
    bg_surface_pressed: rgb(32, 34, 42),
    bg_input: rgb(22, 24, 30),
    divider: rgb(31, 33, 39),
    border_subtle: rgb(31, 33, 39),
    border_strong: rgb(42, 44, 52),
    border_active: rgb(139, 157, 255),
    text_primary: rgb(237, 237, 240),
    text_secondary: rgb(176, 178, 186),
    text_muted: rgb(133, 136, 148),
    accent: rgb(139, 157, 255),
    accent_hover: rgb(163, 177, 255),
    accent_pressed: rgb(116, 136, 242),
    accent_soft: rgb(169, 182, 255),
    on_accent: rgb(10, 11, 14),
    success: rgb(76, 195, 138),
    danger: rgb(242, 97, 109),
    warning: rgb(224, 179, 91),
    warning_hover: rgb(234, 196, 122),
    warning_pressed: rgb(201, 154, 69),
    on_warning: rgb(10, 11, 14),
    backdrop: Color::from_rgba(0.0 / 255.0, 0.0 / 255.0, 0.0 / 255.0, 107.0 / 255.0),
    shadow: Color::from_rgba(0.0 / 255.0, 0.0 / 255.0, 0.0 / 255.0, 140.0 / 255.0),
    is_light: false,
    radius_base: DEFAULT_THEME_RADIUS,
    ui_font_family: Family::Name(UI_FONT_FAMILY),
    terminal_palette: TerminalPalette::dark(),
    transparent_terminal_bg: false,
    panel_surface_alpha: 1.0,
    raised: rgb(24, 26, 32),
    hover: overlay_tokens(false).hover,
    sel: overlay_tokens(false).sel,
    line: overlay_tokens(false).line,
    line2: overlay_tokens(false).line2,
    fg4: rgb(75, 77, 87),
    accent_tint: Color::from_rgba(139.0 / 255.0, 157.0 / 255.0, 1.0, 0.14),
    syntax_string: rgb(163, 207, 160),
    syntax_number: rgb(224, 179, 91),
};

/// Fallback Orbit Paper tokens (used when an unregistered light Iced `Theme` is passed).
pub const LIGHT: ThemeTokens = ThemeTokens {
    bg_root: rgb(255, 253, 249),
    bg_chrome: rgb(239, 236, 229),
    bg_sidebar: rgb(248, 246, 241),
    bg_surface: rgb(255, 255, 255),
    bg_surface_alt: rgb(242, 239, 232),
    bg_surface_pressed: rgb(234, 230, 221),
    bg_input: rgb(246, 244, 238),
    divider: rgb(235, 231, 223),
    border_subtle: rgb(235, 231, 223),
    border_strong: rgb(221, 216, 205),
    border_active: rgb(61, 85, 204),
    text_primary: rgb(28, 26, 23),
    text_secondary: rgb(73, 69, 62),
    text_muted: rgb(103, 98, 90),
    accent: rgb(61, 85, 204),
    accent_hover: rgb(51, 73, 184),
    accent_pressed: rgb(42, 61, 158),
    accent_soft: rgb(99, 119, 219),
    on_accent: rgb(255, 255, 255),
    success: rgb(24, 122, 79),
    danger: rgb(191, 47, 64),
    warning: rgb(140, 96, 8),
    warning_hover: rgb(119, 81, 6),
    warning_pressed: rgb(99, 67, 5),
    on_warning: rgb(255, 255, 255),
    backdrop: Color::from_rgba(70.0 / 255.0, 64.0 / 255.0, 50.0 / 255.0, 66.0 / 255.0),
    shadow: Color::from_rgba(60.0 / 255.0, 50.0 / 255.0, 25.0 / 255.0, 41.0 / 255.0),
    is_light: true,
    radius_base: DEFAULT_THEME_RADIUS,
    ui_font_family: Family::Name(UI_FONT_FAMILY),
    terminal_palette: TerminalPalette::light(),
    transparent_terminal_bg: false,
    panel_surface_alpha: 1.0,
    raised: rgb(255, 255, 255),
    hover: overlay_tokens(true).hover,
    sel: overlay_tokens(true).sel,
    line: overlay_tokens(true).line,
    line2: overlay_tokens(true).line2,
    fg4: rgb(191, 186, 176),
    accent_tint: Color::from_rgba(61.0 / 255.0, 85.0 / 255.0, 204.0 / 255.0, 0.10),
    syntax_string: rgb(43, 117, 80),
    syntax_number: rgb(141, 95, 10),
};

fn theme_registry() -> &'static RwLock<HashMap<String, ThemeTokens>> {
    static REGISTRY: OnceLock<RwLock<HashMap<String, ThemeTokens>>> = OnceLock::new();
    REGISTRY.get_or_init(|| RwLock::new(HashMap::new()))
}

fn hash_color<H: Hasher>(state: &mut H, c: Color) {
    c.r.to_bits().hash(state);
    c.g.to_bits().hash(state);
    c.b.to_bits().hash(state);
    c.a.to_bits().hash(state);
}

fn hash_rgb<H: Hasher>(state: &mut H, c: orbit_term::Rgb) {
    c.r.hash(state);
    c.g.hash(state);
    c.b.hash(state);
}

fn tokens_fingerprint(tokens: &ThemeTokens) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hash_color(&mut hasher, tokens.bg_root);
    hash_color(&mut hasher, tokens.bg_chrome);
    hash_color(&mut hasher, tokens.bg_sidebar);
    hash_color(&mut hasher, tokens.bg_surface);
    hash_color(&mut hasher, tokens.bg_surface_alt);
    hash_color(&mut hasher, tokens.bg_surface_pressed);
    hash_color(&mut hasher, tokens.bg_input);
    hash_color(&mut hasher, tokens.divider);
    hash_color(&mut hasher, tokens.border_subtle);
    hash_color(&mut hasher, tokens.border_strong);
    hash_color(&mut hasher, tokens.border_active);
    hash_color(&mut hasher, tokens.text_primary);
    hash_color(&mut hasher, tokens.text_secondary);
    hash_color(&mut hasher, tokens.text_muted);
    hash_color(&mut hasher, tokens.accent);
    hash_color(&mut hasher, tokens.accent_hover);
    hash_color(&mut hasher, tokens.accent_pressed);
    hash_color(&mut hasher, tokens.accent_soft);
    hash_color(&mut hasher, tokens.on_accent);
    hash_color(&mut hasher, tokens.success);
    hash_color(&mut hasher, tokens.danger);
    hash_color(&mut hasher, tokens.warning);
    hash_color(&mut hasher, tokens.raised);
    hash_color(&mut hasher, tokens.fg4);
    hash_color(&mut hasher, tokens.accent_tint);
    hash_color(&mut hasher, tokens.syntax_string);
    hash_color(&mut hasher, tokens.syntax_number);
    hash_rgb(&mut hasher, tokens.terminal_palette.default_bg);
    hash_rgb(&mut hasher, tokens.terminal_palette.default_fg);
    hash_rgb(&mut hasher, tokens.terminal_palette.default_cursor);
    hash_rgb(&mut hasher, tokens.terminal_palette.selection_bg);
    for c in tokens.terminal_palette.ansi_16 {
        hash_rgb(&mut hasher, c);
    }
    tokens.is_light.hash(&mut hasher);
    tokens.radius_base.to_bits().hash(&mut hasher);
    tokens.transparent_terminal_bg.hash(&mut hasher);
    tokens.panel_surface_alpha.to_bits().hash(&mut hasher);
    format!("{:?}", tokens.ui_font_family).hash(&mut hasher);
    hasher.finish()
}

/// Build an Iced [`Theme`] backed by full [`ThemeTokens`] (colors, radius, UI font, ANSI palette).
///
/// Registers the tokens under a content-fingerprinted key so hot-reloaded themes immediately
/// resolve to their updated values in every Iced widget style closure without leaking memory.
pub fn orbit_theme_from_tokens(theme_id: &str, tokens: ThemeTokens) -> Theme {
    let key = format!("orbit:{theme_id}:{:016x}", tokens_fingerprint(&tokens));
    if let Ok(mut reg) = theme_registry().write() {
        if reg.len() >= 64 && !reg.contains_key(&key) {
            reg.clear();
        }
        reg.insert(key.clone(), tokens);
    }

    Theme::custom(
        key,
        Palette {
            background: tokens.bg_root,
            text: tokens.text_primary,
            primary: tokens.accent,
            success: tokens.success,
            danger: tokens.danger,
        },
    )
}

/// Look up the complete [`ThemeTokens`] associated with an Iced [`Theme`].
pub fn tokens_from_theme(theme: &Theme) -> ThemeTokens {
    if let Theme::Custom(custom) = theme {
        let key = custom.to_string();
        if let Ok(reg) = theme_registry().read() {
            if let Some(&tokens) = reg.get(&key) {
                return tokens;
            }
        }
    }

    let bg = theme.palette().background;
    let luma = 0.2126 * bg.r + 0.7152 * bg.g + 0.0722 * bg.b;
    if luma > 0.5 {
        LIGHT
    } else {
        DARK
    }
}

pub fn with_alpha(color: Color, alpha: f32) -> Color {
    Color::from_rgba(color.r, color.g, color.b, alpha)
}

pub fn subtle_rule(theme: &Theme) -> rule::Style {
    let t = tokens_from_theme(theme);
    rule::Style {
        color: t.divider,
        width: 1,
        radius: 0.0.into(),
        fill_mode: rule::FillMode::Full,
    }
}

/// 1px `line` hairline between columns inside the content panel.
pub fn hairline_rule(theme: &Theme) -> rule::Style {
    let t = tokens_from_theme(theme);
    rule::Style {
        color: t.line,
        width: 1,
        radius: 0.0.into(),
        fill_mode: rule::FillMode::Full,
    }
}

/// Short vertical `line-2` separator (title bar: workspace switcher | tabs).
pub fn vertical_separator(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(t.line2)),
        ..Default::default()
    }
}

pub fn subtle_scrollbar(theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let t = tokens_from_theme(theme);
    let scroller_color = match status {
        scrollable::Status::Active => {
            with_alpha(t.text_muted, if t.is_light { 0.28 } else { 0.24 })
        }
        scrollable::Status::Hovered { .. } => {
            with_alpha(t.text_muted, if t.is_light { 0.48 } else { 0.44 })
        }
        scrollable::Status::Dragged { .. } => with_alpha(t.accent, 0.78),
    };

    let rail = scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller {
            color: scroller_color,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: t.radius_xs().into(),
            },
        },
    };

    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
    }
}

/// Sidebars live inside the content panel and share its `bg` (no own surface).
pub fn sidebar_container(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: None,
        text_color: Some(t.text_primary),
        ..Default::default()
    }
}

pub fn activity_bar_container(theme: &Theme) -> container::Style {
    chrome_container(theme)
}

pub fn activity_bar_button(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens_from_theme(theme);
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let (bg, text_color) = if active {
            (t.sel, t.text_primary)
        } else if hovered {
            (t.hover, t.text_primary)
        } else {
            (Color::TRANSPARENT, t.text_muted)
        };

        button::Style {
            background: Some(Background::Color(bg)),
            text_color,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 9.0.into(),
            },
            ..Default::default()
        }
    }
}

pub fn tooltip_box(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(t.raised)),
        border: Border {
            color: floating_ring(&t),
            width: 1.0,
            radius: radius::TREE.into(),
        },
        text_color: Some(t.text_primary),
        shadow: Shadow {
            blur_radius: 24.0,
            offset: Vector::new(0.0, 8.0),
            ..floating_shadow(&t)
        },
    }
}

pub fn status_bar_container(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        text_color: Some(t.text_muted),
        ..chrome_container(theme)
    }
}

pub fn status_bar_button(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens_from_theme(theme);
    let text_color = match status {
        button::Status::Hovered | button::Status::Pressed => t.text_secondary,
        _ => t.text_muted,
    };
    button::Style {
        background: None,
        text_color,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: t.radius_xs().into(),
        },
        ..Default::default()
    }
}

pub fn topbar_container(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(with_alpha(
            t.bg_sidebar,
            t.panel_surface_alpha,
        ))),
        border: Border {
            color: t.divider,
            width: 0.0,
            radius: 0.0.into(),
        },
        text_color: Some(t.text_primary),
        ..Default::default()
    }
}

/// Window background (`chrome`): title/tab bar, activity bar, status bar.
pub fn chrome_container(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(with_alpha(
            t.bg_chrome,
            t.bg_chrome.a * t.panel_surface_alpha,
        ))),
        text_color: Some(t.text_primary),
        ..Default::default()
    }
}

/// The floating content canvas. Its hairline comes from [`panel_ring`], drawn above the panel
/// content by `PanelFrame`, so children with their own background cannot cover it.
pub fn content_panel(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(with_alpha(
            t.bg_root,
            t.bg_root.a * t.panel_surface_alpha,
        ))),
        border: Border {
            radius: panel_radius(&t).into(),
            ..Border::default()
        },
        shadow: panel_shadow(&t),
        text_color: Some(t.text_primary),
    }
}

/// Canvas corner radius. Capped at 12px because native web views are square: a larger custom
/// radius would let their corners stick out of the canvas.
pub fn panel_radius(t: &ThemeTokens) -> f32 {
    t.radius_lg().min(12.0)
}

/// 1px hairline around the canvas.
pub fn panel_ring(t: &ThemeTokens) -> Color {
    t.line2
}

/// Only light themes cast a shadow: on dark chrome it is invisible and costs a software blur.
fn panel_shadow(t: &ThemeTokens) -> Shadow {
    if t.is_light {
        Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.04),
            offset: Vector::new(0.0, 1.0),
            blur_radius: 2.0,
        }
    } else {
        Shadow::default()
    }
}

/// Tab pill radius: fully rounded at the default theme radius, square when it is 0.
pub fn tab_radius(t: &ThemeTokens) -> f32 {
    (t.radius_base * 14.0 / 6.0).clamp(0.0, 14.0)
}

/// Floating layer elevation (section 2.7): palette and tooltips only.
pub fn floating_shadow(t: &ThemeTokens) -> Shadow {
    Shadow {
        color: if t.is_light {
            Color::from_rgba(20.0 / 255.0, 20.0 / 255.0, 30.0 / 255.0, 0.16)
        } else {
            Color::from_rgba(0.0, 0.0, 0.0, 0.55)
        },
        offset: Vector::new(0.0, 24.0),
        blur_radius: 64.0,
    }
}

/// 1px ring drawn around floating layers.
pub fn floating_ring(t: &ThemeTokens) -> Color {
    if t.is_light {
        Color::from_rgba(0.0, 0.0, 0.0, 0.07)
    } else {
        Color::from_rgba(1.0, 1.0, 1.0, 0.07)
    }
}

/// Borderless tab pill: inactive transparent / `fg-3` (hover `hover` / `fg-2`), active filled
/// with the raised surface (dark) or the canvas color (light).
pub fn topbar_tab(active: bool, hovered: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let t = tokens_from_theme(theme);
        let (bg, fg) = if active {
            let fill = if t.is_light { t.bg_root } else { t.bg_surface };
            (fill, t.text_primary)
        } else if hovered {
            (t.hover, t.text_secondary)
        } else {
            (Color::TRANSPARENT, t.text_muted)
        };
        container::Style {
            background: Some(Background::Color(bg)),
            text_color: Some(fg),
            border: Border {
                radius: tab_radius(&t).into(),
                ..Border::default()
            },
            ..Default::default()
        }
    }
}

/// Pill of the vertical tab list. It sits on the canvas instead of the chrome, where the light
/// canvas color would not stand out, so the active tab uses the selection overlay.
pub fn vertical_tab(active: bool, hovered: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let mut style = topbar_tab(active, hovered)(theme);
        if active {
            style.background = Some(Background::Color(tokens_from_theme(theme).sel));
        }
        style
    }
}

/// Marca da secao ativa na barra lateral: 3px de acento colados na borda esquerda.
pub fn rail_marker(active: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let t = tokens_from_theme(theme);
        container::Style {
            background: active.then_some(Background::Color(t.accent)),
            border: Border {
                radius: iced::border::Radius {
                    top_left: 0.0,
                    top_right: 2.0,
                    bottom_right: 2.0,
                    bottom_left: 0.0,
                },
                ..Border::default()
            },
            ..Default::default()
        }
    }
}

/// Accent line that marks where a dragged tab will land.
pub fn topbar_tab_marker(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(t.accent)),
        border: Border {
            radius: 1.0.into(),
            ..Border::default()
        },
        ..Default::default()
    }
}

/// Transparent text/icon button with `hover` background (workspace switcher, `+`, search pill).
pub fn chrome_ghost_button(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens_from_theme(theme);
    let (bg, fg) = match status {
        button::Status::Hovered => (t.hover, t.text_primary),
        button::Status::Pressed => (t.sel, t.text_primary),
        button::Status::Disabled => (Color::TRANSPARENT, t.fg4),
        button::Status::Active => (Color::TRANSPARENT, t.text_muted),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: fg,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: radius::TAB.into(),
        },
        ..Default::default()
    }
}

/// Filled accent preset circle (22px).
pub fn accent_swatch(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        background: Some(Background::Color(color)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 11.0.into(),
        },
        ..Default::default()
    }
}

/// Outer ring around an accent swatch: the 3px gap plus a 2px ring form the double ring.
pub fn accent_swatch_ring(color: Color, selected: bool) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        background: None,
        border: Border {
            color: if selected { color } else { Color::TRANSPARENT },
            width: 2.0,
            radius: 16.0.into(),
        },
        ..Default::default()
    }
}

/// Button without any chrome (the content draws its own states).
pub fn bare_button(_theme: &Theme, _status: button::Status) -> button::Style {
    button::Style {
        background: None,
        ..Default::default()
    }
}

/// Small `x` inside a title-bar tab.
pub fn tab_close_button(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens_from_theme(theme);
    let (bg, fg) = match status {
        button::Status::Hovered | button::Status::Pressed => (t.sel, t.text_primary),
        _ => (Color::TRANSPARENT, t.text_muted),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: fg,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 4.0.into(),
        },
        ..Default::default()
    }
}

/// Own window controls (46x40): hover `hover`; the close button turns `err` on hover.
pub fn window_control_button(is_close: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens_from_theme(theme);
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let (bg, fg) = match (hovered, is_close) {
            (true, true) => (t.danger, Color::WHITE),
            (true, false) => (t.hover, t.text_primary),
            _ => (Color::TRANSPARENT, t.text_muted),
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: fg,
            border: Border::default(),
            ..Default::default()
        }
    }
}

/// Icon color for a window control button given its hover state.
pub fn window_control_icon_color(t: &ThemeTokens, hovered: bool, is_close: bool) -> Color {
    match (hovered, is_close) {
        (true, true) => Color::WHITE,
        (true, false) => t.text_primary,
        _ => t.text_muted,
    }
}

pub fn brand_badge(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(with_alpha(
            t.accent,
            if t.is_light { 0.12 } else { 0.16 },
        ))),
        border: Border {
            color: with_alpha(t.accent, if t.is_light { 0.30 } else { 0.38 }),
            width: 1.0,
            radius: t.radius_md().into(),
        },
        ..Default::default()
    }
}

pub fn count_pill(active: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let t = tokens_from_theme(theme);
        let bg = if active {
            with_alpha(t.accent, if t.is_light { 0.15 } else { 0.22 })
        } else {
            with_alpha(t.text_muted, if t.is_light { 0.12 } else { 0.14 })
        };
        container::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: t.radius_xs().into(),
            },
            text_color: Some(if active { t.accent } else { t.text_muted }),
            ..Default::default()
        }
    }
}

pub fn status_badge(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let t = tokens_from_theme(theme);
        let bg_alpha = if t.is_light { 0.11 } else { 0.14 };
        container::Style {
            background: Some(Background::Color(with_alpha(color, bg_alpha))),
            border: Border {
                color: with_alpha(color, if t.is_light { 0.36 } else { 0.40 }),
                width: 1.0,
                radius: t.radius_xs().into(),
            },
            text_color: Some(color),
            ..Default::default()
        }
    }
}

pub fn theme_swatch_chip(color: Color, border_color: Color) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let t = tokens_from_theme(theme);
        container::Style {
            background: Some(Background::Color(color)),
            border: Border {
                color: border_color,
                width: 1.0,
                radius: t.radius_xs().min(4.0).into(),
            },
            ..Default::default()
        }
    }
}

pub fn nav_item_button(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens_from_theme(theme);
        let (bg, border_color, border_width, text_color) = if active {
            let active_bg = match status {
                button::Status::Pressed => t.bg_surface_pressed,
                _ => t.bg_surface_pressed,
            };
            (active_bg, Color::TRANSPARENT, 1.0, t.text_primary)
        } else {
            match status {
                button::Status::Hovered => (t.bg_surface, t.border_subtle, 1.0, t.text_primary),
                button::Status::Pressed => {
                    (t.bg_surface_pressed, t.border_strong, 1.0, t.text_primary)
                }
                _ => (
                    Color::TRANSPARENT,
                    Color::TRANSPARENT,
                    1.0,
                    t.text_secondary,
                ),
            }
        };

        button::Style {
            background: Some(Background::Color(bg)),
            text_color,
            border: Border {
                color: border_color,
                width: border_width,
                radius: t.radius_sm().into(),
            },
            ..Default::default()
        }
    }
}

/// Explorer tree row: no ring, `sel` when current, `hover` on hover.
pub fn explorer_row_button(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens_from_theme(theme);
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let bg = if active {
            t.sel
        } else if hovered {
            t.hover
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: t.text_primary,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: t.radius_sm().into(),
            },
            ..Default::default()
        }
    }
}

pub fn primary_button(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens_from_theme(theme);
    let (bg, text_color) = match status {
        button::Status::Hovered => (t.accent_hover, t.on_accent),
        button::Status::Pressed => (t.accent_pressed, t.on_accent),
        button::Status::Disabled => (with_alpha(t.accent, 0.38), with_alpha(t.on_accent, 0.65)),
        button::Status::Active => (t.accent, t.on_accent),
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: t.radius_sm().into(),
        },
        ..Default::default()
    }
}

/// Discreet filled button: `sel` background, brighter on hover, radius 8.
pub fn sel_button(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens_from_theme(theme);
    let bg = match status {
        button::Status::Hovered | button::Status::Pressed => Color {
            a: (t.sel.a * 2.0).min(1.0),
            ..t.sel
        },
        _ => t.sel,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: t.text_secondary,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 8.0.into(),
        },
        ..Default::default()
    }
}

pub fn secondary_button(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens_from_theme(theme);
    let (bg, border_color, text_color) = match status {
        button::Status::Hovered => (t.bg_surface_alt, t.border_strong, t.text_primary),
        button::Status::Pressed => (t.bg_surface_pressed, t.border_active, t.text_primary),
        button::Status::Disabled => (
            with_alpha(t.bg_surface, 0.55),
            with_alpha(t.border_subtle, 0.55),
            with_alpha(t.text_muted, 0.60),
        ),
        button::Status::Active => (t.bg_surface, t.border_subtle, t.text_primary),
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color,
        border: Border {
            color: border_color,
            width: 1.0,
            radius: t.radius_sm().into(),
        },
        ..Default::default()
    }
}

pub fn choice_button(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens_from_theme(theme);
        let bg = if selected {
            match status {
                button::Status::Hovered => {
                    with_alpha(t.accent, if t.is_light { 0.16 } else { 0.24 })
                }
                button::Status::Pressed => {
                    with_alpha(t.accent, if t.is_light { 0.20 } else { 0.28 })
                }
                _ => with_alpha(t.accent, if t.is_light { 0.12 } else { 0.18 }),
            }
        } else {
            match status {
                button::Status::Hovered => t.bg_surface_alt,
                button::Status::Pressed => t.bg_surface_pressed,
                _ => t.bg_surface,
            }
        };

        let border_color = if selected {
            t.border_active
        } else {
            match status {
                button::Status::Hovered => t.border_strong,
                button::Status::Pressed => t.border_active,
                _ => t.border_subtle,
            }
        };

        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if selected {
                if t.is_light {
                    t.accent
                } else {
                    t.accent_soft
                }
            } else {
                t.text_primary
            },
            border: Border {
                color: border_color,
                width: 1.0,
                radius: t.radius_sm().into(),
            },
            ..Default::default()
        }
    }
}

pub fn danger_ghost_button(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens_from_theme(theme);
    let (bg, text_color) = match status {
        button::Status::Hovered => (with_alpha(t.danger, 0.15), t.danger),
        button::Status::Pressed => (with_alpha(t.danger, 0.24), t.danger),
        _ => (Color::TRANSPARENT, t.text_muted),
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: t.radius_xs().into(),
        },
        ..Default::default()
    }
}

pub fn command_input_style(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let t = tokens_from_theme(theme);
    let border_color = match status {
        text_input::Status::Focused => t.border_active,
        text_input::Status::Hovered => t.border_strong,
        _ => t.border_subtle,
    };

    text_input::Style {
        background: Background::Color(t.bg_input),
        border: Border {
            color: border_color,
            width: 1.0,
            radius: t.radius_sm().into(),
        },
        icon: t.text_muted,
        placeholder: t.text_muted,
        value: t.text_primary,
        selection: with_alpha(t.accent, 0.34),
    }
}

/// Campo da barra de busca do terminal: sem caixa (fundo transparente, sem borda).
pub fn terminal_search_input_style(
    theme: &Theme,
    _status: text_input::Status,
) -> text_input::Style {
    let t = tokens_from_theme(theme);
    text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: t.radius_sm().into(),
        },
        icon: t.text_muted,
        placeholder: t.text_muted,
        value: t.text_primary,
        selection: with_alpha(t.accent, 0.34),
    }
}

pub fn settings_preview_box(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(t.bg_root)),
        border: Border {
            color: t.border_subtle,
            width: 1.0,
            radius: t.radius_sm().into(),
        },
        text_color: Some(t.text_primary),
        ..Default::default()
    }
}

pub fn icon_ghost_button(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens_from_theme(theme);
    let (bg, text_color) = match status {
        button::Status::Hovered => (t.bg_surface_alt, t.text_primary),
        button::Status::Pressed => (t.bg_surface_pressed, t.text_primary),
        button::Status::Disabled => (Color::TRANSPARENT, with_alpha(t.text_muted, 0.45)),
        button::Status::Active => (Color::TRANSPARENT, t.text_muted),
    };

    button::Style {
        background: Some(Background::Color(bg)),
        text_color,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: t.radius_xs().into(),
        },
        ..Default::default()
    }
}

pub fn pane_grid_style(theme: &Theme) -> pane_grid::Style {
    let t = tokens_from_theme(theme);
    pane_grid::Style {
        hovered_region: pane_grid::Highlight {
            background: Background::Color(with_alpha(t.accent, 0.16)),
            border: Border {
                color: t.border_active,
                width: 2.0,
                radius: t.radius_xs().into(),
            },
        },
        picked_split: pane_grid::Line {
            color: t.border_active,
            width: 3.0,
        },
        hovered_split: pane_grid::Line {
            color: with_alpha(t.accent, 0.72),
            width: 2.0,
        },
    }
}

/// Borda do painel numa divisao: acento no painel em foco, linha fina nos outros.
pub fn pane_focus_ring(focused: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let t = tokens_from_theme(theme);
        container::Style {
            background: None,
            border: Border {
                color: if focused {
                    with_alpha(t.accent, 0.7)
                } else {
                    t.line
                },
                width: 1.0,
                radius: t.radius_sm().into(),
            },
            ..Default::default()
        }
    }
}

pub fn pane_content_style(focused: bool, multi_pane: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let t = tokens_from_theme(theme);
        let (border_color, border_width) = if multi_pane {
            if focused {
                (t.border_active, 1.5)
            } else {
                (t.border_subtle, 1.0)
            }
        } else {
            (Color::TRANSPARENT, 0.0)
        };

        container::Style {
            background: if t.transparent_terminal_bg {
                None
            } else {
                Some(Background::Color(t.bg_root))
            },
            border: Border {
                color: border_color,
                width: border_width,
                radius: if multi_pane {
                    t.radius_sm().into()
                } else {
                    0.0.into()
                },
            },
            text_color: Some(t.text_primary),
            ..Default::default()
        }
    }
}

pub fn pane_header_container(focused: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let t = tokens_from_theme(theme);
        let base = if focused { t.bg_surface } else { t.bg_sidebar };
        container::Style {
            background: Some(Background::Color(with_alpha(base, t.panel_surface_alpha))),
            border: Border {
                color: t.divider,
                width: 0.0,
                radius: 0.0.into(),
            },
            text_color: Some(if focused {
                t.text_primary
            } else {
                t.text_muted
            }),
            ..Default::default()
        }
    }
}

pub fn palette_backdrop(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(t.backdrop)),
        ..Default::default()
    }
}

pub fn palette_card(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(t.raised)),
        border: Border {
            color: floating_ring(&t),
            width: 1.0,
            radius: radius::PALETTE.into(),
        },
        shadow: floating_shadow(&t),
        text_color: Some(t.text_primary),
    }
}

/// Cartao do compositor de prompt: `raised`, raio 12 e anel discreto, sem sombra.
pub fn composer_card(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(t.raised)),
        border: Border {
            color: floating_ring(&t),
            width: 1.0,
            radius: radius::PALETTE.into(),
        },
        text_color: Some(t.text_primary),
        ..Default::default()
    }
}

/// Lista de sugestoes do compositor: `raised`, raio 10 e anel, igual ao cartao do editor.
/// Sem `shadow`: o blur sangrava uma faixa escura fora da borda direita no renderer por
/// software (tiny-skia); o anel `floating_ring` separa a lista do terminal.
pub fn composer_suggestions_card(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(t.raised)),
        border: Border {
            color: floating_ring(&t),
            width: 1.0,
            radius: radius::PALETTE.into(),
        },
        text_color: Some(t.text_primary),
        ..Default::default()
    }
}

pub fn settings_section_card(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(t.bg_root)),
        border: Border {
            color: t.border_subtle,
            width: 1.0,
            radius: t.radius_md().into(),
        },
        text_color: Some(t.text_primary),
        ..Default::default()
    }
}

pub fn palette_item_button(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens_from_theme(theme);
        let bg = if selected {
            with_alpha(t.accent, if t.is_light { 0.12 } else { 0.18 })
        } else {
            match status {
                button::Status::Hovered => t.bg_surface,
                button::Status::Pressed => t.bg_surface_pressed,
                _ => Color::TRANSPARENT,
            }
        };

        let border_color = if selected {
            with_alpha(t.border_active, 0.72)
        } else {
            match status {
                button::Status::Hovered => t.border_subtle,
                _ => Color::TRANSPARENT,
            }
        };

        button::Style {
            background: Some(Background::Color(bg)),
            text_color: t.text_primary,
            border: Border {
                color: border_color,
                width: 1.0,
                radius: t.radius_sm().into(),
            },
            ..Default::default()
        }
    }
}

/// Borderless search field of the Ctrl+K palette (minimal layout v2).
pub fn palette_search_input(theme: &Theme, _status: text_input::Status) -> text_input::Style {
    let t = tokens_from_theme(theme);
    text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 0.0.into(),
        },
        icon: t.text_muted,
        placeholder: t.text_muted,
        value: t.text_primary,
        selection: with_alpha(t.accent, 0.34),
    }
}

/// Flat palette row: `sel` background when active, `hover` overlay otherwise.
pub fn palette_row_button(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens_from_theme(theme);
        let bg = if selected {
            with_alpha(t.accent, 0.14)
        } else {
            match status {
                button::Status::Hovered | button::Status::Pressed => t.hover,
                _ => Color::TRANSPARENT,
            }
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: t.text_primary,
            border: Border {
                color: if selected {
                    with_alpha(t.accent, 0.32)
                } else {
                    Color::TRANSPARENT
                },
                width: if selected { 1.0 } else { 0.0 },
                radius: 8.0.into(),
            },
            ..Default::default()
        }
    }
}

pub fn shortcut_badge(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(t.bg_surface)),
        border: Border {
            color: t.border_subtle,
            width: 1.0,
            radius: t.radius_xs().into(),
        },
        text_color: Some(t.text_secondary),
        ..Default::default()
    }
}

pub fn sidebar_empty_card(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(with_alpha(
            t.bg_surface,
            if t.is_light { 0.75 } else { 0.65 },
        ))),
        border: Border {
            color: t.border_subtle,
            width: 1.0,
            radius: t.radius_sm().into(),
        },
        text_color: Some(t.text_muted),
        ..Default::default()
    }
}

pub fn mode_badge_button(color: Color) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens_from_theme(theme);
        let alpha = match status {
            button::Status::Hovered => 0.24,
            button::Status::Pressed => 0.32,
            _ => {
                if t.is_light {
                    0.11
                } else {
                    0.15
                }
            }
        };
        button::Style {
            background: Some(Background::Color(with_alpha(color, alpha))),
            text_color: color,
            border: Border {
                color: with_alpha(color, 0.45),
                width: 1.0,
                radius: t.radius_xs().into(),
            },
            ..Default::default()
        }
    }
}

/// Solid geometric circle dot for status indicators (zero emojis).
pub fn status_dot(color: Color, size: f32) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        background: Some(Background::Color(color)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: (size / 2.0).into(),
        },
        ..Default::default()
    }
}

pub fn code_editor_style(theme: &Theme, _status: text_editor::Status) -> text_editor::Style {
    let t = tokens_from_theme(theme);
    text_editor::Style {
        background: Background::Color(with_alpha(t.bg_root, t.panel_surface_alpha)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 0.0.into(),
        },
        icon: t.text_muted,
        placeholder: t.text_muted,
        value: t.text_primary,
        selection: with_alpha(t.accent, if t.is_light { 0.25 } else { 0.34 }),
    }
}

/// Editor do compositor de prompt: sem fundo nem borda, o cartao `raised` fica por fora.
pub fn composer_editor_style(theme: &Theme, status: text_editor::Status) -> text_editor::Style {
    let mut style = code_editor_style(theme, status);
    style.background = Background::Color(Color::TRANSPARENT);
    style
}

/// Transparent variant for the file editor: the current-line band is drawn underneath.
pub fn code_editor_transparent_style(
    theme: &Theme,
    status: text_editor::Status,
) -> text_editor::Style {
    let mut style = code_editor_style(theme, status);
    style.background = Background::Color(Color::TRANSPARENT);
    style
}

pub fn editor_find_bar(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(with_alpha(
            t.bg_sidebar,
            t.panel_surface_alpha,
        ))),
        border: Border {
            color: t.border_subtle,
            width: 0.0,
            radius: 0.0.into(),
        },
        text_color: Some(t.text_primary),
        ..Default::default()
    }
}

pub fn editor_root_container(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(with_alpha(
            t.bg_root,
            t.panel_surface_alpha,
        ))),
        text_color: Some(t.text_primary),
        ..Default::default()
    }
}

pub fn danger_button(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens_from_theme(theme);
    let bg = match status {
        button::Status::Hovered => with_alpha(t.danger, 0.22),
        button::Status::Pressed => with_alpha(t.danger, 0.32),
        _ => with_alpha(t.danger, 0.14),
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: t.danger,
        border: Border {
            color: with_alpha(t.danger, 0.55),
            width: 1.0,
            radius: t.radius_sm().into(),
        },
        ..Default::default()
    }
}

/// Linha de um agente na lateral. Quem espera você ganha um fundo leve; o resto do aviso fica no
/// ponto e no texto, para dois agentes esperando não virarem dois blocos amarelos.
pub fn nav_item_button_with_alert(
    active: bool,
    alert: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let calm = nav_item_button(active);
    move |theme, status| {
        let style = calm(theme, status);
        if active || !alert {
            return style;
        }
        let t = tokens_from_theme(theme);
        let strength = match status {
            button::Status::Hovered | button::Status::Pressed => 0.14,
            _ => 0.08,
        };
        button::Style {
            background: Some(Background::Color(with_alpha(t.warning, strength))),
            text_color: t.text_primary,
            ..style
        }
    }
}

pub fn agent_picker_item_button(
    selected: bool,
    available: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens_from_theme(theme);
        if !available {
            return button::Style {
                background: Some(Background::Color(with_alpha(t.bg_surface, 0.45))),
                text_color: t.text_muted,
                border: Border {
                    color: t.border_subtle,
                    width: 1.0,
                    radius: t.radius_sm().into(),
                },
                ..Default::default()
            };
        }

        let bg = if selected {
            with_alpha(t.accent, if t.is_light { 0.11 } else { 0.16 })
        } else {
            match status {
                button::Status::Hovered => t.bg_surface,
                button::Status::Pressed => t.bg_surface_pressed,
                _ => t.bg_root,
            }
        };

        let border_color = if selected {
            t.border_active
        } else {
            match status {
                button::Status::Hovered => t.border_strong,
                button::Status::Pressed => t.border_active,
                _ => t.border_subtle,
            }
        };

        button::Style {
            background: Some(Background::Color(bg)),
            text_color: t.text_primary,
            border: Border {
                color: border_color,
                width: 1.0,
                radius: t.radius_sm().into(),
            },
            ..Default::default()
        }
    }
}

/// Cartao de aviso no canto do painel: `raised`, anel discreto e sombra curta.
pub fn notice_card(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(t.raised)),
        border: Border {
            color: floating_ring(&t),
            width: 1.0,
            radius: radius::PALETTE.into(),
        },
        shadow: Shadow {
            color: if t.is_light {
                Color::from_rgba(20.0 / 255.0, 20.0 / 255.0, 30.0 / 255.0, 0.12)
            } else {
                Color::from_rgba(0.0, 0.0, 0.0, 0.45)
            },
            offset: Vector::new(0.0, 8.0),
            blur_radius: 24.0,
        },
        text_color: Some(t.text_primary),
    }
}

/// Cartão de um agente na Órbita: a borda diz se ele espera você ou está sob o mouse.
pub fn agent_map_card(border: Color) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let t = tokens_from_theme(theme);
        container::Style {
            background: Some(Background::Color(t.raised)),
            border: Border {
                color: border,
                width: 1.0,
                radius: t.radius_lg().into(),
            },
            text_color: Some(t.text_primary),
            ..Default::default()
        }
    }
}

/// Aviso recolhido numa linha: o mesmo cartão, inteiro clicável.
pub fn notice_card_line(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens_from_theme(theme);
    let card = notice_card(theme);
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: card.background,
        text_color: t.text_primary,
        border: Border {
            color: if hovered {
                t.border_strong
            } else {
                card.border.color
            },
            ..card.border
        },
        shadow: card.shadow,
    }
}

/// Quadrado com o icone do agente no cartao de aviso, tingido de aviso.
pub fn notice_card_badge(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    notice_card_badge_in(t.warning)(theme)
}

/// O mesmo quadrado de ícone, na cor do que o cartão conta.
pub fn notice_card_badge_in(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(with_alpha(color, 0.14))),
        border: Border {
            radius: radius::CONTROL.into(),
            ..Border::default()
        },
        ..Default::default()
    }
}

pub fn hex_input_style(invalid: bool) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |theme, status| {
        let t = tokens_from_theme(theme);
        let (border_color, border_width) = if invalid {
            (t.danger, 1.5)
        } else {
            let color = match status {
                text_input::Status::Focused => t.border_active,
                text_input::Status::Hovered => t.border_strong,
                _ => t.border_subtle,
            };
            (color, 1.0)
        };

        text_input::Style {
            background: Background::Color(t.bg_input),
            border: Border {
                color: border_color,
                width: border_width,
                radius: t.radius_xs().into(),
            },
            icon: t.text_muted,
            placeholder: t.text_muted,
            value: if invalid { t.danger } else { t.text_primary },
            selection: with_alpha(t.accent, 0.34),
        }
    }
}

pub fn color_swatch_button(
    swatch: Color,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens_from_theme(theme);
        let (border_color, border_width) = if active {
            (t.border_active, 2.0)
        } else {
            match status {
                button::Status::Hovered | button::Status::Pressed => (t.text_primary, 1.5),
                _ => (t.border_strong, 1.0),
            }
        };

        button::Style {
            background: Some(Background::Color(swatch)),
            text_color: t.text_primary,
            border: Border {
                color: border_color,
                width: border_width,
                radius: t.radius_xs().min(5.0).into(),
            },
            ..Default::default()
        }
    }
}

pub fn ansi_swatch_cell_button(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens_from_theme(theme);
        let bg = if selected {
            with_alpha(t.accent, if t.is_light { 0.12 } else { 0.18 })
        } else {
            match status {
                button::Status::Hovered => t.bg_surface_alt,
                button::Status::Pressed => t.bg_surface_pressed,
                _ => t.bg_surface,
            }
        };
        let border_color = if selected {
            t.border_active
        } else {
            match status {
                button::Status::Hovered => t.border_strong,
                _ => t.border_subtle,
            }
        };

        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if selected {
                t.text_primary
            } else {
                t.text_secondary
            },
            border: Border {
                color: border_color,
                width: 1.0,
                radius: t.radius_xs().into(),
            },
            ..Default::default()
        }
    }
}

pub fn theme_editor_subcard(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(t.bg_sidebar)),
        border: Border {
            color: t.border_subtle,
            width: 1.0,
            radius: t.radius_sm().into(),
        },
        text_color: Some(t.text_primary),
        ..Default::default()
    }
}

pub fn channel_slider_style(fill_color: Color) -> impl Fn(&Theme, slider::Status) -> slider::Style {
    move |theme, status| {
        let t = tokens_from_theme(theme);
        let handle_border = match status {
            slider::Status::Hovered | slider::Status::Dragged => t.text_primary,
            slider::Status::Active => t.border_strong,
        };
        let handle_bg = match status {
            slider::Status::Dragged => fill_color,
            _ => t.bg_surface,
        };

        slider::Style {
            rail: slider::Rail {
                backgrounds: (
                    Background::Color(fill_color),
                    Background::Color(t.bg_surface_alt),
                ),
                width: 4.0,
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 2.0.into(),
                },
            },
            handle: slider::Handle {
                shape: slider::HandleShape::Circle { radius: 6.5 },
                background: Background::Color(handle_bg),
                border_width: 1.5,
                border_color: handle_border,
            },
        }
    }
}

/// Welcome screen row: no fills by default, `sel` when keyboard-focused, `hover` on pointer hover.
pub fn welcome_row_button(focused: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens_from_theme(theme);
        let bg = if focused {
            t.sel
        } else {
            match status {
                button::Status::Hovered => t.hover,
                button::Status::Pressed => t.sel,
                _ => Color::TRANSPARENT,
            }
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: t.text_primary,
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 8.0.into(),
            },
            ..Default::default()
        }
    }
}

// ---- Settings (minimal layout v2, DESIGN-MINIMAL 4.8) ----

/// Text-only vertical navigation item: current item `sel` (radius 8), others `fg-3`.
pub fn settings_nav_button(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens_from_theme(theme);
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let bg = if active {
            Some(Background::Color(with_alpha(t.accent, 0.14)))
        } else if hovered {
            Some(Background::Color(t.hover))
        } else {
            None
        };
        button::Style {
            background: bg,
            text_color: if active || hovered {
                t.text_primary
            } else {
                t.text_muted
            },
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 8.0.into(),
            },
            ..Default::default()
        }
    }
}

/// Theme thumbnail frame: 2px accent ring when selected, 1px `line` otherwise.
pub fn settings_theme_thumb(
    fill: Color,
    ring: Color,
    selected: bool,
    line: Color,
) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        background: Some(Background::Color(fill)),
        border: Border {
            color: if selected { ring } else { line },
            width: if selected { 2.0 } else { 1.0 },
            radius: 8.0.into(),
        },
        ..Default::default()
    }
}

/// Plain filled block used to draw the "text lines" inside a theme thumbnail.
pub fn settings_thumb_block(color: Color, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_theme| container::Style {
        background: Some(Background::Color(color)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: radius.into(),
        },
        ..Default::default()
    }
}

/// Borderless control (`sel` background) used by pick lists and steppers.
pub fn settings_pick_list(
    theme: &Theme,
    status: iced::widget::pick_list::Status,
) -> iced::widget::pick_list::Style {
    let t = tokens_from_theme(theme);
    let hovered = !matches!(status, iced::widget::pick_list::Status::Active);
    iced::widget::pick_list::Style {
        text_color: t.text_primary,
        placeholder_color: t.text_muted,
        handle_color: t.text_muted,
        background: Background::Color(t.bg_surface),
        border: Border {
            color: if hovered {
                with_alpha(t.accent, 0.6)
            } else {
                t.line2
            },
            width: 1.0,
            radius: 8.0.into(),
        },
    }
}

pub fn settings_pick_menu(theme: &Theme) -> iced::overlay::menu::Style {
    let t = tokens_from_theme(theme);
    iced::overlay::menu::Style {
        background: Background::Color(t.raised),
        border: Border {
            color: t.line2,
            width: 1.0,
            radius: 8.0.into(),
        },
        text_color: t.text_primary,
        selected_text_color: t.text_primary,
        selected_background: Background::Color(t.sel),
    }
}

/// Small borderless stepper button (`sel` background, radius 8).
pub fn settings_stepper_button(theme: &Theme, status: button::Status) -> button::Style {
    let t = tokens_from_theme(theme);
    let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: Some(Background::Color(if hovered {
            t.hover
        } else {
            t.bg_surface
        })),
        text_color: match status {
            button::Status::Disabled => t.fg4,
            _ => t.text_primary,
        },
        border: Border {
            color: if hovered {
                with_alpha(t.accent, 0.6)
            } else {
                t.line2
            },
            width: 1.0,
            radius: 8.0.into(),
        },
        ..Default::default()
    }
}

/// Ghost text action (no chrome, `fg-3` turning `fg` on hover).
pub fn settings_text_action(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens_from_theme(theme);
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: if hovered {
                Some(Background::Color(t.hover))
            } else {
                None
            },
            text_color: if active {
                t.accent
            } else if hovered {
                t.text_primary
            } else {
                t.text_muted
            },
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 6.0.into(),
            },
            ..Default::default()
        }
    }
}

/// Segmented control track (`sel` background, no border).
pub fn settings_segment_track(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(t.sel)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 8.0.into(),
        },
        ..Default::default()
    }
}

/// Segment inside [`settings_segment_track`]: the active one sits on an elevated `bg`.
pub fn settings_segment_button(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens_from_theme(theme);
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: if active {
                Some(Background::Color(t.bg_root))
            } else if hovered {
                Some(Background::Color(t.hover))
            } else {
                None
            },
            text_color: if active || hovered {
                t.text_primary
            } else {
                t.text_muted
            },
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 6.0.into(),
            },
            ..Default::default()
        }
    }
}

/// Row slider: `line-2` track, accent fill, white handle.
pub fn settings_row_slider(accent: Color) -> impl Fn(&Theme, slider::Status) -> slider::Style {
    move |theme, _status| {
        let t = tokens_from_theme(theme);
        slider::Style {
            rail: slider::Rail {
                backgrounds: (Background::Color(accent), Background::Color(t.line2)),
                width: 3.0,
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 2.0.into(),
                },
            },
            handle: slider::Handle {
                shape: slider::HandleShape::Circle { radius: 6.5 },
                background: Background::Color(Color::WHITE),
                border_width: 0.0,
                border_color: Color::TRANSPARENT,
            },
        }
    }
}

/// Colored bar next to a step in the trace flow detail view.
pub fn flow_kind_bar(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(color)),
        border: Border {
            radius: 2.0.into(),
            ..Border::default()
        },
        ..Default::default()
    }
}

/// Flow command card (`raised` fill, 1px `line2` border, 12px radius).
pub fn flow_command_card(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(t.raised)),
        border: Border {
            color: t.line2,
            width: 1.0,
            radius: 12.0.into(),
        },
        ..Default::default()
    }
}

/// Frameless text input embedded inside [`flow_command_card`].
pub fn flow_command_input(theme: &Theme, _status: text_input::Status) -> text_input::Style {
    let t = tokens_from_theme(theme);
    text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 0.0.into(),
        },
        icon: t.text_muted,
        placeholder: t.text_muted,
        value: t.text_primary,
        selection: t.accent_tint,
    }
}

/// Workflow preset button in the Flow command card row 2.
pub fn flow_preset_button(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens_from_theme(theme);
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: if active {
                Some(Background::Color(t.accent_tint))
            } else if hovered {
                Some(Background::Color(t.hover))
            } else {
                None
            },
            text_color: if active {
                t.accent
            } else if hovered {
                t.text_primary
            } else {
                t.text_secondary
            },
            border: Border {
                color: Color::TRANSPARENT,
                width: 0.0,
                radius: 8.0.into(),
            },
            ..Default::default()
        }
    }
}

/// Attention / approval card inside the Flow Economy inspector (`warning` 10% tint).
pub fn flow_ask_card(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(with_alpha(t.warning, 0.10))),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 12.0.into(),
        },
        ..Default::default()
    }
}

/// Monospace command box inside [`flow_ask_card`].
pub fn flow_code_box(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(t.bg_root)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 8.0.into(),
        },
        ..Default::default()
    }
}

/// 28x28 rounded brand container (`sel` background, 8px radius).
pub fn flow_brand_badge(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(t.sel)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 8.0.into(),
        },
        ..Default::default()
    }
}

/// Progress bar track (`sel`, 3px radius).
pub fn flow_progress_track(theme: &Theme) -> container::Style {
    let t = tokens_from_theme(theme);
    container::Style {
        background: Some(Background::Color(t.sel)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 3.0.into(),
        },
        ..Default::default()
    }
}

/// Progress bar fill (`color`, 3px radius).
pub fn flow_progress_fill(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(color)),
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 3.0.into(),
        },
        ..Default::default()
    }
}

/// Interactive card on the Flow overview canvas (open agent or recent run).
pub fn flow_overview_card(accent_border: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = tokens_from_theme(theme);
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if hovered {
                t.bg_surface_alt
            } else {
                t.raised
            })),
            text_color: t.text_primary,
            border: Border {
                color: if accent_border || hovered {
                    t.accent
                } else {
                    t.line2
                },
                width: 1.0,
                radius: 12.0.into(),
            },
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_core::ThemeCatalog;

    fn relative_luminance(c: Color) -> f32 {
        fn channel(v: f32) -> f32 {
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * channel(c.r) + 0.7152 * channel(c.g) + 0.0722 * channel(c.b)
    }

    fn contrast_ratio(a: Color, b: Color) -> f32 {
        let la = relative_luminance(a);
        let lb = relative_luminance(b);
        let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn dark_and_light_tokens_meet_minimum_readability_targets() {
        for (name, t) in [("dark", DARK), ("light", LIGHT)] {
            let primary_root = contrast_ratio(t.text_primary, t.bg_root);
            assert!(
                primary_root >= 12.0,
                "{name}: text_primary on bg_root contrast {primary_root:.2} < 12.0"
            );

            let primary_sidebar = contrast_ratio(t.text_primary, t.bg_sidebar);
            assert!(
                primary_sidebar >= 10.0,
                "{name}: text_primary on bg_sidebar contrast {primary_sidebar:.2} < 10.0"
            );

            // WCAG AA (4.5:1) for secondary and muted text on every background they sit on.
            for (bg_name, bg) in [
                ("bg_root", t.bg_root),
                ("bg_chrome", t.bg_chrome),
                ("bg_surface", t.bg_surface),
                ("bg_input", t.bg_input),
            ] {
                for (text_name, text) in [
                    ("text_secondary", t.text_secondary),
                    ("text_muted", t.text_muted),
                ] {
                    let ratio = contrast_ratio(text, bg);
                    assert!(
                        ratio >= 4.5,
                        "{name}: {text_name} on {bg_name} contrast {ratio:.2} < 4.5"
                    );
                }
            }

            let accent_btn = contrast_ratio(t.on_accent, t.accent);
            assert!(
                accent_btn >= 3.8,
                "{name}: on_accent on accent contrast {accent_btn:.2} < 3.8"
            );

            let warn_btn = contrast_ratio(t.on_warning, t.warning);
            assert!(
                warn_btn >= 4.2,
                "{name}: on_warning on warning contrast {warn_btn:.2} < 4.2"
            );
        }
    }

    #[test]
    fn shell_radii_follow_the_theme_and_stay_capped() {
        for (base, panel, tab) in [
            (0.0, 0.0, 0.0),
            (3.0, 6.0, 7.0),
            (6.0, 12.0, 14.0),
            (16.0, 12.0, 14.0),
        ] {
            let t = ThemeTokens {
                radius_base: base,
                ..DARK
            };
            assert_eq!(panel_radius(&t), panel, "panel at {base}");
            assert_eq!(tab_radius(&t), tab, "tab at {base}");
        }
    }

    #[test]
    fn fallback_tokens_match_the_builtin_themes() {
        let catalog = ThemeCatalog::builtins_only();
        for (id, fallback) in [("orbit-dark", DARK), ("orbit-light", LIGHT)] {
            let resolved = ThemeTokens::from_resolved(catalog.find(id).unwrap());
            assert_eq!(resolved, fallback, "{id}");
        }
    }

    #[test]
    fn custom_themes_round_trip_through_iced_theme_registry_including_radius_and_font() {
        let catalog = ThemeCatalog::builtins_only();

        let nordic = catalog.find("nordic-frost").unwrap();
        let nordic_tokens = ThemeTokens::from_resolved(nordic);
        let nordic_theme = orbit_theme_from_tokens(&nordic.id, nordic_tokens);
        assert_eq!(tokens_from_theme(&nordic_theme), nordic_tokens);

        let gruv = catalog.find("warm-gruv").unwrap();
        let mut gruv_tokens = ThemeTokens::from_resolved(gruv);
        gruv_tokens.radius_base = 12.0;
        gruv_tokens.ui_font_family = resolve_ui_font_family("DejaVu Sans");
        let gruv_theme = orbit_theme_from_tokens(&gruv.id, gruv_tokens);
        let resolved = tokens_from_theme(&gruv_theme);
        assert_eq!(resolved, gruv_tokens);
        assert_eq!(resolved.radius_sm(), 12.0);
        assert_eq!(resolved.radius_lg(), 24.0);
        assert_eq!(resolved.ui_font_family, Family::Name("DejaVu Sans"));

        // Styles must reflect the custom theme's dynamic radius and colors
        let card = palette_card(&gruv_theme);
        assert_eq!(card.border.radius, radius::PALETTE.into());
        assert_eq!(card.background, Some(Background::Color(gruv_tokens.raised)));
    }

    #[test]
    fn hot_reload_updates_theme_registry_tokens_radius_font_and_terminal_ansi_palette() {
        let dir = std::env::temp_dir().join(format!("orbit-hot-reload-e2e-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let catalog_v1 = ThemeCatalog::load_or_seed(&dir);
        let mut watcher = orbit_core::ThemeWatcher::new(&dir);
        assert!(!watcher.poll());

        let dark_v1 = catalog_v1.resolve_or_default("orbit-dark");
        let tokens_v1 = ThemeTokens::from_resolved(dark_v1);
        let iced_v1 = orbit_theme_from_tokens(&dark_v1.id, tokens_v1);

        // Simulate user editing orbit-dark.toml on disk: new bg, accent, ANSI red, UI font & radius
        let path = dir.join("orbit-dark.toml");
        let raw = std::fs::read_to_string(&path).expect("seeded orbit-dark.toml");
        let updated = raw
            .replace("font = \"Inter\"", "font = \"DejaVu Sans\"")
            .replace("radius = 6.0", "radius = 11.0")
            .replace("bg = \"#111216\"", "bg = \"#11151f\"")
            .replace("base = \"#8b9dff\"", "base = \"#22c55e\"")
            .replace("red = \"#f2616d\"", "red = \"#ef4444\"");
        std::fs::write(&path, updated).expect("write modified toml");

        assert!(watcher.poll(), "watcher must detect edited toml");

        let catalog_v2 = ThemeCatalog::load_from_dir(&dir);
        assert!(catalog_v2.errors().is_empty());
        let dark_v2 = catalog_v2.resolve_or_default("orbit-dark");
        let tokens_v2 = ThemeTokens::from_resolved(dark_v2);
        let iced_v2 = orbit_theme_from_tokens(&dark_v2.id, tokens_v2);

        let resolved_v2 = tokens_from_theme(&iced_v2);
        assert_ne!(tokens_from_theme(&iced_v1), resolved_v2);
        assert_eq!(resolved_v2.radius_sm(), 11.0);
        assert_eq!(resolved_v2.ui_font_family, Family::Name("DejaVu Sans"));
        assert_eq!(resolved_v2.bg_root, hex_to_color(HexColor::rgb(17, 21, 31)));
        assert_eq!(resolved_v2.accent, hex_to_color(HexColor::rgb(34, 197, 94)));
        assert_eq!(
            resolved_v2.terminal_palette.ansi_16[1],
            orbit_term::Rgb {
                r: 239,
                g: 68,
                b: 68,
            }
        );

        let appearance = crate::terminal::TerminalAppearance::from_config_and_tokens(
            &orbit_core::AppConfig::default(),
            resolved_v2,
        );
        assert_eq!(
            appearance.palette().ansi_16[1],
            orbit_term::Rgb {
                r: 239,
                g: 68,
                b: 68,
            }
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tokens_fingerprint_tracks_border_and_terminal_ansi_edits() {
        let catalog = ThemeCatalog::builtins_only();
        let dark = catalog.find("orbit-dark").unwrap();
        let base_tokens = ThemeTokens::from_resolved(dark);
        let base_theme = orbit_theme_from_tokens(&dark.id, base_tokens);

        let mut border_tokens = base_tokens;
        border_tokens.border_subtle = hex_to_color(HexColor::rgb(200, 100, 50));
        let border_theme = orbit_theme_from_tokens(&dark.id, border_tokens);
        assert_ne!(base_theme.to_string(), border_theme.to_string());
        assert_eq!(tokens_from_theme(&border_theme), border_tokens);

        let mut ansi_tokens = base_tokens;
        ansi_tokens.terminal_palette.ansi_16[1] = orbit_term::Rgb {
            r: 10,
            g: 200,
            b: 90,
        };
        let ansi_theme = orbit_theme_from_tokens(&dark.id, ansi_tokens);
        assert_ne!(base_theme.to_string(), ansi_theme.to_string());
        assert_eq!(tokens_from_theme(&ansi_theme), ansi_tokens);
    }

    #[test]
    fn background_effects_control_terminal_transparency_and_window_panel_alpha() {
        let catalog = ThemeCatalog::builtins_only();
        let dark = catalog.find("orbit-dark").unwrap();
        let base = ThemeTokens::from_resolved(dark);
        let solid_theme = orbit_theme_from_tokens(&dark.id, base);
        assert!(pane_content_style(true, false)(&solid_theme)
            .background
            .is_some());

        // Terminal scope: panes become transparent while the panel stays opaque.
        let term_tokens = base.with_background_effects(true, BackgroundScope::Terminal, 0.70);
        let term_theme = orbit_theme_from_tokens(&dark.id, term_tokens);
        assert!(pane_content_style(true, false)(&term_theme)
            .background
            .is_none());
        let Some(Background::Color(term_panel)) = content_panel(&term_theme).background else {
            panic!("content panel should have background color");
        };
        assert!((term_panel.a - 1.0).abs() < 0.001);

        // Window scope: terminal panes and the single content panel become translucent.
        let win_tokens = base.with_background_effects(true, BackgroundScope::Window, 0.50);
        let win_theme = orbit_theme_from_tokens(&dark.id, win_tokens);
        assert_ne!(term_theme.to_string(), win_theme.to_string());
        assert!(pane_content_style(true, false)(&win_theme)
            .background
            .is_none());
        let Some(Background::Color(win_panel)) = content_panel(&win_theme).background else {
            panic!("content panel should have translucent background color");
        };
        assert!(win_panel.a < 0.90 && win_panel.a > 0.35);
    }

    #[test]
    fn embedded_inter_fonts_are_valid_truetype_binaries() {
        for (label, bytes) in [
            ("Inter-Regular", INTER_REGULAR),
            ("Inter-Medium", INTER_MEDIUM),
            ("Inter-SemiBold", INTER_SEMIBOLD),
            ("Inter-Bold", INTER_BOLD),
        ] {
            assert!(bytes.len() > 100_000, "{label} looks truncated");
            // Standard TrueType sfnt version header (0x00010000)
            assert_eq!(&bytes[..4], &[0x00, 0x01, 0x00, 0x00], "{label} header");
        }
    }

    /// Text sizes written as literals (`.size(12)`) must be steps of
    /// `type_scale`, so screens don't drift back to near-identical sizes.
    #[test]
    fn text_sizes_stay_on_the_scale() {
        fn visit(dir: &std::path::Path, bad: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).expect("read src dir") {
                let path = entry.expect("dir entry").path();
                if path.is_dir() {
                    visit(&path, bad);
                    continue;
                }
                if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                    continue;
                }
                let source = std::fs::read_to_string(&path).expect("read source");
                for (line_no, line) in source.lines().enumerate() {
                    let mut rest = line;
                    while let Some(at) = rest.find(".size(") {
                        rest = &rest[at + ".size(".len()..];
                        let arg: String = rest
                            .chars()
                            .take_while(|c| c.is_ascii_digit() || *c == '.')
                            .collect();
                        if arg.is_empty() || !rest[arg.len()..].starts_with(')') {
                            continue;
                        }
                        let value: f32 = arg.parse().expect("numeric size");
                        if !super::type_scale::ALL.contains(&value) {
                            bad.push(format!("{}:{} .size({arg})", path.display(), line_no + 1));
                        }
                    }
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut bad = Vec::new();
        visit(&src, &mut bad);
        assert!(
            bad.is_empty(),
            "sizes off the type scale:\n{}",
            bad.join("\n")
        );
    }
}
