use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use serde::{de, Deserialize, Deserializer, Serialize, Serializer};

use crate::storage::atomic_write;

/// Default UI font family used when a theme omits `[ui].font`.
pub const DEFAULT_UI_FONT_FAMILY: &str = "Inter";

/// Default base corner radius (in logical pixels) used when a theme omits `[ui].radius`.
pub const DEFAULT_THEME_RADIUS: f32 = 6.0;
pub const MIN_THEME_RADIUS: f32 = 0.0;
pub const MAX_THEME_RADIUS: f32 = 16.0;

/// Built-in default theme identifier.
pub const DEFAULT_THEME_ID: &str = "orbit-dark";
/// Reserved selection id: follow the OS light/dark preference.
pub const SYSTEM_THEME_ID: &str = "system";
pub const LIGHT_THEME_ID: &str = "orbit-light";

pub const AURORA_THEME_ID: &str = "orbit-aurora";

/// Ordered IDs of the 7 built-in themes shipped with Orbit.
pub const BUILTIN_THEME_IDS: &[&str] = &[
    "orbit-dark",
    "orbit-aurora",
    "orbit-light",
    "nordic-frost",
    "midnight-plum",
    "solar-dusk",
    "warm-gruv",
];

/// RGBA color represented as 8-bit channels and serialized as `#rrggbb` or `#rrggbbaa`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HexColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl HexColor {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Parse `#rrggbb` or `#rrggbbaa` (leading `#` required, case-insensitive).
    pub fn parse_hex(raw: &str) -> Result<Self, String> {
        let s = raw.trim();
        let hex = s
            .strip_prefix('#')
            .ok_or_else(|| format!("expected hex color starting with '#', got '{raw}'"))?;

        match hex.len() {
            6 => {
                let r = parse_hex_byte(&hex[0..2], raw)?;
                let g = parse_hex_byte(&hex[2..4], raw)?;
                let b = parse_hex_byte(&hex[4..6], raw)?;
                Ok(Self::rgb(r, g, b))
            }
            8 => {
                let r = parse_hex_byte(&hex[0..2], raw)?;
                let g = parse_hex_byte(&hex[2..4], raw)?;
                let b = parse_hex_byte(&hex[4..6], raw)?;
                let a = parse_hex_byte(&hex[6..8], raw)?;
                Ok(Self::rgba(r, g, b, a))
            }
            _ => Err(format!(
                "expected #rrggbb or #rrggbbaa hex color, got '{raw}'"
            )),
        }
    }

    /// Format as lowercase `#rrggbb` (when opaque) or `#rrggbbaa` (when translucent).
    pub fn to_hex(self) -> String {
        if self.a == 255 {
            format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
        } else {
            format!("#{:02x}{:02x}{:02x}{:02x}", self.r, self.g, self.b, self.a)
        }
    }

    pub fn with_alpha(self, alpha: f32) -> Self {
        let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        Self { a, ..self }
    }

    /// Linearly blend `self` toward `other` by `t` in `0.0..=1.0`.
    pub fn blend(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let inv = 1.0 - t;
        Self {
            r: (f32::from(self.r) * inv + f32::from(other.r) * t).round() as u8,
            g: (f32::from(self.g) * inv + f32::from(other.g) * t).round() as u8,
            b: (f32::from(self.b) * inv + f32::from(other.b) * t).round() as u8,
            a: (f32::from(self.a) * inv + f32::from(other.a) * t).round() as u8,
        }
    }

    /// WCAG 2.1 relative luminance in `0.0..=1.0`.
    pub fn relative_luminance(self) -> f32 {
        fn channel(v: u8) -> f32 {
            let s = f32::from(v) / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * channel(self.r) + 0.7152 * channel(self.g) + 0.0722 * channel(self.b)
    }

    /// WCAG 2.1 contrast ratio against `other` (`1.0..=21.0`).
    pub fn contrast_ratio(self, other: Self) -> f32 {
        let la = self.relative_luminance();
        let lb = other.relative_luminance();
        let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// Perceived brightness (Rec. 709 luma in `0.0..=1.0`).
    pub fn luma(self) -> f32 {
        (0.2126 * f32::from(self.r) + 0.7152 * f32::from(self.g) + 0.0722 * f32::from(self.b))
            / 255.0
    }

    /// Pick the highest-contrast foreground (`#ffffff` or `dark_ink`) against this color.
    pub fn best_on_color(self, dark_ink: Self) -> Self {
        let white = Self::rgb(255, 255, 255);
        if self.contrast_ratio(white) >= self.contrast_ratio(dark_ink) {
            white
        } else {
            dark_ink
        }
    }

    /// Convert RGB channels to `(hue_deg 0..=360, saturation 0..=1, lightness 0..=1)`.
    pub fn to_hsl(self) -> (f32, f32, f32) {
        let r = f32::from(self.r) / 255.0;
        let g = f32::from(self.g) / 255.0;
        let b = f32::from(self.b) / 255.0;

        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;
        let l = (max + min) * 0.5;

        if delta <= 1e-6 {
            return (0.0, 0.0, l);
        }

        let s = delta / (1.0 - (2.0 * l - 1.0).abs()).max(1e-6);
        let mut h = if (max - r).abs() <= 1e-6 {
            60.0 * (((g - b) / delta) % 6.0)
        } else if (max - g).abs() <= 1e-6 {
            60.0 * (((b - r) / delta) + 2.0)
        } else {
            60.0 * (((r - g) / delta) + 4.0)
        };
        if h < 0.0 {
            h += 360.0;
        }
        (h.clamp(0.0, 360.0), s.clamp(0.0, 1.0), l.clamp(0.0, 1.0))
    }

    /// Build an opaque color from `(hue_deg 0..=360, saturation 0..=1, lightness 0..=1)`.
    pub fn from_hsl(h: f32, s: f32, l: f32) -> Self {
        Self::from_hsla(h, s, l, 255)
    }

    /// Build a color from `(hue_deg 0..=360, saturation 0..=1, lightness 0..=1, alpha 0..=255)`.
    pub fn from_hsla(h: f32, s: f32, l: f32, a: u8) -> Self {
        let h = h.rem_euclid(360.0);
        let s = s.clamp(0.0, 1.0);
        let l = l.clamp(0.0, 1.0);

        let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
        let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
        let m = l - c * 0.5;

        let (r1, g1, b1) = if h < 60.0 {
            (c, x, 0.0)
        } else if h < 120.0 {
            (x, c, 0.0)
        } else if h < 180.0 {
            (0.0, c, x)
        } else if h < 240.0 {
            (0.0, x, c)
        } else if h < 300.0 {
            (x, 0.0, c)
        } else {
            (c, 0.0, x)
        };

        let to_u8 = |v: f32| ((v + m).clamp(0.0, 1.0) * 255.0).round() as u8;
        Self::rgba(to_u8(r1), to_u8(g1), to_u8(b1), a)
    }
}

fn parse_hex_byte(pair: &str, original: &str) -> Result<u8, String> {
    u8::from_str_radix(pair, 16).map_err(|_| format!("invalid hex digits in color '{original}'"))
}

impl fmt::Display for HexColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl Serialize for HexColor {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for HexColor {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        HexColor::parse_hex(&raw).map_err(de::Error::custom)
    }
}

/// Persisted theme selection stored in `config.toml` (supports legacy `"dark"`/`"light"`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThemeSelection(String);

impl ThemeSelection {
    pub fn new(raw: impl AsRef<str>) -> Self {
        Self(normalize_theme_id(raw.as_ref()))
    }

    pub fn dark() -> Self {
        Self(DEFAULT_THEME_ID.to_string())
    }

    pub fn light() -> Self {
        Self(LIGHT_THEME_ID.to_string())
    }

    pub fn system() -> Self {
        Self(SYSTEM_THEME_ID.to_string())
    }

    pub fn is_system(&self) -> bool {
        self.0 == SYSTEM_THEME_ID
    }

    /// Concrete catalog theme id: maps `system` to light/dark by the OS preference.
    pub fn resolved_id(&self, os_dark: bool) -> &str {
        if self.is_system() {
            if os_dark {
                DEFAULT_THEME_ID
            } else {
                LIGHT_THEME_ID
            }
        } else {
            &self.0
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn sanitized(self) -> Self {
        Self(normalize_theme_id(&self.0))
    }
}

impl Default for ThemeSelection {
    fn default() -> Self {
        Self::dark()
    }
}

impl fmt::Display for ThemeSelection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for ThemeSelection {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for ThemeSelection {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<crate::ThemeMode> for ThemeSelection {
    fn from(mode: crate::ThemeMode) -> Self {
        match mode {
            crate::ThemeMode::Dark => Self::dark(),
            crate::ThemeMode::Light => Self::light(),
        }
    }
}

impl Serialize for ThemeSelection {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ThemeSelection {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Ok(Self::new(raw))
    }
}

/// Normalize a theme identifier or legacy name (`"dark"`, `"light"`, `"Orbit Dark"`) to a slug.
pub fn normalize_theme_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return DEFAULT_THEME_ID.to_string();
    }

    let lowered = trimmed.to_ascii_lowercase();
    match lowered.as_str() {
        "dark" | "orbit-dark" | "orbit dark" | "escuro" | "orbit-obsidian" | "orbit obsidian" => {
            return DEFAULT_THEME_ID.to_string()
        }
        "light" | "orbit-light" | "orbit light" | "claro" | "orbit-paper" | "orbit paper" => {
            return LIGHT_THEME_ID.to_string()
        }
        "system" | "sistema" => return SYSTEM_THEME_ID.to_string(),
        _ => {}
    }

    let mut slug = String::with_capacity(lowered.len());
    let mut prev_dash = false;
    for ch in lowered.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
            prev_dash = false;
        } else if matches!(ch, '-' | '_' | ' ') && !slug.is_empty() && !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }

    if slug.is_empty() {
        DEFAULT_THEME_ID.to_string()
    } else {
        slug
    }
}

/// Light/dark appearance hint in a theme TOML file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeAppearance {
    Dark,
    Light,
}

/// `[ui]` section in a theme TOML file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeUiConfig {
    /// Optional UI font family (defaults to `"Inter"` when omitted or blank).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    /// Base corner radius in logical pixels (defaults to `6.0`, clamped to `0.0..=16.0`).
    pub radius: f32,
}

impl Default for ThemeUiConfig {
    fn default() -> Self {
        Self {
            font: Some(DEFAULT_UI_FONT_FAMILY.to_string()),
            radius: DEFAULT_THEME_RADIUS,
        }
    }
}

/// `[colors]` section in a theme TOML file: background and surface tokens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeColorsConfig {
    pub bg: HexColor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chrome: Option<HexColor>,
    pub sidebar: HexColor,
    pub surface: HexColor,
    pub surface_alt: HexColor,
    pub input: HexColor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surface_pressed: Option<HexColor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub divider: Option<HexColor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_subtle: Option<HexColor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_strong: Option<HexColor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_active: Option<HexColor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backdrop: Option<HexColor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<HexColor>,
}

/// `[text]` section in a theme TOML file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeTextConfig {
    pub primary: HexColor,
    pub secondary: HexColor,
    pub muted: HexColor,
}

/// `[accent]` section in a theme TOML file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeAccentConfig {
    pub base: HexColor,
    pub hover: HexColor,
    pub pressed: HexColor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soft: Option<HexColor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_accent: Option<HexColor>,
}

/// Optional `[semantic]` overrides in a theme TOML file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeSemanticConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub success: Option<HexColor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub danger: Option<HexColor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<HexColor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning_hover: Option<HexColor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning_pressed: Option<HexColor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_warning: Option<HexColor>,
}

/// Optional `[terminal]` overrides in a theme TOML file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeTerminalConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bg: Option<HexColor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fg: Option<HexColor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<HexColor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection_bg: Option<HexColor>,
}

/// `[ansi]` section in a theme TOML file: complete 16-color ANSI terminal palette.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeAnsiConfig {
    pub black: HexColor,
    pub red: HexColor,
    pub green: HexColor,
    pub yellow: HexColor,
    pub blue: HexColor,
    pub magenta: HexColor,
    pub cyan: HexColor,
    pub white: HexColor,
    pub bright_black: HexColor,
    pub bright_red: HexColor,
    pub bright_green: HexColor,
    pub bright_yellow: HexColor,
    pub bright_blue: HexColor,
    pub bright_magenta: HexColor,
    pub bright_cyan: HexColor,
    pub bright_white: HexColor,
}

impl ThemeAnsiConfig {
    pub fn as_array(&self) -> [HexColor; 16] {
        [
            self.black,
            self.red,
            self.green,
            self.yellow,
            self.blue,
            self.magenta,
            self.cyan,
            self.white,
            self.bright_black,
            self.bright_red,
            self.bright_green,
            self.bright_yellow,
            self.bright_blue,
            self.bright_magenta,
            self.bright_cyan,
            self.bright_white,
        ]
    }
}

/// Root TOML schema for an Orbit theme file (`themes/<id>.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThemeFile {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appearance: Option<ThemeAppearance>,
    #[serde(default)]
    pub ui: ThemeUiConfig,
    pub colors: ThemeColorsConfig,
    pub text: ThemeTextConfig,
    pub accent: ThemeAccentConfig,
    #[serde(default)]
    pub semantic: ThemeSemanticConfig,
    #[serde(default)]
    pub terminal: ThemeTerminalConfig,
    pub ansi: ThemeAnsiConfig,
}

