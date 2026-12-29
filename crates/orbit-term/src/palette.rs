use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};

/// Default Orbit Obsidian terminal background (`#111216`).
pub const DEFAULT_BG: Rgb = Rgb {
    r: 17,
    g: 18,
    b: 22,
};

/// Default Orbit Obsidian terminal foreground (`#ededf0`).
pub const DEFAULT_FG: Rgb = Rgb {
    r: 237,
    g: 237,
    b: 240,
};

/// Default Orbit Obsidian cursor color (`#8b9dff`).
pub const DEFAULT_CURSOR: Rgb = Rgb {
    r: 139,
    g: 157,
    b: 255,
};

/// Default Orbit Obsidian selection highlight RGB (`#2a3050`).
pub const SELECTION_BG: Rgb = Rgb {
    r: 42,
    g: 48,
    b: 80,
};

/// 16-color ANSI palette tailored for Orbit Obsidian (high contrast for shells, vim, htop, claude CLI).
const ANSI_16: [Rgb; 16] = [
    // Normal 0..8
    Rgb {
        r: 27,
        g: 29,
        b: 36,
    }, // Black (#1b1d24)
    Rgb {
        r: 242,
        g: 97,
        b: 109,
    }, // Red (#f2616d)
    Rgb {
        r: 76,
        g: 195,
        b: 138,
    }, // Green (#4cc38a)
    Rgb {
        r: 224,
        g: 179,
        b: 91,
    }, // Yellow (#e0b35b)
    Rgb {
        r: 139,
        g: 157,
        b: 255,
    }, // Blue (#8b9dff)
    Rgb {
        r: 197,
        g: 138,
        b: 249,
    }, // Magenta (#c58af9)
    Rgb {
        r: 94,
        g: 177,
        b: 166,
    }, // Cyan (#5eb1a6)
    Rgb {
        r: 161,
        g: 163,
        b: 169,
    }, // White (#a1a3a9)
    // Bright 8..16
    Rgb {
        r: 108,
        g: 111,
        b: 122,
    }, // Bright Black (#6c6f7a)
    Rgb {
        r: 245,
        g: 127,
        b: 137,
    }, // Bright Red (#f57f89)
    Rgb {
        r: 111,
        g: 211,
        b: 162,
    }, // Bright Green (#6fd3a2)
    Rgb {
        r: 234,
        g: 196,
        b: 122,
    }, // Bright Yellow (#eac47a)
    Rgb {
        r: 169,
        g: 182,
        b: 255,
    }, // Bright Blue (#a9b6ff)
    Rgb {
        r: 213,
        g: 168,
        b: 251,
    }, // Bright Magenta (#d5a8fb)
    Rgb {
        r: 127,
        g: 198,
        b: 189,
    }, // Bright Cyan (#7fc6bd)
    Rgb {
        r: 237,
        g: 237,
        b: 240,
    }, // Bright White (#ededf0)
];

/// Default Orbit Paper terminal background (`#fffdf9`).
pub const LIGHT_BG: Rgb = Rgb {
    r: 255,
    g: 253,
    b: 249,
};

/// Default Orbit Paper terminal foreground (`#1c1a17`).
pub const LIGHT_FG: Rgb = Rgb {
    r: 28,
    g: 26,
    b: 23,
};

/// Default Orbit Paper cursor color (`#3d55cc`).
pub const LIGHT_CURSOR: Rgb = Rgb {
    r: 61,
    g: 85,
    b: 204,
};

/// Default Orbit Paper selection highlight RGB (`#dde2f8`).
pub const LIGHT_SELECTION_BG: Rgb = Rgb {
    r: 221,
    g: 226,
    b: 248,
};