impl ThemeFile {
    /// Parse a theme definition from TOML text.
    pub fn from_toml_str(raw: &str) -> Result<Self, String> {
        let parsed: Self = toml::from_str(raw).map_err(|err| err.to_string())?;
        if parsed.name.trim().is_empty() {
            return Err("theme 'name' must not be empty".to_string());
        }
        Ok(parsed)
    }

    /// Serialize this theme to documented, pretty-printed TOML.
    pub fn to_documented_toml(&self) -> Result<String, String> {
        let body = toml::to_string_pretty(self).map_err(|err| err.to_string())?;
        Ok(format!(
            "# Orbit custom theme definition\n\
             # Edit and save this file to hot-reload live in Orbit.\n\
             # Colors accept #rrggbb or #rrggbbaa hex values.\n\n{body}"
        ))
    }

    /// Reconstruct a complete [`ThemeFile`] from a [`ResolvedTheme`] snapshot.
    pub fn from_resolved(resolved: &ResolvedTheme) -> Self {
        Self {
            name: resolved.name.clone(),
            appearance: Some(if resolved.is_light {
                ThemeAppearance::Light
            } else {
                ThemeAppearance::Dark
            }),
            ui: ThemeUiConfig {
                font: Some(resolved.ui_font.clone()),
                radius: resolved.radius_base,
            },
            colors: ThemeColorsConfig {
                bg: resolved.bg_root,
                chrome: Some(resolved.bg_chrome),
                sidebar: resolved.bg_sidebar,
                surface: resolved.bg_surface,
                surface_alt: resolved.bg_surface_alt,
                input: resolved.bg_input,
                surface_pressed: Some(resolved.bg_surface_pressed),
                divider: Some(resolved.divider),
                border_subtle: Some(resolved.border_subtle),
                border_strong: Some(resolved.border_strong),
                border_active: Some(resolved.border_active),
                backdrop: Some(resolved.backdrop),
                shadow: Some(resolved.shadow),
            },
            text: ThemeTextConfig {
                primary: resolved.text_primary,
                secondary: resolved.text_secondary,
                muted: resolved.text_muted,
            },
            accent: ThemeAccentConfig {
                base: resolved.accent,
                hover: resolved.accent_hover,
                pressed: resolved.accent_pressed,
                soft: Some(resolved.accent_soft),
                on_accent: Some(resolved.on_accent),
            },
            semantic: ThemeSemanticConfig {
                success: Some(resolved.success),
                danger: Some(resolved.danger),
                warning: Some(resolved.warning),
                warning_hover: Some(resolved.warning_hover),
                warning_pressed: Some(resolved.warning_pressed),
                on_warning: Some(resolved.on_warning),
            },
            terminal: ThemeTerminalConfig {
                bg: Some(resolved.terminal_bg),
                fg: Some(resolved.terminal_fg),
                cursor: Some(resolved.terminal_cursor),
                selection_bg: Some(resolved.terminal_selection_bg),
            },
            ansi: ThemeAnsiConfig {
                black: resolved.ansi_16[0],
                red: resolved.ansi_16[1],
                green: resolved.ansi_16[2],
                yellow: resolved.ansi_16[3],
                blue: resolved.ansi_16[4],
                magenta: resolved.ansi_16[5],
                cyan: resolved.ansi_16[6],
                white: resolved.ansi_16[7],
                bright_black: resolved.ansi_16[8],
                bright_red: resolved.ansi_16[9],
                bright_green: resolved.ansi_16[10],
                bright_yellow: resolved.ansi_16[11],
                bright_blue: resolved.ansi_16[12],
                bright_magenta: resolved.ansi_16[13],
                bright_cyan: resolved.ansi_16[14],
                bright_white: resolved.ansi_16[15],
            },
        }
    }

    /// Resolve all required and derived tokens into a ready-to-render [`ResolvedTheme`].
    pub fn resolve(
        &self,
        id: String,
        is_builtin: bool,
        source_path: Option<PathBuf>,
    ) -> ResolvedTheme {
        let is_light = match self.appearance {
            Some(ThemeAppearance::Light) => true,
            Some(ThemeAppearance::Dark) => false,
            None => self.colors.bg.luma() > 0.5,
        };

        let ui_font = self
            .ui
            .font
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_UI_FONT_FAMILY)
            .to_string();

        let radius_base = if self.ui.radius.is_finite() {
            self.ui.radius.clamp(MIN_THEME_RADIUS, MAX_THEME_RADIUS)
        } else {
            DEFAULT_THEME_RADIUS
        };

        let bg_root = self.colors.bg;
        let bg_sidebar = self.colors.sidebar;
        let bg_surface = self.colors.surface;
        let bg_surface_alt = self.colors.surface_alt;
        let bg_input = self.colors.input;

        let bg_surface_pressed = self.colors.surface_pressed.unwrap_or_else(|| {
            if is_light {
                bg_surface_alt.blend(self.text.primary, 0.08)
            } else {
                bg_surface.blend(bg_surface_alt, 0.50)
            }
        });

        let divider = self.colors.divider.unwrap_or_else(|| {
            if is_light {
                bg_root.blend(self.text.muted, 0.14)
            } else {
                bg_surface.blend(self.text.muted, 0.14)
            }
        });

        let border_subtle = self.colors.border_subtle.unwrap_or_else(|| {
            if is_light {
                bg_root.blend(self.text.muted, 0.22)
            } else {
                bg_surface.blend(self.text.muted, 0.22)
            }
        });

        let bg_chrome = self.colors.chrome.unwrap_or_else(|| {
            if is_light {
                bg_sidebar.blend(border_subtle, 0.28)
            } else {
                bg_root.blend(bg_sidebar, 0.67)
            }
        });

        let border_strong = self.colors.border_strong.unwrap_or_else(|| {
            if is_light {
                bg_root.blend(self.text.muted, 0.36)
            } else {
                bg_surface.blend(self.text.muted, 0.38)
            }
        });

        let border_active = self.colors.border_active.unwrap_or(self.accent.base);

        let accent_soft = self.accent.soft.unwrap_or_else(|| {
            if is_light {
                self.accent.base.blend(HexColor::rgb(255, 255, 255), 0.18)
            } else {
                self.accent.base.blend(HexColor::rgb(255, 255, 255), 0.28)
            }
        });

        let dark_ink = if is_light { self.text.primary } else { bg_root };
        let on_accent = self
            .accent
            .on_accent
            .unwrap_or_else(|| self.accent.base.best_on_color(dark_ink));

        let success = self.semantic.success.unwrap_or(self.ansi.green);
        let danger = self.semantic.danger.unwrap_or(self.ansi.red);
        let warning = self.semantic.warning.unwrap_or(self.ansi.yellow);
        let warning_hover = self.semantic.warning_hover.unwrap_or_else(|| {
            if is_light {
                warning.blend(HexColor::rgb(0, 0, 0), 0.14)
            } else {
                warning.blend(HexColor::rgb(255, 255, 255), 0.18)
            }
        });
        let warning_pressed = self.semantic.warning_pressed.unwrap_or_else(|| {
            warning.blend(HexColor::rgb(0, 0, 0), if is_light { 0.26 } else { 0.16 })
        });
        let on_warning = self
            .semantic
            .on_warning
            .unwrap_or_else(|| warning.best_on_color(dark_ink));

        let backdrop = self.colors.backdrop.unwrap_or_else(|| {
            if is_light {
                HexColor::rgba(23, 26, 41, 107)
            } else {
                HexColor::rgba(6, 7, 10, 184)
            }
        });
        let shadow = self.colors.shadow.unwrap_or_else(|| {
            if is_light {
                HexColor::rgba(20, 26, 46, 46)
            } else {
                HexColor::rgba(0, 0, 0, 158)
            }
        });

        let terminal_bg = self.terminal.bg.unwrap_or(bg_root);
        let terminal_fg = self.terminal.fg.unwrap_or(self.text.primary);
        let terminal_cursor = self.terminal.cursor.unwrap_or(self.accent.hover);
        let terminal_selection_bg = self.terminal.selection_bg.unwrap_or_else(|| {
            terminal_bg.blend(self.accent.base, if is_light { 0.22 } else { 0.30 })
        });

        ResolvedTheme {
            id,
            name: self.name.trim().to_string(),
            is_builtin,
            source_path,
            is_light,
            ui_font,
            radius_base,
            bg_root,
            bg_chrome,
            bg_sidebar,
            bg_surface,
            bg_surface_alt,
            bg_surface_pressed,
            bg_input,
            divider,
            border_subtle,
            border_strong,
            border_active,
            text_primary: self.text.primary,
            text_secondary: self.text.secondary,
            text_muted: self.text.muted,
            accent: self.accent.base,
            accent_hover: self.accent.hover,
            accent_pressed: self.accent.pressed,
            accent_soft,
            on_accent,
            success,
            danger,
            warning,
            warning_hover,
            warning_pressed,
            on_warning,
            backdrop,
            shadow,
            terminal_bg,
            terminal_fg,
            terminal_cursor,
            terminal_selection_bg,
            ansi_16: self.ansi.as_array(),
        }
    }
}

/// Fully resolved theme tokens (UI colors, typography, corner radius, and 16-color ANSI palette).
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedTheme {
    pub id: String,
    pub name: String,
    pub is_builtin: bool,
    pub source_path: Option<PathBuf>,
    pub is_light: bool,
    pub ui_font: String,
    pub radius_base: f32,
    pub bg_root: HexColor,
    pub bg_chrome: HexColor,
    pub bg_sidebar: HexColor,
    pub bg_surface: HexColor,
    pub bg_surface_alt: HexColor,
    pub bg_surface_pressed: HexColor,
    pub bg_input: HexColor,
    pub divider: HexColor,
    pub border_subtle: HexColor,
    pub border_strong: HexColor,
    pub border_active: HexColor,
    pub text_primary: HexColor,
    pub text_secondary: HexColor,
    pub text_muted: HexColor,
    pub accent: HexColor,
    pub accent_hover: HexColor,
    pub accent_pressed: HexColor,
    pub accent_soft: HexColor,
    pub on_accent: HexColor,
    pub success: HexColor,
    pub danger: HexColor,
    pub warning: HexColor,
    pub warning_hover: HexColor,
    pub warning_pressed: HexColor,
    pub on_warning: HexColor,
    pub backdrop: HexColor,
    pub shadow: HexColor,
    pub terminal_bg: HexColor,
    pub terminal_fg: HexColor,
    pub terminal_cursor: HexColor,
    pub terminal_selection_bg: HexColor,
    pub ansi_16: [HexColor; 16],
}

/// Non-fatal parse error encountered while loading a `.toml` file from `themes/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeLoadError {
    pub path: PathBuf,
    pub message: String,
}

/// Collection of loaded themes (disk + built-in fallback) along with any parse warnings.
#[derive(Debug, Clone)]
pub struct ThemeCatalog {
    themes: Vec<ResolvedTheme>,
    errors: Vec<ThemeLoadError>,
}

impl ThemeCatalog {
    /// Load themes from `themes_dir`, seeding built-in `.toml` files first if the directory is empty.
    pub fn load_or_seed(themes_dir: &Path) -> Self {
        let _ = seed_builtin_themes_if_empty(themes_dir);
        Self::load_from_dir(themes_dir)
    }

    /// Load themes from `themes_dir` without modifying files on disk.
    ///
    /// Valid `.toml` files in `themes_dir` override built-ins with the same slug and add custom
    /// user themes. If the directory has no valid themes, built-in themes remain available in memory.
    pub fn load_from_dir(themes_dir: &Path) -> Self {
        let mut by_id: BTreeMap<String, ResolvedTheme> = BTreeMap::new();
        let mut errors = Vec::new();
        let builtin_set: HashSet<&str> = BUILTIN_THEME_IDS.iter().copied().collect();

        if let Ok(entries) = fs::read_dir(themes_dir) {
            let mut toml_paths: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| is_toml_file(p))
                .collect();
            toml_paths.sort();

            for path in toml_paths {
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(DEFAULT_THEME_ID);
                let id = normalize_theme_id(stem);
                match fs::read_to_string(&path) {
                    Ok(raw) => match ThemeFile::from_toml_str(&raw) {
                        Ok(mut parsed) => {
                            let is_builtin = builtin_set.contains(id.as_str());
                            if let Some(current) = migrate_legacy_builtin(&id, &parsed) {
                                // Untouched seed from an older release: upgrade it in place.
                                if let Ok(content) = current.to_documented_toml() {
                                    let _ = atomic_write(&path, content.as_bytes());
                                }
                                parsed = current;
                            }
                            let resolved = parsed.resolve(id.clone(), is_builtin, Some(path));
                            by_id.insert(id, resolved);
                        }
                        Err(message) => {
                            errors.push(ThemeLoadError { path, message });
                        }
                    },
                    Err(err) => {
                        errors.push(ThemeLoadError {
                            path,
                            message: err.to_string(),
                        });
                    }
                }
            }
        }

        // Ensure the default theme and Orbit Aurora (and all built-ins when dir is empty) are always
        // reachable as fallback so the app can never end up with zero themes.
        if by_id.is_empty() {
            for (id, file) in builtin_theme_files() {
                by_id.insert(id.to_string(), file.resolve(id.to_string(), true, None));
            }
        } else {
            // Orbit Aurora is newer than most seeded folders, so it is offered from memory
            // instead of writing into a folder the user already owns.
            for (id, file) in [
                (DEFAULT_THEME_ID, builtin_orbit_dark()),
                (AURORA_THEME_ID, builtin_orbit_aurora()),
            ] {
                by_id
                    .entry(id.to_string())
                    .or_insert_with(|| file.resolve(id.to_string(), true, None));
            }
        }

        let mut ordered = Vec::with_capacity(by_id.len());
        for &builtin_id in BUILTIN_THEME_IDS {
            if let Some(theme) = by_id.remove(builtin_id) {
                ordered.push(theme);
            }
        }
        let mut custom: Vec<ResolvedTheme> = by_id.into_values().collect();
        custom.sort_by_key(|a| a.name.to_lowercase());
        ordered.extend(custom);

        Self {
            themes: ordered,
            errors,
        }
    }

    /// Build a catalog purely from the in-memory built-in themes (useful for tests/fallback).
    pub fn builtins_only() -> Self {
        let themes = builtin_theme_files()
            .into_iter()
            .map(|(id, file)| file.resolve(id.to_string(), true, None))
            .collect();
        Self {
            themes,
            errors: Vec::new(),
        }
    }

    pub fn themes(&self) -> &[ResolvedTheme] {
        &self.themes
    }

    pub fn errors(&self) -> &[ThemeLoadError] {
        &self.errors
    }

    pub fn find(&self, id_or_name: &str) -> Option<&ResolvedTheme> {
        let normalized = normalize_theme_id(id_or_name);
        self.themes.iter().find(|t| t.id == normalized).or_else(|| {
            self.themes
                .iter()
                .find(|t| t.name.eq_ignore_ascii_case(id_or_name.trim()))
        })
    }

    /// Resolve a requested theme ID, falling back to `orbit-dark` or the first available theme.
    pub fn resolve_or_default(&self, id_or_name: &str) -> &ResolvedTheme {
        self.find(id_or_name)
            .or_else(|| self.find(DEFAULT_THEME_ID))
            .or_else(|| self.themes.first())
            .expect("ThemeCatalog always contains at least one theme")
    }
}

/// Write the 7 built-in themes as `.toml` files into `themes_dir` when the directory does not
/// exist or contains no `.toml` files yet.
///
/// Returns `Ok(true)` if built-in themes were written, or `Ok(false)` if `.toml` files already existed.
pub fn seed_builtin_themes_if_empty(themes_dir: &Path) -> io::Result<bool> {
    fs::create_dir_all(themes_dir)?;

    let has_any_toml = fs::read_dir(themes_dir)?
        .flatten()
        .any(|entry| is_toml_file(&entry.path()));

    if has_any_toml {
        return Ok(false);
    }

    for (id, theme_file) in builtin_theme_files() {
        let content = theme_file
            .to_documented_toml()
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        let target = themes_dir.join(format!("{id}.toml"));
        atomic_write(&target, content.as_bytes())?;
    }

    Ok(true)
}

/// Cooldown window after an internal theme write so delayed filesystem metadata updates
/// never trigger a redundant hot-reload cycle.
const INTERNAL_WRITE_SUPPRESS_WINDOW: Duration = Duration::from_millis(600);

/// Lightweight mtime + file-size watcher for `.toml` files in `themes/`.
#[derive(Debug, Clone)]
pub struct ThemeWatcher {
    themes_dir: PathBuf,
    snapshot: BTreeMap<PathBuf, (Option<SystemTime>, u64)>,
    suppress_until: Option<Instant>,
}

impl ThemeWatcher {
    pub fn new(themes_dir: impl Into<PathBuf>) -> Self {
        let themes_dir = themes_dir.into();
        let snapshot = capture_toml_snapshot(&themes_dir);
        Self {
            themes_dir,
            snapshot,
            suppress_until: None,
        }
    }

    pub fn themes_dir(&self) -> &Path {
        &self.themes_dir
    }

    /// Poll `themes/` for added, removed, or modified `.toml` files.
    ///
    /// Returns `true` when any `.toml` file changed since the last poll.
    pub fn poll(&mut self) -> bool {
        self.poll_at(Instant::now())
    }

    /// Poll `themes/` at an explicit timestamp (used internally and for deterministic tests).
    pub fn poll_at(&mut self, now: Instant) -> bool {
        let next = capture_toml_snapshot(&self.themes_dir);
        if let Some(until) = self.suppress_until {
            if now < until {
                self.snapshot = next;
                return false;
            }
            self.suppress_until = None;
        }
        if next != self.snapshot {
            self.snapshot = next;
            true
        } else {
            false
        }
    }

    /// Refresh the internal snapshot without signaling a change.
    pub fn reset_snapshot(&mut self) {
        self.snapshot = capture_toml_snapshot(&self.themes_dir);
    }

    /// Record that Orbit itself just wrote/renamed/deleted a theme file on disk.
    ///
    /// Refreshes the snapshot immediately and suppresses transient filesystem mtime jitter
    /// during [`INTERNAL_WRITE_SUPPRESS_WINDOW`] so the watcher does not fight in-app saves.
    pub fn mark_internal_write(&mut self) {
        self.mark_internal_write_at(Instant::now());
    }

    /// Deterministic variant of [`Self::mark_internal_write`] for testing.
    pub fn mark_internal_write_at(&mut self, now: Instant) {
        self.snapshot = capture_toml_snapshot(&self.themes_dir);
        self.suppress_until = Some(now + INTERNAL_WRITE_SUPPRESS_WINDOW);
    }
}

fn capture_toml_snapshot(themes_dir: &Path) -> BTreeMap<PathBuf, (Option<SystemTime>, u64)> {
    let mut map = BTreeMap::new();
    let Ok(entries) = fs::read_dir(themes_dir) else {
        return map;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_toml_file(&path) {
            continue;
        }
        if let Ok(meta) = fs::metadata(&path) {
            if meta.is_file() {
                map.insert(path, (meta.modified().ok(), meta.len()));
            }
        }
    }
    map
}

fn is_toml_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
}

/// Returns `true` if the normalized theme ID belongs to a read-only built-in theme.
pub fn is_builtin_theme_id(id: &str) -> bool {
    let normalized = normalize_theme_id(id);
    BUILTIN_THEME_IDS.contains(&normalized.as_str())
}

/// Look up the factory definition of a built-in theme by ID or legacy alias.
pub fn builtin_theme_file(id: &str) -> Option<ThemeFile> {
    let normalized = normalize_theme_id(id);
    builtin_theme_files()
        .into_iter()
        .find(|(builtin_id, _)| *builtin_id == normalized)
        .map(|(_, file)| file)
}

/// Return all 7 built-in themes in display order as `(id, ThemeFile)`.
pub fn builtin_theme_files() -> Vec<(&'static str, ThemeFile)> {
    vec![
        ("orbit-dark", builtin_orbit_dark()),
        ("orbit-aurora", builtin_orbit_aurora()),
        ("orbit-light", builtin_orbit_light()),
        ("nordic-frost", builtin_nordic_frost()),
        ("midnight-plum", builtin_midnight_plum()),
        ("solar-dusk", builtin_solar_dusk()),
        ("warm-gruv", builtin_warm_gruv()),
    ]
}

/// Orbit Dark as shipped up to v0.5.0 (graphite/blue). Kept to migrate untouched seeded files.
fn legacy_orbit_dark_v1() -> ThemeFile {
    ThemeFile {
        name: "Orbit Dark".to_string(),
        appearance: Some(ThemeAppearance::Dark),
        ui: ThemeUiConfig {
            font: Some(DEFAULT_UI_FONT_FAMILY.to_string()),
            radius: DEFAULT_THEME_RADIUS,
        },
        colors: ThemeColorsConfig {
            bg: HexColor::rgb(13, 16, 21),                    // #0d1015
            chrome: Some(HexColor::rgb(17, 21, 28)),          // #11151c
            sidebar: HexColor::rgb(19, 24, 32),               // #131820
            surface: HexColor::rgb(23, 29, 39),               // #171d27
            surface_alt: HexColor::rgb(29, 37, 50),           // #1d2532 (surface_hover)
            input: HexColor::rgb(23, 29, 39),                 // #171d27
            surface_pressed: Some(HexColor::rgb(35, 45, 61)), // #232d3d (surface_active)
            divider: Some(HexColor::rgb(35, 43, 56)),         // #232b38
            border_subtle: Some(HexColor::rgb(35, 43, 56)),   // #232b38
            border_strong: Some(HexColor::rgb(50, 61, 80)),   // #323d50
            border_active: Some(HexColor::rgb(76, 154, 255)), // #4c9aff
            backdrop: Some(HexColor::rgba(5, 8, 12, 184)),
            shadow: Some(HexColor::rgba(0, 0, 0, 160)),
        },
        text: ThemeTextConfig {
            primary: HexColor::rgb(230, 237, 243),   // #e6edf3
            secondary: HexColor::rgb(155, 166, 181), // #9ba6b5
            muted: HexColor::rgb(115, 126, 144),     // #737e90 (AA >= 4.5 on #0d1015)
        },
        accent: ThemeAccentConfig {
            base: HexColor::rgb(76, 154, 255),    // #4c9aff
            hover: HexColor::rgb(106, 171, 255),  // #6aabff
            pressed: HexColor::rgb(59, 134, 232), // #3b86e8
            soft: Some(HexColor::rgb(121, 192, 255)),
            on_accent: Some(HexColor::rgb(13, 16, 21)),
        },
        semantic: ThemeSemanticConfig {
            success: Some(HexColor::rgb(63, 185, 80)),  // #3fb950
            danger: Some(HexColor::rgb(248, 81, 73)),   // #f85149
            warning: Some(HexColor::rgb(210, 153, 34)), // #d29922
            warning_hover: Some(HexColor::rgb(227, 179, 65)),
            warning_pressed: Some(HexColor::rgb(181, 130, 26)),
            on_warning: Some(HexColor::rgb(13, 16, 21)),
        },
        terminal: ThemeTerminalConfig {
            bg: Some(HexColor::rgb(13, 16, 21)),
            fg: Some(HexColor::rgb(230, 237, 243)),
            cursor: Some(HexColor::rgb(76, 154, 255)),
            selection_bg: Some(HexColor::rgb(35, 56, 86)),
        },
        ansi: ThemeAnsiConfig {
            black: HexColor::rgb(30, 36, 46),             // #1e242e
            red: HexColor::rgb(248, 81, 73),              // #f85149
            green: HexColor::rgb(63, 185, 80),            // #3fb950
            yellow: HexColor::rgb(210, 153, 34),          // #d29922
            blue: HexColor::rgb(76, 154, 255),            // #4c9aff
            magenta: HexColor::rgb(163, 113, 247),        // #a371f7
            cyan: HexColor::rgb(57, 197, 207),            // #39c5cf
            white: HexColor::rgb(201, 209, 217),          // #c9d1d9
            bright_black: HexColor::rgb(104, 115, 133),   // #687385
            bright_red: HexColor::rgb(255, 123, 114),     // #ff7b72
            bright_green: HexColor::rgb(86, 211, 100),    // #56d364
            bright_yellow: HexColor::rgb(227, 179, 65),   // #e3b341
            bright_blue: HexColor::rgb(121, 192, 255),    // #79c0ff
            bright_magenta: HexColor::rgb(210, 168, 255), // #d2a8ff
            bright_cyan: HexColor::rgb(86, 212, 221),     // #56d4dd
            bright_white: HexColor::rgb(240, 246, 252),   // #f0f6fc
        },
    }
}