/// 16-color ANSI palette tailored for Orbit Paper (high legibility on white background).
const LIGHT_ANSI_16: [Rgb; 16] = [
    // Normal 0..8
    Rgb {
        r: 28,
        g: 26,
        b: 23,
    }, // Black (#1c1a17)
    Rgb {
        r: 191,
        g: 47,
        b: 64,
    }, // Red (#bf2f40)
    Rgb {
        r: 24,
        g: 122,
        b: 79,
    }, // Green (#187a4f)
    Rgb {
        r: 140,
        g: 96,
        b: 8,
    }, // Yellow (#8c6008)
    Rgb {
        r: 61,
        g: 85,
        b: 204,
    }, // Blue (#3d55cc)
    Rgb {
        r: 130,
        g: 70,
        b: 196,
    }, // Magenta (#8246c4)
    Rgb {
        r: 31,
        g: 116,
        b: 105,
    }, // Cyan (#1f7469)
    Rgb {
        r: 103,
        g: 98,
        b: 90,
    }, // White (#67625a)
    // Bright 8..16
    Rgb {
        r: 87,
        g: 82,
        b: 73,
    }, // Bright Black (#575249)
    Rgb {
        r: 166,
        g: 38,
        b: 54,
    }, // Bright Red (#a62636)
    Rgb {
        r: 20,
        g: 105,
        b: 63,
    }, // Bright Green (#14693f)
    Rgb {
        r: 122,
        g: 83,
        b: 6,
    }, // Bright Yellow (#7a5306)
    Rgb {
        r: 51,
        g: 73,
        b: 184,
    }, // Bright Blue (#3349b8)
    Rgb {
        r: 108,
        g: 58,
        b: 168,
    }, // Bright Magenta (#6c3aa8)
    Rgb {
        r: 26,
        g: 98,
        b: 89,
    }, // Bright Cyan (#1a6259)
    Rgb {
        r: 138,
        g: 132,
        b: 122,
    }, // Bright White (#8a847a)
];

/// Complete terminal color palette supporting both Orbit Obsidian and Orbit Paper themes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalPalette {
    pub default_bg: Rgb,
    pub default_fg: Rgb,
    pub default_cursor: Rgb,
    pub selection_bg: Rgb,
    pub ansi_16: [Rgb; 16],
}

impl TerminalPalette {
    pub const fn dark() -> Self {
        Self {
            default_bg: DEFAULT_BG,
            default_fg: DEFAULT_FG,
            default_cursor: DEFAULT_CURSOR,
            selection_bg: SELECTION_BG,
            ansi_16: ANSI_16,
        }
    }

    pub const fn light() -> Self {
        Self {
            default_bg: LIGHT_BG,
            default_fg: LIGHT_FG,
            default_cursor: LIGHT_CURSOR,
            selection_bg: LIGHT_SELECTION_BG,
            ansi_16: LIGHT_ANSI_16,
        }
    }

    /// Build a terminal palette directly from a resolved custom/built-in Orbit TOML theme.
    pub fn from_resolved_theme(theme: &orbit_core::ResolvedTheme) -> Self {
        let to_rgb = |c: orbit_core::HexColor| Rgb {
            r: c.r,
            g: c.g,
            b: c.b,
        };
        let mut ansi_16 = [Rgb { r: 0, g: 0, b: 0 }; 16];
        for (dst, &src) in ansi_16.iter_mut().zip(theme.ansi_16.iter()) {
            *dst = to_rgb(src);
        }
        Self {
            default_bg: to_rgb(theme.terminal_bg),
            default_fg: to_rgb(theme.terminal_fg),
            default_cursor: to_rgb(theme.terminal_cursor),
            selection_bg: to_rgb(theme.terminal_selection_bg),
            ansi_16,
        }
    }

    pub fn indexed(&self, index: u8) -> Rgb {
        match index {
            0..=15 => self.ansi_16[index as usize],
            16..=231 => {
                let n = index - 16;
                let r = CUBE_LEVELS[(n / 36) as usize];
                let g = CUBE_LEVELS[((n % 36) / 6) as usize];
                let b = CUBE_LEVELS[(n % 6) as usize];
                Rgb { r, g, b }
            }
            232..=255 => {
                let v = 8 + 10 * (index - 232);
                Rgb { r: v, g: v, b: v }
            }
        }
    }