/// Orbit Light as shipped up to v0.5.0. Kept to migrate untouched seeded files.
fn legacy_orbit_light_v1() -> ThemeFile {
    ThemeFile {
        name: "Orbit Light".to_string(),
        appearance: Some(ThemeAppearance::Light),
        ui: ThemeUiConfig {
            font: Some(DEFAULT_UI_FONT_FAMILY.to_string()),
            radius: DEFAULT_THEME_RADIUS,
        },
        colors: ThemeColorsConfig {
            bg: HexColor::rgb(255, 255, 255),                    // #ffffff
            chrome: Some(HexColor::rgb(244, 246, 249)),          // #f4f6f9
            sidebar: HexColor::rgb(248, 249, 251),               // #f8f9fb
            surface: HexColor::rgb(255, 255, 255),               // #ffffff
            surface_alt: HexColor::rgb(236, 239, 244),           // #eceff4 (surface_hover)
            input: HexColor::rgb(255, 255, 255),                 // #ffffff
            surface_pressed: Some(HexColor::rgb(228, 234, 243)), // #e4eaf3 (surface_active)
            divider: Some(HexColor::rgb(226, 231, 239)),         // #e2e7ef
            border_subtle: Some(HexColor::rgb(226, 231, 239)),   // #e2e7ef
            border_strong: Some(HexColor::rgb(199, 208, 222)),   // #c7d0de
            border_active: Some(HexColor::rgb(37, 99, 235)),     // #2563eb
            backdrop: Some(HexColor::rgba(17, 22, 29, 102)),
            shadow: Some(HexColor::rgba(17, 22, 29, 36)),
        },
        text: ThemeTextConfig {
            primary: HexColor::rgb(17, 22, 29),    // #11161d
            secondary: HexColor::rgb(78, 89, 104), // #4e5968
            muted: HexColor::rgb(100, 112, 130),   // #647082 (AA >= 4.5 on #ffffff)
        },
        accent: ThemeAccentConfig {
            base: HexColor::rgb(37, 99, 235),    // #2563eb
            hover: HexColor::rgb(29, 78, 216),   // #1d4ed8
            pressed: HexColor::rgb(30, 64, 175), // #1e40af
            soft: Some(HexColor::rgb(59, 130, 246)),
            on_accent: Some(HexColor::rgb(255, 255, 255)),
        },
        semantic: ThemeSemanticConfig {
            success: Some(HexColor::rgb(26, 127, 55)), // #1a7f37
            danger: Some(HexColor::rgb(207, 34, 46)),  // #cf222e
            warning: Some(HexColor::rgb(154, 103, 0)), // #9a6700
            warning_hover: Some(HexColor::rgb(125, 83, 0)),
            warning_pressed: Some(HexColor::rgb(102, 67, 0)),
            on_warning: Some(HexColor::rgb(255, 255, 255)),
        },
        terminal: ThemeTerminalConfig {
            bg: Some(HexColor::rgb(255, 255, 255)),
            fg: Some(HexColor::rgb(17, 22, 29)),
            cursor: Some(HexColor::rgb(37, 99, 235)),
            selection_bg: Some(HexColor::rgb(216, 230, 253)),
        },
        ansi: ThemeAnsiConfig {
            black: HexColor::rgb(36, 41, 47),
            red: HexColor::rgb(207, 34, 46),
            green: HexColor::rgb(26, 127, 55),
            yellow: HexColor::rgb(154, 103, 0),
            blue: HexColor::rgb(37, 99, 235),
            magenta: HexColor::rgb(130, 80, 223),
            cyan: HexColor::rgb(14, 116, 144),
            white: HexColor::rgb(110, 119, 129),
            bright_black: HexColor::rgb(87, 96, 106),
            bright_red: HexColor::rgb(164, 14, 38),
            bright_green: HexColor::rgb(17, 99, 41),
            bright_yellow: HexColor::rgb(125, 78, 0),
            bright_blue: HexColor::rgb(59, 130, 246),
            bright_magenta: HexColor::rgb(164, 117, 249),
            bright_cyan: HexColor::rgb(27, 124, 131),
            bright_white: HexColor::rgb(140, 149, 159),
        },
    }
}

/// Orbit Dark as shipped up to v0.113.0. Kept to migrate untouched seeded files.
fn legacy_orbit_dark_v3() -> ThemeFile {
    ThemeFile {
        name: "Orbit Dark".to_string(),
        appearance: Some(ThemeAppearance::Dark),
        ui: ThemeUiConfig {
            font: Some(DEFAULT_UI_FONT_FAMILY.to_string()),
            radius: DEFAULT_THEME_RADIUS,
        },
        colors: ThemeColorsConfig {
            bg: HexColor::rgb(0x11, 0x12, 0x14), // bg (content panel)
            chrome: Some(HexColor::rgb(0x0A, 0x0B, 0x0C)), // chrome (window)
            sidebar: HexColor::rgb(0x11, 0x12, 0x14), // explorer shares bg
            surface: HexColor::rgb(0x18, 0x19, 0x1C), // raised
            surface_alt: HexColor::rgb(0x16, 0x17, 0x1A), // hover (solid)
            input: HexColor::rgb(0x1A, 0x1B, 0x1E), // sel (solid)
            surface_pressed: Some(HexColor::rgb(0x1A, 0x1B, 0x1E)), // sel (solid)
            divider: Some(HexColor::rgb(0x1F, 0x20, 0x22)), // line (solid)
            border_subtle: Some(HexColor::rgb(0x1F, 0x20, 0x22)), // line (solid)
            border_strong: Some(HexColor::rgb(0x29, 0x2A, 0x2C)), // line-2 (solid)
            border_active: Some(HexColor::rgb(0x7B, 0x93, 0xFF)), // accent
            backdrop: Some(HexColor::rgba(0, 0, 0, 107)), // scrim 42%
            shadow: Some(HexColor::rgba(0, 0, 0, 140)), // 55%
        },
        text: ThemeTextConfig {
            primary: HexColor::rgb(0xED, 0xED, 0xEF),   // fg
            secondary: HexColor::rgb(0xAE, 0xB0, 0xB5), // fg-2 (docs/CONTRAST-AA.md, opcao C)
            muted: HexColor::rgb(0x80, 0x83, 0x89),     // fg-3, AA >= 4.5 em todas as superficies
        },
        accent: ThemeAccentConfig {
            base: HexColor::rgb(0x7B, 0x93, 0xFF),
            hover: HexColor::rgb(0x95, 0xA8, 0xFF),
            pressed: HexColor::rgb(0x66, 0x80, 0xF0),
            soft: Some(HexColor::rgb(0x9D, 0xAF, 0xFF)),
            on_accent: Some(HexColor::rgb(0x0A, 0x0B, 0x0C)),
        },
        semantic: ThemeSemanticConfig {
            success: Some(HexColor::rgb(0x4C, 0xC3, 0x8A)),
            danger: Some(HexColor::rgb(0xF2, 0x61, 0x6D)),
            warning: Some(HexColor::rgb(0xE0, 0xB3, 0x5B)),
            warning_hover: Some(HexColor::rgb(0xEA, 0xC4, 0x7A)),
            warning_pressed: Some(HexColor::rgb(0xC9, 0x9A, 0x45)),
            on_warning: Some(HexColor::rgb(0x0A, 0x0B, 0x0C)),
        },
        terminal: ThemeTerminalConfig {
            bg: Some(HexColor::rgb(0x11, 0x12, 0x14)),
            fg: Some(HexColor::rgb(0xED, 0xED, 0xEF)),
            cursor: Some(HexColor::rgb(0x7B, 0x93, 0xFF)),
            selection_bg: Some(HexColor::rgb(0x28, 0x2E, 0x47)),
        },
        ansi: ThemeAnsiConfig {
            black: HexColor::rgb(0x1A, 0x1B, 0x1E),
            red: HexColor::rgb(0xF2, 0x61, 0x6D),
            green: HexColor::rgb(0x4C, 0xC3, 0x8A),
            yellow: HexColor::rgb(0xE0, 0xB3, 0x5B),
            blue: HexColor::rgb(0x7B, 0x93, 0xFF),
            magenta: HexColor::rgb(0xC5, 0x8A, 0xF9),
            cyan: HexColor::rgb(0x5E, 0xB1, 0xA6),
            white: HexColor::rgb(0xA1, 0xA3, 0xA9),
            bright_black: HexColor::rgb(0x6C, 0x6F, 0x76),
            bright_red: HexColor::rgb(0xF5, 0x7F, 0x89),
            bright_green: HexColor::rgb(0x6F, 0xD3, 0xA2),
            bright_yellow: HexColor::rgb(0xEA, 0xC4, 0x7A),
            bright_blue: HexColor::rgb(0x9D, 0xAF, 0xFF),
            bright_magenta: HexColor::rgb(0xD5, 0xA8, 0xFB),
            bright_cyan: HexColor::rgb(0x7F, 0xC6, 0xBD),
            bright_white: HexColor::rgb(0xED, 0xED, 0xEF),
        },
    }
}

/// Orbit Obsidian: near-black neutral surfaces with a periwinkle accent (default theme).
///
/// Keeps the `orbit-dark` ID so saved selections keep working.
fn builtin_orbit_dark() -> ThemeFile {
    ThemeFile {
        name: "Orbit Obsidian".to_string(),
        appearance: Some(ThemeAppearance::Dark),
        ui: ThemeUiConfig {
            font: Some(DEFAULT_UI_FONT_FAMILY.to_string()),
            radius: DEFAULT_THEME_RADIUS,
        },
        colors: ThemeColorsConfig {
            bg: HexColor::rgb(0x11, 0x12, 0x16),
            chrome: Some(HexColor::rgb(0x09, 0x09, 0x0C)),
            sidebar: HexColor::rgb(0x0E, 0x0F, 0x13),
            surface: HexColor::rgb(0x18, 0x1A, 0x20),
            surface_alt: HexColor::rgb(0x1B, 0x1D, 0x24),
            input: HexColor::rgb(0x16, 0x18, 0x1E),
            surface_pressed: Some(HexColor::rgb(0x20, 0x22, 0x2A)),
            divider: Some(HexColor::rgb(0x1F, 0x21, 0x27)),
            border_subtle: Some(HexColor::rgb(0x1F, 0x21, 0x27)),
            border_strong: Some(HexColor::rgb(0x2A, 0x2C, 0x34)),
            border_active: Some(HexColor::rgb(0x8B, 0x9D, 0xFF)),
            backdrop: Some(HexColor::rgba(0, 0, 0, 107)),
            shadow: Some(HexColor::rgba(0, 0, 0, 140)),
        },
        text: ThemeTextConfig {
            primary: HexColor::rgb(0xED, 0xED, 0xF0),
            secondary: HexColor::rgb(0xB0, 0xB2, 0xBA),
            muted: HexColor::rgb(0x85, 0x88, 0x94),
        },
        accent: ThemeAccentConfig {
            base: HexColor::rgb(0x8B, 0x9D, 0xFF),
            hover: HexColor::rgb(0xA3, 0xB1, 0xFF),
            pressed: HexColor::rgb(0x74, 0x88, 0xF2),
            soft: Some(HexColor::rgb(0xA9, 0xB6, 0xFF)),
            on_accent: Some(HexColor::rgb(0x0A, 0x0B, 0x0E)),
        },
        semantic: ThemeSemanticConfig {
            success: Some(HexColor::rgb(0x4C, 0xC3, 0x8A)),
            danger: Some(HexColor::rgb(0xF2, 0x61, 0x6D)),
            warning: Some(HexColor::rgb(0xE0, 0xB3, 0x5B)),
            warning_hover: Some(HexColor::rgb(0xEA, 0xC4, 0x7A)),
            warning_pressed: Some(HexColor::rgb(0xC9, 0x9A, 0x45)),
            on_warning: Some(HexColor::rgb(0x0A, 0x0B, 0x0E)),
        },
        terminal: ThemeTerminalConfig {
            bg: Some(HexColor::rgb(0x11, 0x12, 0x16)),
            fg: Some(HexColor::rgb(0xED, 0xED, 0xF0)),
            cursor: Some(HexColor::rgb(0x8B, 0x9D, 0xFF)),
            selection_bg: Some(HexColor::rgb(0x2A, 0x30, 0x50)),
        },
        ansi: ThemeAnsiConfig {
            black: HexColor::rgb(0x1B, 0x1D, 0x24),
            red: HexColor::rgb(0xF2, 0x61, 0x6D),
            green: HexColor::rgb(0x4C, 0xC3, 0x8A),
            yellow: HexColor::rgb(0xE0, 0xB3, 0x5B),
            blue: HexColor::rgb(0x8B, 0x9D, 0xFF),
            magenta: HexColor::rgb(0xC5, 0x8A, 0xF9),
            cyan: HexColor::rgb(0x5E, 0xB1, 0xA6),
            white: HexColor::rgb(0xA1, 0xA3, 0xA9),
            bright_black: HexColor::rgb(0x6C, 0x6F, 0x7A),
            bright_red: HexColor::rgb(0xF5, 0x7F, 0x89),
            bright_green: HexColor::rgb(0x6F, 0xD3, 0xA2),
            bright_yellow: HexColor::rgb(0xEA, 0xC4, 0x7A),
            bright_blue: HexColor::rgb(0xA9, 0xB6, 0xFF),
            bright_magenta: HexColor::rgb(0xD5, 0xA8, 0xFB),
            bright_cyan: HexColor::rgb(0x7F, 0xC6, 0xBD),
            bright_white: HexColor::rgb(0xED, 0xED, 0xF0),
        },
    }
}