    pub fn named(&self, named: NamedColor) -> Rgb {
        match named {
            NamedColor::Black => self.ansi_16[0],
            NamedColor::Red => self.ansi_16[1],
            NamedColor::Green => self.ansi_16[2],
            NamedColor::Yellow => self.ansi_16[3],
            NamedColor::Blue => self.ansi_16[4],
            NamedColor::Magenta => self.ansi_16[5],
            NamedColor::Cyan => self.ansi_16[6],
            NamedColor::White => self.ansi_16[7],
            NamedColor::BrightBlack => self.ansi_16[8],
            NamedColor::BrightRed => self.ansi_16[9],
            NamedColor::BrightGreen => self.ansi_16[10],
            NamedColor::BrightYellow => self.ansi_16[11],
            NamedColor::BrightBlue => self.ansi_16[12],
            NamedColor::BrightMagenta => self.ansi_16[13],
            NamedColor::BrightCyan => self.ansi_16[14],
            NamedColor::BrightWhite => self.ansi_16[15],
            NamedColor::Foreground => self.default_fg,
            NamedColor::Background => self.default_bg,
            NamedColor::Cursor => self.default_cursor,
            NamedColor::DimBlack => dim_rgb(self.ansi_16[0]),
            NamedColor::DimRed => dim_rgb(self.ansi_16[1]),
            NamedColor::DimGreen => dim_rgb(self.ansi_16[2]),
            NamedColor::DimYellow => dim_rgb(self.ansi_16[3]),
            NamedColor::DimBlue => dim_rgb(self.ansi_16[4]),
            NamedColor::DimMagenta => dim_rgb(self.ansi_16[5]),
            NamedColor::DimCyan => dim_rgb(self.ansi_16[6]),
            NamedColor::DimWhite => dim_rgb(self.ansi_16[7]),
            NamedColor::BrightForeground => self.ansi_16[15],
            NamedColor::DimForeground => dim_rgb(self.default_fg),
        }
    }

    pub fn resolve_color(&self, color: Color, overrides: &Colors) -> Rgb {
        match color {
            Color::Spec(rgb) => rgb,
            Color::Indexed(idx) => overrides[idx as usize].unwrap_or_else(|| self.indexed(idx)),
            Color::Named(named) => overrides[named].unwrap_or_else(|| self.named(named)),
        }
    }

    pub fn resolve_index(&self, index: usize, overrides: &Colors) -> Rgb {
        if index < alacritty_terminal::term::color::COUNT {
            if let Some(rgb) = overrides[index] {
                return rgb;
            }
        }

        match index {
            0..=255 => self.indexed(index as u8),
            x if x == NamedColor::Foreground as usize => self.default_fg,
            x if x == NamedColor::Background as usize => self.default_bg,
            x if x == NamedColor::Cursor as usize => self.default_cursor,
            x if x == NamedColor::BrightForeground as usize => self.ansi_16[15],
            x if x == NamedColor::DimForeground as usize => dim_rgb(self.default_fg),
            _ => self.default_fg,
        }
    }

    pub fn resolve_cell_colors(
        &self,
        fg: Color,
        bg: Color,
        flags: Flags,
        overrides: &Colors,
    ) -> (Rgb, Rgb) {
        let mut resolved_fg = self.resolve_color(fg, overrides);
        let mut resolved_bg = self.resolve_color(bg, overrides);

        if flags.contains(Flags::DIM) {
            resolved_fg = dim_rgb(resolved_fg);
        }

        if flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut resolved_fg, &mut resolved_bg);
        }

        if flags.contains(Flags::HIDDEN) {
            resolved_fg = resolved_bg;
        }

        (resolved_fg, resolved_bg)
    }
}

const CUBE_LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];

#[inline]
fn dim_rgb(rgb: Rgb) -> Rgb {
    Rgb {
        r: ((u16::from(rgb.r) * 2) / 3) as u8,
        g: ((u16::from(rgb.g) * 2) / 3) as u8,
        b: ((u16::from(rgb.b) * 2) / 3) as u8,
    }
}