/// Orbit Aurora: indigo night surfaces with a violet accent.
fn builtin_orbit_aurora() -> ThemeFile {
    ThemeFile {
        name: "Orbit Aurora".to_string(),
        appearance: Some(ThemeAppearance::Dark),
        ui: ThemeUiConfig {
            font: Some(DEFAULT_UI_FONT_FAMILY.to_string()),
            radius: DEFAULT_THEME_RADIUS,
        },
        colors: ThemeColorsConfig {
            bg: HexColor::rgb(0x14, 0x15, 0x23),
            chrome: Some(HexColor::rgb(0x0C, 0x0D, 0x18)),
            sidebar: HexColor::rgb(0x11, 0x12, 0x1F),
            surface: HexColor::rgb(0x1C, 0x1E, 0x31),
            surface_alt: HexColor::rgb(0x21, 0x23, 0x38),
            input: HexColor::rgb(0x19, 0x1B, 0x2C),
            surface_pressed: Some(HexColor::rgb(0x27, 0x2A, 0x43)),
            divider: Some(HexColor::rgb(0x23, 0x25, 0x3A)),
            border_subtle: Some(HexColor::rgb(0x23, 0x25, 0x3A)),
            border_strong: Some(HexColor::rgb(0x30, 0x33, 0x4E)),
            border_active: Some(HexColor::rgb(0xA9, 0x9B, 0xFF)),
            backdrop: Some(HexColor::rgba(5, 4, 16, 128)),
            shadow: Some(HexColor::rgba(3, 2, 14, 150)),
        },
        text: ThemeTextConfig {
            primary: HexColor::rgb(0xE8, 0xE8, 0xF6),
            secondary: HexColor::rgb(0xB4, 0xB5, 0xD0),
            muted: HexColor::rgb(0x90, 0x92, 0xB0),
        },
        accent: ThemeAccentConfig {
            base: HexColor::rgb(0xA9, 0x9B, 0xFF),
            hover: HexColor::rgb(0xBB, 0xB0, 0xFF),
            pressed: HexColor::rgb(0x93, 0x84, 0xF2),
            soft: Some(HexColor::rgb(0xC2, 0xB8, 0xFF)),
            on_accent: Some(HexColor::rgb(0x0E, 0x0D, 0x1C)),
        },
        semantic: ThemeSemanticConfig {
            success: Some(HexColor::rgb(0x5F, 0xD3, 0xA8)),
            danger: Some(HexColor::rgb(0xFF, 0x7A, 0x90)),
            warning: Some(HexColor::rgb(0xE8, 0xBD, 0x72)),
            warning_hover: Some(HexColor::rgb(0xF0, 0xCD, 0x90)),
            warning_pressed: Some(HexColor::rgb(0xD0, 0xA3, 0x58)),
            on_warning: Some(HexColor::rgb(0x0E, 0x0D, 0x1C)),
        },
        terminal: ThemeTerminalConfig {
            bg: Some(HexColor::rgb(0x14, 0x15, 0x23)),
            fg: Some(HexColor::rgb(0xE8, 0xE8, 0xF6)),
            cursor: Some(HexColor::rgb(0xA9, 0x9B, 0xFF)),
            selection_bg: Some(HexColor::rgb(0x33, 0x2F, 0x5C)),
        },
        ansi: ThemeAnsiConfig {
            black: HexColor::rgb(0x21, 0x23, 0x38),
            red: HexColor::rgb(0xFF, 0x7A, 0x90),
            green: HexColor::rgb(0x5F, 0xD3, 0xA8),
            yellow: HexColor::rgb(0xE8, 0xBD, 0x72),
            blue: HexColor::rgb(0x8F, 0xA6, 0xFF),
            magenta: HexColor::rgb(0xC9, 0x9B, 0xFF),
            cyan: HexColor::rgb(0x6C, 0xC5, 0xD9),
            white: HexColor::rgb(0xB4, 0xB5, 0xD0),
            bright_black: HexColor::rgb(0x75, 0x77, 0x99),
            bright_red: HexColor::rgb(0xFF, 0x9A, 0xAB),
            bright_green: HexColor::rgb(0x85, 0xE0, 0xBE),
            bright_yellow: HexColor::rgb(0xF0, 0xCD, 0x90),
            bright_blue: HexColor::rgb(0xAE, 0xBF, 0xFF),
            bright_magenta: HexColor::rgb(0xDA, 0xB8, 0xFF),
            bright_cyan: HexColor::rgb(0x92, 0xD7, 0xE6),
            bright_white: HexColor::rgb(0xE8, 0xE8, 0xF6),
        },
    }
}

/// Orbit Light as shipped up to v0.113.0. Kept to migrate untouched seeded files.
fn legacy_orbit_light_v3() -> ThemeFile {
    ThemeFile {
        name: "Orbit Light".to_string(),
        appearance: Some(ThemeAppearance::Light),
        ui: ThemeUiConfig {
            font: Some(DEFAULT_UI_FONT_FAMILY.to_string()),
            radius: DEFAULT_THEME_RADIUS,
        },
        colors: ThemeColorsConfig {
            bg: HexColor::rgb(0xFF, 0xFF, 0xFF),
            chrome: Some(HexColor::rgb(0xEF, 0xEF, 0xED)),
            sidebar: HexColor::rgb(0xFF, 0xFF, 0xFF),
            surface: HexColor::rgb(0xFF, 0xFF, 0xFF),
            surface_alt: HexColor::rgb(0xF6, 0xF6, 0xF6),
            input: HexColor::rgb(0xF1, 0xF1, 0xF1),
            surface_pressed: Some(HexColor::rgb(0xF1, 0xF1, 0xF1)),
            divider: Some(HexColor::rgb(0xED, 0xED, 0xED)),
            border_subtle: Some(HexColor::rgb(0xED, 0xED, 0xED)),
            border_strong: Some(HexColor::rgb(0xE3, 0xE3, 0xE3)),
            border_active: Some(HexColor::rgb(0x45, 0x60, 0xE6)),
            backdrop: Some(HexColor::rgba(0, 0, 0, 46)),
            shadow: Some(HexColor::rgba(20, 20, 30, 41)),
        },
        text: ThemeTextConfig {
            primary: HexColor::rgb(0x17, 0x18, 0x1A),
            secondary: HexColor::rgb(0x47, 0x49, 0x4E), // docs/CONTRAST-AA.md, opcao C
            muted: HexColor::rgb(0x6A, 0x6D, 0x73),     // AA >= 4.5 em todas as superficies
        },
        accent: ThemeAccentConfig {
            base: HexColor::rgb(0x45, 0x60, 0xE6),
            hover: HexColor::rgb(0x3A, 0x53, 0xD1),
            pressed: HexColor::rgb(0x2F, 0x45, 0xB8),
            soft: Some(HexColor::rgb(0x6B, 0x82, 0xEE)),
            on_accent: Some(HexColor::rgb(0xFF, 0xFF, 0xFF)),
        },
        semantic: ThemeSemanticConfig {
            success: Some(HexColor::rgb(0x1E, 0x9A, 0x62)),
            danger: Some(HexColor::rgb(0xD6, 0x3A, 0x4B)),
            warning: Some(HexColor::rgb(0xAF, 0x7A, 0x12)),
            warning_hover: Some(HexColor::rgb(0x95, 0x67, 0x0F)),
            warning_pressed: Some(HexColor::rgb(0x7C, 0x56, 0x0C)),
            on_warning: Some(HexColor::rgb(0x17, 0x18, 0x1A)),
        },
        terminal: ThemeTerminalConfig {
            bg: Some(HexColor::rgb(0xFF, 0xFF, 0xFF)),
            fg: Some(HexColor::rgb(0x17, 0x18, 0x1A)),
            cursor: Some(HexColor::rgb(0x45, 0x60, 0xE6)),
            selection_bg: Some(HexColor::rgb(0xDC, 0xE2, 0xFB)),
        },
        ansi: ThemeAnsiConfig {
            black: HexColor::rgb(0x17, 0x18, 0x1A),
            red: HexColor::rgb(0xD6, 0x3A, 0x4B),
            green: HexColor::rgb(0x1E, 0x9A, 0x62),
            yellow: HexColor::rgb(0xAF, 0x7A, 0x12),
            blue: HexColor::rgb(0x45, 0x60, 0xE6),
            magenta: HexColor::rgb(0x8B, 0x4F, 0xD0),
            cyan: HexColor::rgb(0x2E, 0x84, 0x78),
            white: HexColor::rgb(0x8D, 0x90, 0x96),
            bright_black: HexColor::rgb(0x5D, 0x60, 0x66),
            bright_red: HexColor::rgb(0xB8, 0x2E, 0x3E),
            bright_green: HexColor::rgb(0x18, 0x7F, 0x51),
            bright_yellow: HexColor::rgb(0x9A, 0x6A, 0x0C),
            bright_blue: HexColor::rgb(0x3A, 0x53, 0xD1),
            bright_magenta: HexColor::rgb(0x74, 0x40, 0xB5),
            bright_cyan: HexColor::rgb(0x24, 0x6B, 0x62),
            bright_white: HexColor::rgb(0xBF, 0xC1, 0xC5),
        },
    }
}

/// Orbit Paper: warm paper surfaces with a deep indigo accent.
///
/// Keeps the `orbit-light` ID so saved selections keep working.
fn builtin_orbit_light() -> ThemeFile {
    ThemeFile {
        name: "Orbit Paper".to_string(),
        appearance: Some(ThemeAppearance::Light),
        ui: ThemeUiConfig {
            font: Some(DEFAULT_UI_FONT_FAMILY.to_string()),
            radius: DEFAULT_THEME_RADIUS,
        },
        colors: ThemeColorsConfig {
            bg: HexColor::rgb(0xFF, 0xFD, 0xF9),
            chrome: Some(HexColor::rgb(0xEF, 0xEC, 0xE5)),
            sidebar: HexColor::rgb(0xF8, 0xF6, 0xF1),
            surface: HexColor::rgb(0xFF, 0xFF, 0xFF),
            surface_alt: HexColor::rgb(0xF2, 0xEF, 0xE8),
            input: HexColor::rgb(0xF6, 0xF4, 0xEE),
            surface_pressed: Some(HexColor::rgb(0xEA, 0xE6, 0xDD)),
            divider: Some(HexColor::rgb(0xEB, 0xE7, 0xDF)),
            border_subtle: Some(HexColor::rgb(0xEB, 0xE7, 0xDF)),
            border_strong: Some(HexColor::rgb(0xDD, 0xD8, 0xCD)),
            border_active: Some(HexColor::rgb(0x3D, 0x55, 0xCC)),
            backdrop: Some(HexColor::rgba(70, 64, 50, 66)),
            shadow: Some(HexColor::rgba(60, 50, 25, 41)),
        },
        text: ThemeTextConfig {
            primary: HexColor::rgb(0x1C, 0x1A, 0x17),
            secondary: HexColor::rgb(0x49, 0x45, 0x3E),
            muted: HexColor::rgb(0x67, 0x62, 0x5A),
        },
        accent: ThemeAccentConfig {
            base: HexColor::rgb(0x3D, 0x55, 0xCC),
            hover: HexColor::rgb(0x33, 0x49, 0xB8),
            pressed: HexColor::rgb(0x2A, 0x3D, 0x9E),
            soft: Some(HexColor::rgb(0x63, 0x77, 0xDB)),
            on_accent: Some(HexColor::rgb(0xFF, 0xFF, 0xFF)),
        },
        semantic: ThemeSemanticConfig {
            success: Some(HexColor::rgb(0x18, 0x7A, 0x4F)),
            danger: Some(HexColor::rgb(0xBF, 0x2F, 0x40)),
            warning: Some(HexColor::rgb(0x8C, 0x60, 0x08)),
            warning_hover: Some(HexColor::rgb(0x77, 0x51, 0x06)),
            warning_pressed: Some(HexColor::rgb(0x63, 0x43, 0x05)),
            on_warning: Some(HexColor::rgb(0xFF, 0xFF, 0xFF)),
        },
        terminal: ThemeTerminalConfig {
            bg: Some(HexColor::rgb(0xFF, 0xFD, 0xF9)),
            fg: Some(HexColor::rgb(0x1C, 0x1A, 0x17)),
            cursor: Some(HexColor::rgb(0x3D, 0x55, 0xCC)),
            selection_bg: Some(HexColor::rgb(0xDD, 0xE2, 0xF8)),
        },
        ansi: ThemeAnsiConfig {
            black: HexColor::rgb(0x1C, 0x1A, 0x17),
            red: HexColor::rgb(0xBF, 0x2F, 0x40),
            green: HexColor::rgb(0x18, 0x7A, 0x4F),
            yellow: HexColor::rgb(0x8C, 0x60, 0x08),
            blue: HexColor::rgb(0x3D, 0x55, 0xCC),
            magenta: HexColor::rgb(0x82, 0x46, 0xC4),
            cyan: HexColor::rgb(0x1F, 0x74, 0x69),
            white: HexColor::rgb(0x67, 0x62, 0x5A),
            bright_black: HexColor::rgb(0x57, 0x52, 0x49),
            bright_red: HexColor::rgb(0xA6, 0x26, 0x36),
            bright_green: HexColor::rgb(0x14, 0x69, 0x3F),
            bright_yellow: HexColor::rgb(0x7A, 0x53, 0x06),
            bright_blue: HexColor::rgb(0x33, 0x49, 0xB8),
            bright_magenta: HexColor::rgb(0x6C, 0x3A, 0xA8),
            bright_cyan: HexColor::rgb(0x1A, 0x62, 0x59),
            bright_white: HexColor::rgb(0x8A, 0x84, 0x7A),
        },
    }
}

/// Orbit Dark with the minimal v2 tokens as shipped before the WCAG AA text fix.
fn legacy_orbit_dark_v2() -> ThemeFile {
    let mut file = legacy_orbit_dark_v3();
    file.text.secondary = HexColor::rgb(0xA1, 0xA3, 0xA9);
    file.text.muted = HexColor::rgb(0x6C, 0x6F, 0x76);
    file
}

/// Orbit Light with the minimal v2 tokens as shipped before the WCAG AA text fix.
fn legacy_orbit_light_v2() -> ThemeFile {
    let mut file = legacy_orbit_light_v3();
    file.text.secondary = HexColor::rgb(0x5D, 0x60, 0x66);
    file.text.muted = HexColor::rgb(0x8D, 0x90, 0x96);
    file
}