/// Resolve an xterm 256-color index (`0..=255`) using Orbit's palette.
pub fn palette_indexed(index: u8) -> Rgb {
    match index {
        0..=15 => ANSI_16[index as usize],
        16..=231 => {
            let n = index - 16;
            let r = CUBE_LEVELS[(n / 36) as usize];
            let g = CUBE_LEVELS[((n % 36) / 6) as usize];
            let b = CUBE_LEVELS[(n % 6) as usize];
            Rgb { r, g, b }
        }
        232..=255 => {
            let v = 8 + 10 * (index - 232);
            Rgb { r: v, g: v, b: v }
        }
    }
}

/// Resolve a named ANSI color using Orbit's palette.
pub fn palette_named(named: NamedColor) -> Rgb {
    match named {
        NamedColor::Black => ANSI_16[0],
        NamedColor::Red => ANSI_16[1],
        NamedColor::Green => ANSI_16[2],
        NamedColor::Yellow => ANSI_16[3],
        NamedColor::Blue => ANSI_16[4],
        NamedColor::Magenta => ANSI_16[5],
        NamedColor::Cyan => ANSI_16[6],
        NamedColor::White => ANSI_16[7],
        NamedColor::BrightBlack => ANSI_16[8],
        NamedColor::BrightRed => ANSI_16[9],
        NamedColor::BrightGreen => ANSI_16[10],
        NamedColor::BrightYellow => ANSI_16[11],
        NamedColor::BrightBlue => ANSI_16[12],
        NamedColor::BrightMagenta => ANSI_16[13],
        NamedColor::BrightCyan => ANSI_16[14],
        NamedColor::BrightWhite => ANSI_16[15],
        NamedColor::Foreground => DEFAULT_FG,
        NamedColor::Background => DEFAULT_BG,
        NamedColor::Cursor => DEFAULT_CURSOR,
        NamedColor::DimBlack => dim_rgb(ANSI_16[0]),
        NamedColor::DimRed => dim_rgb(ANSI_16[1]),
        NamedColor::DimGreen => dim_rgb(ANSI_16[2]),
        NamedColor::DimYellow => dim_rgb(ANSI_16[3]),
        NamedColor::DimBlue => dim_rgb(ANSI_16[4]),
        NamedColor::DimMagenta => dim_rgb(ANSI_16[5]),
        NamedColor::DimCyan => dim_rgb(ANSI_16[6]),
        NamedColor::DimWhite => dim_rgb(ANSI_16[7]),
        NamedColor::BrightForeground => ANSI_16[15],
        NamedColor::DimForeground => dim_rgb(DEFAULT_FG),
    }
}

/// Resolve any `alacritty_terminal` color against runtime OSC palette overrides.
pub fn resolve_color(color: Color, overrides: &Colors) -> Rgb {
    match color {
        Color::Spec(rgb) => rgb,
        Color::Indexed(idx) => overrides[idx as usize].unwrap_or_else(|| palette_indexed(idx)),
        Color::Named(named) => overrides[named].unwrap_or_else(|| palette_named(named)),
    }
}

/// Resolve an index from `Event::ColorRequest(index, _)` (0..269).
pub fn resolve_index(index: usize, overrides: &Colors) -> Rgb {
    if index < alacritty_terminal::term::color::COUNT {
        if let Some(rgb) = overrides[index] {
            return rgb;
        }
    }

    match index {
        0..=255 => palette_indexed(index as u8),
        x if x == NamedColor::Foreground as usize => DEFAULT_FG,
        x if x == NamedColor::Background as usize => DEFAULT_BG,
        x if x == NamedColor::Cursor as usize => DEFAULT_CURSOR,
        x if x == NamedColor::BrightForeground as usize => ANSI_16[15],
        x if x == NamedColor::DimForeground as usize => dim_rgb(DEFAULT_FG),
        _ => DEFAULT_FG,
    }
}