/// Legacy factory definitions for a built-in theme ID, used to detect untouched seeded files.
fn legacy_builtin_theme_files(id: &str) -> Vec<ThemeFile> {
    match id {
        "orbit-dark" => vec![
            legacy_orbit_dark_v1(),
            legacy_orbit_dark_v2(),
            legacy_orbit_dark_v3(),
        ],
        "orbit-light" => vec![
            legacy_orbit_light_v1(),
            legacy_orbit_light_v2(),
            legacy_orbit_light_v3(),
        ],
        _ => Vec::new(),
    }
}

/// If `parsed` is an untouched copy of a legacy built-in seed, return the current factory theme.
///
/// User-edited files never match exactly, so customizations are always preserved.
fn migrate_legacy_builtin(id: &str, parsed: &ThemeFile) -> Option<ThemeFile> {
    if legacy_builtin_theme_files(id)
        .iter()
        .any(|legacy| legacy == parsed)
    {
        builtin_theme_file(id)
    } else {
        None
    }
}

/// One of the selectable accent colors (`DESIGN-MINIMAL.md` section 2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccentPreset {
    pub id: &'static str,
    pub label: &'static str,
    /// Accent on dark appearances.
    pub dark: HexColor,
    /// Accent on light appearances (darker variant that keeps AA contrast on white).
    pub light: HexColor,
}

impl AccentPreset {
    pub fn for_appearance(&self, is_light: bool) -> HexColor {
        if is_light {
            self.light
        } else {
            self.dark
        }
    }
}

/// The six accent presets, default first.
pub const ACCENT_PRESETS: [AccentPreset; 6] = [
    AccentPreset {
        id: "indigo",
        label: "Índigo",
        dark: HexColor::rgb(0x8B, 0x9D, 0xFF),
        light: HexColor::rgb(0x3D, 0x55, 0xCC),
    },
    AccentPreset {
        id: "teal",
        label: "Verde-água",
        dark: HexColor::rgb(0x5E, 0xB1, 0xA6),
        light: HexColor::rgb(0x2E, 0x84, 0x78),
    },
    AccentPreset {
        id: "violet",
        label: "Violeta",
        dark: HexColor::rgb(0xC5, 0x8A, 0xF9),
        light: HexColor::rgb(0x8B, 0x4F, 0xD0),
    },
    AccentPreset {
        id: "orange",
        label: "Laranja",
        dark: HexColor::rgb(0xE9, 0x96, 0x5A),
        light: HexColor::rgb(0xB8, 0x64, 0x2A),
    },
    AccentPreset {
        id: "rose",
        label: "Rosa",
        dark: HexColor::rgb(0xE5, 0x71, 0x7F),
        light: HexColor::rgb(0xC2, 0x3F, 0x52),
    },
    AccentPreset {
        id: "graphite",
        label: "Grafite",
        dark: HexColor::rgb(0x9A, 0x9D, 0xA4),
        light: HexColor::rgb(0x6B, 0x6E, 0x75),
    },
];

/// Find an accent preset by ID (case-insensitive) or by its dark/light hex value.
pub fn accent_preset(raw: &str) -> Option<&'static AccentPreset> {
    // Indigo hex values used before the Obsidian and Paper palettes, still in saved configs.
    let raw = match raw.trim().to_ascii_lowercase().as_str() {
        "#7b93ff" | "#4560e6" => "indigo",
        _ => raw,
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(preset) = ACCENT_PRESETS
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(trimmed))
    {
        return Some(preset);
    }
    let hex = HexColor::parse_hex(trimmed).ok()?;
    ACCENT_PRESETS
        .iter()
        .find(|p| p.dark == hex || p.light == hex)
}

/// Resolve a configured accent (preset ID or hex) for the given appearance.
///
/// Presets swap to their light/dark variant; a custom hex color is used verbatim.
pub fn resolve_accent(raw: &str, is_light: bool) -> Option<HexColor> {
    if let Some(preset) = accent_preset(raw) {
        return Some(preset.for_appearance(is_light));
    }
    let hex = HexColor::parse_hex(raw.trim()).ok()?;
    Some(hex.with_alpha(1.0))
}

impl ResolvedTheme {
    /// Replace the accent family (base, hover, pressed, soft, focus ring, on-accent ink and the
    /// terminal cursor when it followed the accent) with `base`, deriving the variants.
    pub fn with_accent(&self, base: HexColor) -> ResolvedTheme {
        let mut out = self.clone();
        let white = HexColor::rgb(255, 255, 255);
        let black = HexColor::rgb(0, 0, 0);
        let cursor_followed_accent =
            self.terminal_cursor == self.accent || self.terminal_cursor == self.accent_hover;
        out.accent = base;
        if self.is_light {
            out.accent_hover = base.blend(black, 0.12);
            out.accent_pressed = base.blend(black, 0.24);
            out.accent_soft = base.blend(white, 0.20);
        } else {
            out.accent_hover = base.blend(white, 0.16);
            out.accent_pressed = base.blend(black, 0.12);
            out.accent_soft = base.blend(white, 0.25);
        }
        out.border_active = base;
        let dark_ink = if self.is_light {
            self.text_primary
        } else {
            self.bg_chrome
        };
        out.on_accent = base.best_on_color(dark_ink);
        if cursor_followed_accent {
            out.terminal_cursor = base;
        }
        out.terminal_selection_bg = self
            .terminal_bg
            .blend(base, if self.is_light { 0.20 } else { 0.22 });
        out
    }
}

/// Arctic slate & glacier blue palette (Nord-inspired).
fn builtin_nordic_frost() -> ThemeFile {
    ThemeFile {
        name: "Nordic Frost".to_string(),
        appearance: Some(ThemeAppearance::Dark),
        ui: ThemeUiConfig {
            font: Some(DEFAULT_UI_FONT_FAMILY.to_string()),
            radius: DEFAULT_THEME_RADIUS,
        },
        colors: ThemeColorsConfig {
            bg: HexColor::rgb(36, 41, 51), // #242933
            chrome: None,
            sidebar: HexColor::rgb(42, 48, 60),     // #2a303c
            surface: HexColor::rgb(50, 57, 71),     // #323947
            surface_alt: HexColor::rgb(61, 70, 87), // #3d4657
            input: HexColor::rgb(32, 37, 46),       // #20252e
            surface_pressed: None,
            divider: None,
            border_subtle: None,
            border_strong: None,
            border_active: None,
            backdrop: None,
            shadow: None,
        },
        text: ThemeTextConfig {
            primary: HexColor::rgb(236, 239, 244),   // #eceff4
            secondary: HexColor::rgb(200, 208, 224), // #c8d0e0
            muted: HexColor::rgb(154, 165, 186),     // #9aa5ba
        },
        accent: ThemeAccentConfig {
            base: HexColor::rgb(136, 192, 208),    // #88c0d0
            hover: HexColor::rgb(156, 208, 224),   // #9cd0e0
            pressed: HexColor::rgb(108, 170, 190), // #6caabe
            soft: Some(HexColor::rgb(167, 214, 228)),
            on_accent: Some(HexColor::rgb(27, 33, 44)),
        },
        semantic: ThemeSemanticConfig {
            success: Some(HexColor::rgb(163, 190, 140)), // #a3be8c
            danger: Some(HexColor::rgb(214, 112, 122)),  // #d6707a
            warning: Some(HexColor::rgb(235, 203, 139)), // #ebcb8b
            warning_hover: None,
            warning_pressed: None,
            on_warning: Some(HexColor::rgb(27, 33, 44)),
        },
        terminal: ThemeTerminalConfig {
            bg: Some(HexColor::rgb(36, 41, 51)),
            fg: Some(HexColor::rgb(236, 239, 244)),
            cursor: Some(HexColor::rgb(136, 192, 208)),
            selection_bg: Some(HexColor::rgb(62, 76, 99)),
        },
        ansi: ThemeAnsiConfig {
            black: HexColor::rgb(59, 66, 82),
            red: HexColor::rgb(191, 97, 106),
            green: HexColor::rgb(163, 190, 140),
            yellow: HexColor::rgb(235, 203, 139),
            blue: HexColor::rgb(129, 161, 193),
            magenta: HexColor::rgb(180, 142, 173),
            cyan: HexColor::rgb(136, 192, 208),
            white: HexColor::rgb(229, 233, 240),
            bright_black: HexColor::rgb(97, 110, 136),
            bright_red: HexColor::rgb(214, 112, 122),
            bright_green: HexColor::rgb(179, 207, 155),
            bright_yellow: HexColor::rgb(242, 216, 159),
            bright_blue: HexColor::rgb(149, 181, 212),
            bright_magenta: HexColor::rgb(199, 164, 193),
            bright_cyan: HexColor::rgb(143, 188, 187),
            bright_white: HexColor::rgb(236, 239, 244),
        },
    }
}

/// Deep nocturnal violet & pastel neon palette (Dracula-inspired).
fn builtin_midnight_plum() -> ThemeFile {
    ThemeFile {
        name: "Midnight Plum".to_string(),
        appearance: Some(ThemeAppearance::Dark),
        ui: ThemeUiConfig {
            font: Some(DEFAULT_UI_FONT_FAMILY.to_string()),
            radius: 7.0,
        },
        colors: ThemeColorsConfig {
            bg: HexColor::rgb(33, 34, 44), // #21222c
            chrome: None,
            sidebar: HexColor::rgb(40, 42, 54),     // #282a36
            surface: HexColor::rgb(49, 52, 68),     // #313444
            surface_alt: HexColor::rgb(62, 66, 86), // #3e4256
            input: HexColor::rgb(28, 29, 38),       // #1c1d26
            surface_pressed: None,
            divider: None,
            border_subtle: None,
            border_strong: None,
            border_active: None,
            backdrop: None,
            shadow: None,
        },
        text: ThemeTextConfig {
            primary: HexColor::rgb(248, 248, 242),   // #f8f8f2
            secondary: HexColor::rgb(207, 210, 230), // #cfd2e6
            muted: HexColor::rgb(154, 163, 196),     // #9aa3c4
        },
        accent: ThemeAccentConfig {
            base: HexColor::rgb(189, 147, 249),    // #bd93f9
            hover: HexColor::rgb(204, 168, 255),   // #cca8ff
            pressed: HexColor::rgb(166, 120, 235), // #a678eb
            soft: Some(HexColor::rgb(212, 182, 255)),
            on_accent: Some(HexColor::rgb(25, 26, 34)),
        },
        semantic: ThemeSemanticConfig {
            success: Some(HexColor::rgb(80, 250, 123)),  // #50fa7b
            danger: Some(HexColor::rgb(255, 85, 85)),    // #ff5555
            warning: Some(HexColor::rgb(255, 184, 108)), // #ffb86c
            warning_hover: None,
            warning_pressed: None,
            on_warning: Some(HexColor::rgb(25, 26, 34)),
        },
        terminal: ThemeTerminalConfig {
            bg: Some(HexColor::rgb(33, 34, 44)),
            fg: Some(HexColor::rgb(248, 248, 242)),
            cursor: Some(HexColor::rgb(189, 147, 249)),
            selection_bg: Some(HexColor::rgb(68, 71, 90)),
        },
        ansi: ThemeAnsiConfig {
            black: HexColor::rgb(40, 42, 54),
            red: HexColor::rgb(255, 85, 85),
            green: HexColor::rgb(80, 250, 123),
            yellow: HexColor::rgb(241, 250, 140),
            blue: HexColor::rgb(189, 147, 249),
            magenta: HexColor::rgb(255, 121, 198),
            cyan: HexColor::rgb(139, 233, 253),
            white: HexColor::rgb(248, 248, 242),
            bright_black: HexColor::rgb(98, 114, 164),
            bright_red: HexColor::rgb(255, 110, 110),
            bright_green: HexColor::rgb(105, 255, 148),
            bright_yellow: HexColor::rgb(255, 255, 165),
            bright_blue: HexColor::rgb(214, 172, 255),
            bright_magenta: HexColor::rgb(255, 146, 223),
            bright_cyan: HexColor::rgb(164, 255, 255),
            bright_white: HexColor::rgb(255, 255, 255),
        },
    }
}

/// Deep petrol-blue & warm parchment palette (Solarized-inspired).
fn builtin_solar_dusk() -> ThemeFile {
    ThemeFile {
        name: "Solar Dusk".to_string(),
        appearance: Some(ThemeAppearance::Dark),
        ui: ThemeUiConfig {
            font: Some(DEFAULT_UI_FONT_FAMILY.to_string()),
            radius: 5.0,
        },
        colors: ThemeColorsConfig {
            bg: HexColor::rgb(0, 35, 44), // #00232c
            chrome: None,
            sidebar: HexColor::rgb(0, 43, 54),      // #002b36
            surface: HexColor::rgb(7, 54, 66),      // #073642
            surface_alt: HexColor::rgb(15, 69, 84), // #0f4554
            input: HexColor::rgb(0, 29, 36),        // #001d24
            surface_pressed: None,
            divider: None,
            border_subtle: None,
            border_strong: None,
            border_active: None,
            backdrop: None,
            shadow: None,
        },
        text: ThemeTextConfig {
            primary: HexColor::rgb(238, 232, 213),   // #eee8d5
            secondary: HexColor::rgb(184, 199, 199), // #b8c7c7
            muted: HexColor::rgb(139, 161, 163),     // #8ba1a3
        },
        accent: ThemeAccentConfig {
            base: HexColor::rgb(42, 161, 152),    // #2aa198
            hover: HexColor::rgb(54, 181, 171),   // #36b5ab
            pressed: HexColor::rgb(32, 137, 129), // #208981
            soft: Some(HexColor::rgb(96, 200, 192)),
            on_accent: Some(HexColor::rgb(0, 29, 36)),
        },
        semantic: ThemeSemanticConfig {
            success: Some(HexColor::rgb(133, 153, 0)),  // #859900
            danger: Some(HexColor::rgb(220, 50, 47)),   // #dc322f
            warning: Some(HexColor::rgb(197, 150, 16)), // #c59610
            warning_hover: None,
            warning_pressed: None,
            on_warning: Some(HexColor::rgb(0, 29, 36)),
        },
        terminal: ThemeTerminalConfig {
            bg: Some(HexColor::rgb(0, 35, 44)),
            fg: Some(HexColor::rgb(238, 232, 213)),
            cursor: Some(HexColor::rgb(42, 161, 152)),
            selection_bg: Some(HexColor::rgb(13, 74, 90)),
        },
        ansi: ThemeAnsiConfig {
            black: HexColor::rgb(7, 54, 66),
            red: HexColor::rgb(220, 50, 47),
            green: HexColor::rgb(133, 153, 0),
            yellow: HexColor::rgb(181, 137, 0),
            blue: HexColor::rgb(38, 139, 210),
            magenta: HexColor::rgb(211, 54, 130),
            cyan: HexColor::rgb(42, 161, 152),
            white: HexColor::rgb(238, 232, 213),
            bright_black: HexColor::rgb(88, 110, 117),
            bright_red: HexColor::rgb(203, 75, 22),
            bright_green: HexColor::rgb(154, 176, 16),
            bright_yellow: HexColor::rgb(212, 164, 24),
            bright_blue: HexColor::rgb(78, 163, 224),
            bright_magenta: HexColor::rgb(108, 113, 196),
            bright_cyan: HexColor::rgb(74, 189, 180),
            bright_white: HexColor::rgb(253, 246, 227),
        },
    }
}