/// Resolve final foreground and background RGB values for a terminal cell,
/// accounting for `DIM`, `INVERSE`, and `HIDDEN` flags.
pub fn resolve_cell_colors(fg: Color, bg: Color, flags: Flags, overrides: &Colors) -> (Rgb, Rgb) {
    let mut resolved_fg = resolve_color(fg, overrides);
    let mut resolved_bg = resolve_color(bg, overrides);

    if flags.contains(Flags::DIM) {
        resolved_fg = dim_rgb(resolved_fg);
    }

    if flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut resolved_fg, &mut resolved_bg);
    }

    if flags.contains(Flags::HIDDEN) {
        resolved_fg = resolved_bg;
    }

    (resolved_fg, resolved_bg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_truecolor_and_256_cube_and_grayscale() {
        let overrides = Colors::default();

        let tc = Rgb {
            r: 12,
            g: 34,
            b: 56,
        };
        assert_eq!(resolve_color(Color::Spec(tc), &overrides), tc);

        // Index 16 is (0, 0, 0), index 21 is (0, 0, 255), index 196 is (255, 0, 0)
        assert_eq!(
            resolve_color(Color::Indexed(16), &overrides),
            Rgb { r: 0, g: 0, b: 0 }
        );
        assert_eq!(
            resolve_color(Color::Indexed(21), &overrides),
            Rgb { r: 0, g: 0, b: 255 }
        );
        assert_eq!(
            resolve_color(Color::Indexed(196), &overrides),
            Rgb { r: 255, g: 0, b: 0 }
        );

        // Grayscale ramp: 232 -> 8, 255 -> 238
        assert_eq!(
            resolve_color(Color::Indexed(232), &overrides),
            Rgb { r: 8, g: 8, b: 8 }
        );
        assert_eq!(
            resolve_color(Color::Indexed(255), &overrides),
            Rgb {
                r: 238,
                g: 238,
                b: 238
            }
        );
    }

    #[test]
    fn inverse_and_hidden_flags_transform_cell_colors() {
        let overrides = Colors::default();
        let (fg, bg) = resolve_cell_colors(
            Color::Named(NamedColor::Foreground),
            Color::Named(NamedColor::Background),
            Flags::INVERSE,
            &overrides,
        );
        assert_eq!(fg, DEFAULT_BG);
        assert_eq!(bg, DEFAULT_FG);

        let (h_fg, h_bg) = resolve_cell_colors(
            Color::Named(NamedColor::Red),
            Color::Named(NamedColor::Background),
            Flags::HIDDEN,
            &overrides,
        );
        assert_eq!(h_fg, h_bg);
        assert_eq!(h_bg, DEFAULT_BG);
    }

    #[test]
    fn light_and_dark_palettes_resolve_distinct_high_contrast_defaults() {
        let overrides = Colors::default();
        let dark = TerminalPalette::dark();
        let light = TerminalPalette::light();

        assert_eq!(
            dark.resolve_color(Color::Named(NamedColor::Background), &overrides),
            DEFAULT_BG
        );
        assert_eq!(
            light.resolve_color(Color::Named(NamedColor::Background), &overrides),
            LIGHT_BG
        );
        assert_eq!(
            light.resolve_color(Color::Named(NamedColor::Foreground), &overrides),
            LIGHT_FG
        );
        assert_ne!(dark.default_bg, light.default_bg);
        assert_ne!(dark.default_fg, light.default_fg);
    }

    #[test]
    fn builds_terminal_palette_from_resolved_custom_theme() {
        let catalog = orbit_core::ThemeCatalog::builtins_only();
        let orbit_dark = catalog.find("orbit-dark").unwrap();
        assert_eq!(
            TerminalPalette::from_resolved_theme(orbit_dark),
            TerminalPalette::dark()
        );

        let orbit_light = catalog.find("orbit-light").unwrap();
        assert_eq!(
            TerminalPalette::from_resolved_theme(orbit_light),
            TerminalPalette::light()
        );

        let nordic = catalog.find("nordic-frost").unwrap();
        let nordic_pal = TerminalPalette::from_resolved_theme(nordic);
        assert_eq!(
            nordic_pal.default_bg,
            Rgb {
                r: 36,
                g: 41,
                b: 51
            }
        );
        assert_eq!(
            nordic_pal.ansi_16[6],
            Rgb {
                r: 136,
                g: 192,
                b: 208
            }
        );
        assert_ne!(nordic_pal, TerminalPalette::dark());
    }
}