/// Warm charcoal & ochre retro palette (Gruvbox-inspired).
fn builtin_warm_gruv() -> ThemeFile {
    ThemeFile {
        name: "Warm Gruv".to_string(),
        appearance: Some(ThemeAppearance::Dark),
        ui: ThemeUiConfig {
            font: Some(DEFAULT_UI_FONT_FAMILY.to_string()),
            radius: 4.0,
        },
        colors: ThemeColorsConfig {
            bg: HexColor::rgb(29, 32, 33), // #1d2021
            chrome: None,
            sidebar: HexColor::rgb(40, 40, 40),     // #282828
            surface: HexColor::rgb(50, 48, 47),     // #32302f
            surface_alt: HexColor::rgb(60, 56, 54), // #3c3836
            input: HexColor::rgb(24, 26, 27),       // #181a1b
            surface_pressed: None,
            divider: None,
            border_subtle: None,
            border_strong: None,
            border_active: None,
            backdrop: None,
            shadow: None,
        },
        text: ThemeTextConfig {
            primary: HexColor::rgb(235, 219, 178),   // #ebdbb2
            secondary: HexColor::rgb(213, 196, 161), // #d5c4a1
            muted: HexColor::rgb(168, 153, 132),     // #a89984
        },
        accent: ThemeAccentConfig {
            base: HexColor::rgb(215, 153, 33),    // #d79921
            hover: HexColor::rgb(250, 189, 47),   // #fabd2f
            pressed: HexColor::rgb(181, 118, 20), // #b57614
            soft: Some(HexColor::rgb(250, 189, 47)),
            on_accent: Some(HexColor::rgb(29, 32, 33)),
        },
        semantic: ThemeSemanticConfig {
            success: Some(HexColor::rgb(184, 187, 38)), // #b8bb26
            danger: Some(HexColor::rgb(251, 73, 52)),   // #fb4934
            warning: Some(HexColor::rgb(254, 128, 25)), // #fe8019
            warning_hover: None,
            warning_pressed: None,
            on_warning: Some(HexColor::rgb(29, 32, 33)),
        },
        terminal: ThemeTerminalConfig {
            bg: Some(HexColor::rgb(29, 32, 33)),
            fg: Some(HexColor::rgb(235, 219, 178)),
            cursor: Some(HexColor::rgb(250, 189, 47)),
            selection_bg: Some(HexColor::rgb(80, 73, 69)),
        },
        ansi: ThemeAnsiConfig {
            black: HexColor::rgb(40, 40, 40),
            red: HexColor::rgb(204, 36, 29),
            green: HexColor::rgb(152, 151, 26),
            yellow: HexColor::rgb(215, 153, 33),
            blue: HexColor::rgb(69, 133, 136),
            magenta: HexColor::rgb(177, 98, 134),
            cyan: HexColor::rgb(104, 157, 106),
            white: HexColor::rgb(168, 153, 132),
            bright_black: HexColor::rgb(146, 131, 116),
            bright_red: HexColor::rgb(251, 73, 52),
            bright_green: HexColor::rgb(184, 187, 38),
            bright_yellow: HexColor::rgb(250, 189, 47),
            bright_blue: HexColor::rgb(131, 165, 152),
            bright_magenta: HexColor::rgb(211, 134, 155),
            bright_cyan: HexColor::rgb(142, 192, 124),
            bright_white: HexColor::rgb(235, 219, 178),
        },
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn system_selection_resolves_by_os_preference() {
        let sel = ThemeSelection::new("Sistema");
        assert!(sel.is_system());
        assert_eq!(sel.as_str(), SYSTEM_THEME_ID);
        assert_eq!(sel.resolved_id(true), DEFAULT_THEME_ID);
        assert_eq!(sel.resolved_id(false), LIGHT_THEME_ID);
        assert_eq!(ThemeSelection::light().resolved_id(true), LIGHT_THEME_ID);
        assert_eq!(
            ThemeSelection::system().sanitized(),
            ThemeSelection::system()
        );
    }
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_themes_dir(label: &str) -> PathBuf {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "orbit-themes-test-{label}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn parses_hex_rgb_and_rgba_and_rejects_invalid_strings() {
        assert_eq!(
            HexColor::parse_hex("#0d0e13").unwrap(),
            HexColor::rgb(13, 14, 19)
        );
        assert_eq!(
            HexColor::parse_hex("  #7C6DF280 ").unwrap(),
            HexColor::rgba(124, 109, 242, 128)
        );
        assert_eq!(HexColor::rgb(13, 14, 19).to_hex(), "#0d0e13");
        assert_eq!(HexColor::rgba(13, 14, 19, 128).to_hex(), "#0d0e1380");

        assert!(HexColor::parse_hex("0d0e13").is_err());
        assert!(HexColor::parse_hex("#fff").is_err());
        assert!(HexColor::parse_hex("#zzzzzz").is_err());
        assert!(HexColor::parse_hex("#1234567").is_err());
    }

    #[test]
    fn normalizes_legacy_dark_light_and_custom_theme_ids() {
        assert_eq!(normalize_theme_id("dark"), "orbit-dark");
        assert_eq!(normalize_theme_id("Light"), "orbit-light");
        assert_eq!(normalize_theme_id("Orbit Dark"), "orbit-dark");
        assert_eq!(normalize_theme_id("Orbit Obsidian"), "orbit-dark");
        assert_eq!(normalize_theme_id("orbit-paper"), "orbit-light");
        assert_eq!(normalize_theme_id("Orbit Aurora"), "orbit-aurora");
        assert_eq!(normalize_theme_id("  Nordic Frost "), "nordic-frost");
        assert_eq!(normalize_theme_id("my_custom theme!"), "my-custom-theme");
        assert_eq!(normalize_theme_id("   "), DEFAULT_THEME_ID);
    }

    #[test]
    fn all_builtin_themes_round_trip_toml_and_meet_contrast_targets() {
        let builtins = builtin_theme_files();
        assert_eq!(builtins.len(), BUILTIN_THEME_IDS.len());

        for (id, file) in builtins {
            let toml_text = file.to_documented_toml().expect("serialize builtin theme");
            let parsed = ThemeFile::from_toml_str(&toml_text).expect("parse builtin theme");
            assert_eq!(parsed.name, file.name);
            assert_eq!(parsed.ansi.as_array(), file.ansi.as_array());

            let resolved = parsed.resolve(id.to_string(), true, None);
            let primary_root = resolved.text_primary.contrast_ratio(resolved.bg_root);
            assert!(
                primary_root >= 10.0,
                "{id}: text_primary on bg_root contrast {primary_root:.2} < 10.0"
            );
            let primary_sidebar = resolved.text_primary.contrast_ratio(resolved.bg_sidebar);
            assert!(
                primary_sidebar >= 9.0,
                "{id}: text_primary on bg_sidebar contrast {primary_sidebar:.2} < 9.0"
            );
            let muted_root = resolved.text_muted.contrast_ratio(resolved.bg_root);
            assert!(
                muted_root >= WCAG_AA_TEXT,
                "{id}: text_muted on bg_root contrast {muted_root:.2} < {WCAG_AA_TEXT}"
            );
            let accent_btn = resolved.on_accent.contrast_ratio(resolved.accent);
            assert!(
                accent_btn >= 3.8,
                "{id}: on_accent on accent contrast {accent_btn:.2} < 3.8"
            );
            let warn_btn = resolved.on_warning.contrast_ratio(resolved.warning);
            assert!(
                warn_btn >= 4.2,
                "{id}: on_warning on warning contrast {warn_btn:.2} < 4.2"
            );
        }
    }

    #[test]
    fn seeds_builtin_themes_only_when_empty_and_preserves_user_edits() {
        let dir = temp_themes_dir("seed");

        let seeded = seed_builtin_themes_if_empty(&dir).expect("initial seed");
        assert!(seeded);
        for id in BUILTIN_THEME_IDS {
            assert!(
                dir.join(format!("{id}.toml")).is_file(),
                "missing {id}.toml"
            );
        }

        // Customize one file and remove another: second seed must NOT overwrite or recreate.
        let custom_path = dir.join("orbit-dark.toml");
        let original = fs::read_to_string(&custom_path).unwrap();
        let edited = original.replace("radius = 6.0", "radius = 12.0");
        fs::write(&custom_path, &edited).unwrap();
        fs::remove_file(dir.join("warm-gruv.toml")).unwrap();

        let seeded_again = seed_builtin_themes_if_empty(&dir).expect("second seed");
        assert!(!seeded_again);
        assert!(!dir.join("warm-gruv.toml").exists());

        let catalog = ThemeCatalog::load_from_dir(&dir);
        assert!(catalog.errors().is_empty());
        let dark = catalog.find("orbit-dark").unwrap();
        assert!((dark.radius_base - 12.0).abs() < 0.01);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loads_minimal_custom_toml_and_gracefully_reports_invalid_files() {
        let dir = temp_themes_dir("custom-and-invalid");
        seed_builtin_themes_if_empty(&dir).unwrap();

        let minimal_toml = r##"
name = "Forest Mint"

[ui]
font = "DejaVu Sans"
radius = 10.0

[colors]
bg = "#101c18"
sidebar = "#152520"
surface = "#1d312a"
surface_alt = "#253e35"
input = "#0c1613"

[text]
primary = "#e6f4ee"
secondary = "#b5d1c6"
muted = "#7ca395"

[accent]
base = "#34d399"
hover = "#4ade80"
pressed = "#10b981"

[ansi]
black = "#101c18"
red = "#f87171"
green = "#34d399"
yellow = "#fbbf24"
blue = "#60a5fa"
magenta = "#c084fc"
cyan = "#22d3ee"
white = "#e6f4ee"
bright_black = "#4b6b5f"
bright_red = "#fca5a5"
bright_green = "#6ee7b7"
bright_yellow = "#fcd34d"
bright_blue = "#93c5fd"
bright_magenta = "#d8b4fe"
bright_cyan = "#67e8f9"
bright_white = "#ffffff"
"##;
        fs::write(dir.join("forest-mint.toml"), minimal_toml).unwrap();
        fs::write(dir.join("broken.toml"), "name = [not valid").unwrap();

        let catalog = ThemeCatalog::load_from_dir(&dir);
        assert_eq!(catalog.errors().len(), 1);
        assert!(catalog.errors()[0].path.ends_with("broken.toml"));

        let mint = catalog.find("forest-mint").expect("custom theme loaded");
        assert_eq!(mint.name, "Forest Mint");
        assert!(!mint.is_builtin);
        assert!(!mint.is_light);
        assert_eq!(mint.ui_font, "DejaVu Sans");
        assert!((mint.radius_base - 10.0).abs() < 0.01);
        assert_eq!(mint.terminal_bg, HexColor::rgb(16, 28, 24));
        assert_eq!(mint.ansi_16[2], HexColor::rgb(52, 211, 153));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn watcher_detects_new_modified_and_removed_toml_files() {
        let dir = temp_themes_dir("watcher");
        seed_builtin_themes_if_empty(&dir).unwrap();

        let mut watcher = ThemeWatcher::new(&dir);
        assert!(
            !watcher.poll(),
            "initial poll with no changes must be false"
        );

        // Create a new .toml theme
        let custom_path = dir.join("neon.toml");
        fs::write(
            &custom_path,
            builtin_orbit_dark().to_documented_toml().unwrap(),
        )
        .unwrap();
        assert!(watcher.poll(), "new toml file must trigger reload");
        assert!(!watcher.poll(), "subsequent unchanged poll must be false");

        // Modify file size/content
        let mut content = fs::read_to_string(&custom_path).unwrap();
        content.push_str("\n# hot reload test\n");
        fs::write(&custom_path, content).unwrap();
        assert!(watcher.poll(), "modified toml file must trigger reload");

        // Ignore non-toml files
        fs::write(dir.join("notes.txt"), "ignored").unwrap();
        assert!(!watcher.poll(), "non-toml files must not trigger reload");

        // Remove .toml file
        fs::remove_file(&custom_path).unwrap();
        assert!(watcher.poll(), "removed toml file must trigger reload");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn watcher_suppresses_internal_writes_and_resumes_external_detection() {
        let dir = temp_themes_dir("watcher-internal");
        seed_builtin_themes_if_empty(&dir).unwrap();

        let mut watcher = ThemeWatcher::new(&dir);
        let t0 = Instant::now();

        // Simulate an internal app write followed by mark_internal_write
        let custom_path = dir.join("app-saved.toml");
        fs::write(
            &custom_path,
            builtin_orbit_dark().to_documented_toml().unwrap(),
        )
        .unwrap();
        watcher.mark_internal_write_at(t0);

        // Immediate poll and delayed metadata jitter inside suppress window must NOT trigger reload
        assert!(!watcher.poll_at(t0 + Duration::from_millis(50)));
        fs::write(
            &custom_path,
            format!(
                "{}\n# delayed flush\n",
                builtin_orbit_dark().to_documented_toml().unwrap()
            ),
        )
        .unwrap();
        assert!(!watcher.poll_at(t0 + Duration::from_millis(200)));

        // After the suppress window expires, external edits must be detected normally
        let after = t0 + INTERNAL_WRITE_SUPPRESS_WINDOW + Duration::from_millis(50);
        assert!(!watcher.poll_at(after));
        fs::write(
            &custom_path,
            format!(
                "{}\n# external edit\n",
                builtin_orbit_dark().to_documented_toml().unwrap()
            ),
        )
        .unwrap();
        assert!(watcher.poll_at(after + Duration::from_millis(50)));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hex_color_hsl_round_trips_accurately() {
        let samples = [
            HexColor::rgb(0, 0, 0),
            HexColor::rgb(255, 255, 255),
            HexColor::rgb(124, 109, 242),
            HexColor::rgb(52, 211, 153),
            HexColor::rgb(255, 123, 114),
            HexColor::rgb(210, 153, 34),
            HexColor::rgb(128, 128, 128),
        ];

        for orig in samples {
            let (h, s, l) = orig.to_hsl();
            assert!((0.0..=360.0).contains(&h));
            assert!((0.0..=1.0).contains(&s));
            assert!((0.0..=1.0).contains(&l));

            let back = HexColor::from_hsl(h, s, l);
            assert!(
                orig.r.abs_diff(back.r) <= 1
                    && orig.g.abs_diff(back.g) <= 1
                    && orig.b.abs_diff(back.b) <= 1,
                "HSL round-trip mismatch: orig={orig} ({h:.1},{s:.3},{l:.3}) back={back}"
            );
        }
    }

    #[test]
    fn builtin_dark_and_light_use_the_v3_tokens() {
        let dark =
            builtin_theme_file("orbit-dark")
                .unwrap()
                .resolve("orbit-dark".into(), true, None);
        assert_eq!(dark.bg_chrome.to_hex(), "#09090c");
        assert_eq!(dark.bg_root.to_hex(), "#111216");
        assert_eq!(dark.bg_surface.to_hex(), "#181a20");
        assert_eq!(dark.text_primary.to_hex(), "#ededf0");
        assert_eq!(dark.text_secondary.to_hex(), "#b0b2ba");
        assert_eq!(dark.text_muted.to_hex(), "#858894");
        assert_eq!(dark.accent.to_hex(), "#8b9dff");
        assert_eq!(dark.success.to_hex(), "#4cc38a");
        assert_eq!(dark.danger.to_hex(), "#f2616d");
        assert_eq!(dark.warning.to_hex(), "#e0b35b");

        let light =
            builtin_theme_file("orbit-light")
                .unwrap()
                .resolve("orbit-light".into(), true, None);
        assert!(light.is_light);
        assert_eq!(light.bg_chrome.to_hex(), "#efece5");
        assert_eq!(light.bg_root.to_hex(), "#fffdf9");
        assert_eq!(light.text_primary.to_hex(), "#1c1a17");
        assert_eq!(light.text_secondary.to_hex(), "#49453e");
        assert_eq!(light.text_muted.to_hex(), "#67625a");
        assert_eq!(light.accent.to_hex(), "#3d55cc");
        assert_eq!(light.on_accent.to_hex(), "#ffffff");
        assert_eq!(light.danger.to_hex(), "#bf2f40");
    }

    /// Minimum WCAG 2.x contrast for normal-size text (level AA).
    const WCAG_AA_TEXT: f32 = 4.5;

    #[test]
    fn wcag_contrast_ratio_matches_reference_values() {
        let black = HexColor::rgb(0, 0, 0);
        let white = HexColor::rgb(255, 255, 255);
        assert!((black.contrast_ratio(white) - 21.0).abs() < 0.01);
        assert!((white.contrast_ratio(black) - 21.0).abs() < 0.01);
        assert!((white.contrast_ratio(white) - 1.0).abs() < 0.001);
        // #767676 on white is the classic "just passes AA" gray (4.54:1).
        let gray = HexColor::rgb(0x76, 0x76, 0x76);
        assert!((gray.contrast_ratio(white) - 4.54).abs() < 0.01);
        assert!(HexColor::rgb(0x77, 0x77, 0x77).contrast_ratio(white) < WCAG_AA_TEXT);
    }

    #[test]
    fn every_builtin_theme_meets_wcag_aa_for_text_on_all_text_backgrounds() {
        for (id, file) in builtin_theme_files() {
            for is_dark in [true, false] {
                let resolved = file.resolve(id.to_string(), is_dark, None);
                let backgrounds = [
                    ("bg_root", resolved.bg_root),
                    ("bg_chrome", resolved.bg_chrome),
                    ("bg_sidebar", resolved.bg_sidebar),
                    ("bg_surface", resolved.bg_surface),
                    ("bg_input", resolved.bg_input),
                ];
                let texts = [
                    ("text_primary", resolved.text_primary),
                    ("text_secondary", resolved.text_secondary),
                    ("text_muted", resolved.text_muted),
                ];
                // Accent and status colors are used as text too; the three Orbit themes
                // guarantee AA for them as well.
                let orbit = id.starts_with("orbit-").then_some([
                    ("accent", resolved.accent),
                    ("success", resolved.success),
                    ("danger", resolved.danger),
                    ("warning", resolved.warning),
                ]);
                for (text_name, text) in texts.into_iter().chain(orbit.into_iter().flatten()) {
                    for (bg_name, bg) in backgrounds {
                        let ratio = text.contrast_ratio(bg);
                        assert!(
                            ratio >= WCAG_AA_TEXT,
                            "{id}: {text_name} on {bg_name} contrast {ratio:.2} < {WCAG_AA_TEXT}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn muted_text_stays_distinct_from_secondary_text() {
        // The AA fix must keep three readable text levels (docs/CONTRAST-AA.md, option C).
        for (id, file) in builtin_theme_files() {
            let resolved = file.resolve(id.to_string(), true, None);
            let gap = resolved.text_secondary.contrast_ratio(resolved.text_muted);
            assert!(gap >= 1.3, "{id}: secondary vs muted gap {gap:.2} < 1.3");
        }
    }

    #[test]
    fn untouched_pre_aa_seed_is_migrated_to_the_aa_tokens() {
        let dir = temp_themes_dir("migrate-aa");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("orbit-dark.toml"),
            legacy_orbit_dark_v2().to_documented_toml().unwrap(),
        )
        .unwrap();
        let mut edited_light = legacy_orbit_light_v2();
        edited_light.colors.bg = HexColor::rgb(0xFA, 0xFA, 0xFA);
        fs::write(
            dir.join("orbit-light.toml"),
            edited_light.to_documented_toml().unwrap(),
        )
        .unwrap();

        let catalog = ThemeCatalog::load_from_dir(&dir);
        let dark = catalog.find("orbit-dark").unwrap();
        assert_eq!(dark.text_muted.to_hex(), "#858894");
        let rewritten = fs::read_to_string(dir.join("orbit-dark.toml")).unwrap();
        assert_eq!(
            ThemeFile::from_toml_str(&rewritten).unwrap(),
            builtin_orbit_dark()
        );
        // A file the user edited keeps its own values, including the old muted token.
        let light = catalog.find("orbit-light").unwrap();
        assert_eq!(light.text_muted.to_hex(), "#8d9096");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn untouched_v3_migration_keeps_ids_and_offers_aurora_without_writing_it() {
        let dir = temp_themes_dir("migrate-v3");
        fs::create_dir_all(&dir).unwrap();
        let write = |id: &str, file: &ThemeFile| {
            let path = dir.join(format!("{id}.toml"));
            fs::write(path, file.to_documented_toml().unwrap()).unwrap();
        };
        write("orbit-dark", &legacy_orbit_dark_v3());
        write("orbit-light", &legacy_orbit_light_v3());

        let catalog = ThemeCatalog::load_from_dir(&dir);
        let names: Vec<_> = catalog
            .themes()
            .iter()
            .map(|t| (t.id.as_str(), t.name.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("orbit-dark", "Orbit Obsidian"),
                ("orbit-aurora", "Orbit Aurora"),
                ("orbit-light", "Orbit Paper"),
            ]
        );
        assert!(!dir.join("orbit-aurora.toml").exists());

        // A user file with the same ID wins over the in-memory theme.
        let mut custom = builtin_orbit_aurora();
        custom.colors.bg = HexColor::rgb(0x10, 0x10, 0x20);
        write("orbit-aurora", &custom);
        let mut edited = legacy_orbit_dark_v3();
        edited.colors.bg = HexColor::rgb(0x12, 0x12, 0x12);
        write("orbit-dark", &edited);
        let catalog = ThemeCatalog::load_from_dir(&dir);
        let bg = |id: &str| catalog.find(id).unwrap().bg_root.to_hex();
        assert_eq!(bg("orbit-aurora"), "#101020");
        assert_eq!(bg("orbit-dark"), "#121212");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn untouched_legacy_seed_is_migrated_but_edited_file_is_kept() {
        let dir = std::env::temp_dir().join(format!(
            "orbit-theme-migrate-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let legacy_dark = legacy_orbit_dark_v1().to_documented_toml().unwrap();
        fs::write(dir.join("orbit-dark.toml"), legacy_dark).unwrap();
        let mut edited_light = legacy_orbit_light_v1();
        edited_light.accent.base = HexColor::rgb(1, 2, 3);
        fs::write(
            dir.join("orbit-light.toml"),
            edited_light.to_documented_toml().unwrap(),
        )
        .unwrap();

        let catalog = ThemeCatalog::load_from_dir(&dir);
        let dark = catalog.find("orbit-dark").unwrap();
        assert_eq!(dark.bg_root.to_hex(), "#111216");
        let rewritten = fs::read_to_string(dir.join("orbit-dark.toml")).unwrap();
        assert_eq!(
            ThemeFile::from_toml_str(&rewritten).unwrap(),
            builtin_orbit_dark()
        );
        let light = catalog.find("orbit-light").unwrap();
        assert_eq!(light.accent, HexColor::rgb(1, 2, 3));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn accent_presets_resolve_per_appearance_and_custom_hex() {
        assert_eq!(ACCENT_PRESETS.len(), 6);
        assert_eq!(ACCENT_PRESETS[0].dark.to_hex(), "#8b9dff");
        assert_eq!(resolve_accent("teal", false).unwrap().to_hex(), "#5eb1a6");
        assert_eq!(resolve_accent("TEAL", true).unwrap().to_hex(), "#2e8478");
        assert_eq!(resolve_accent("#8B9DFF", true).unwrap().to_hex(), "#3d55cc");
        // Pre-v3 indigo hex values keep selecting the preset.
        assert_eq!(resolve_accent("#7B93FF", true).unwrap().to_hex(), "#3d55cc");
        assert_eq!(
            resolve_accent("#4560e6", false).unwrap().to_hex(),
            "#8b9dff"
        );
        assert_eq!(resolve_accent("#123456", true).unwrap().to_hex(), "#123456");
        assert!(resolve_accent("nope", false).is_none());
        assert_eq!(accent_preset("#c58af9").unwrap().id, "violet");
    }

    #[test]
    fn with_accent_rederives_accent_family() {
        let dark =
            builtin_theme_file("orbit-dark")
                .unwrap()
                .resolve("orbit-dark".into(), true, None);
        let teal = HexColor::rgb(0x5E, 0xB1, 0xA6);
        let themed = dark.with_accent(teal);
        assert_eq!(themed.accent, teal);
        assert_eq!(themed.border_active, teal);
        assert_eq!(themed.terminal_cursor, teal);
        assert_ne!(themed.accent_hover, dark.accent_hover);
        assert_eq!(themed.on_accent, dark.bg_chrome);
        assert_eq!(themed.bg_root, dark.bg_root);
    }
}
