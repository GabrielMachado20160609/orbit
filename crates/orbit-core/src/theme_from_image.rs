//! Build an Orbit theme from the colors of an image.
//!
//! The app decodes and downsizes the image; this module only sees RGB pixels, so the
//! color logic stays testable without an image decoder in `orbit-core`.

use std::collections::HashMap;

use crate::theme::{
    builtin_theme_file, HexColor, ThemeAccentConfig, ThemeAppearance, ThemeColorsConfig, ThemeFile,
    ThemeTerminalConfig, ThemeTextConfig, LIGHT_THEME_ID,
};
use crate::DEFAULT_THEME_ID;

/// Colors picked from an image.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImagePalette {
    /// The most common color (drives the background hue).
    pub dominant: HexColor,
    /// The most vivid color that is common enough to be noticed (drives the accent).
    pub accent: HexColor,
    /// Mean perceived brightness of the image in `0.0..=1.0`.
    pub average_luma: f32,
}

#[derive(Default)]
struct Bucket {
    count: u64,
    r: u64,
    g: u64,
    b: u64,
}

impl Bucket {
    fn color(&self) -> HexColor {
        let n = self.count.max(1);
        HexColor::rgb((self.r / n) as u8, (self.g / n) as u8, (self.b / n) as u8)
    }
}

/// Group pixels into coarse color buckets and pick the dominant and accent colors.
///
/// Returns `None` when `pixels` is empty.
pub fn extract_palette(pixels: &[[u8; 3]]) -> Option<ImagePalette> {
    if pixels.is_empty() {
        return None;
    }

    let mut buckets: HashMap<(u8, u8, u8), Bucket> = HashMap::new();
    let mut luma_sum = 0.0f64;
    for &[r, g, b] in pixels {
        let bucket = buckets.entry((r >> 4, g >> 4, b >> 4)).or_default();
        bucket.count += 1;
        bucket.r += u64::from(r);
        bucket.g += u64::from(g);
        bucket.b += u64::from(b);
        luma_sum += f64::from(HexColor::rgb(r, g, b).luma());
    }
    let total = pixels.len() as u64;
    let average_luma = (luma_sum / total as f64) as f32;

    let mut sorted: Vec<&Bucket> = buckets.values().collect();
    // Ties broken by color so the result never depends on hash order.
    sorted.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.color().to_hex().cmp(&b.color().to_hex()))
    });
    let dominant = sorted[0].color();

    let min_count = (total / 500).max(1);
    let mut best: Option<(f32, HexColor)> = None;
    for bucket in &sorted {
        if bucket.count < min_count {
            continue;
        }
        let color = bucket.color();
        let (_, s, l) = color.to_hsl();
        if s < 0.25 || !(0.18..=0.88).contains(&l) {
            continue;
        }
        let lightness_fit = (1.0 - (l - 0.55).abs() * 1.6).max(0.05);
        let score = (bucket.count as f32).sqrt() * s * s * lightness_fit;
        if best.is_none_or(|(top, _)| score > top) {
            best = Some((score, color));
        }
    }

    let accent = match best {
        Some((_, color)) => color,
        None => {
            // Grey or very dark images: keep the dominant hue but make it usable.
            let (h, s, _) = dominant.to_hsl();
            if s < 0.05 {
                HexColor::from_hsl(220.0, 0.55, 0.6)
            } else {
                HexColor::from_hsl(h, 0.55, 0.6)
            }
        }
    };

    Some(ImagePalette {
        dominant,
        accent,
        average_luma,
    })
}

/// Move `color` in lightness (up when `lighter`) until it reaches `min_ratio` against `bg`.
fn ensure_contrast(color: HexColor, bg: HexColor, min_ratio: f32, lighter: bool) -> HexColor {
    let (h, s, mut l) = color.to_hsl();
    let mut out = color;
    for _ in 0..100 {
        if out.contrast_ratio(bg) >= min_ratio {
            break;
        }
        l = if lighter {
            (l + 0.01).min(1.0)
        } else {
            (l - 0.01).max(0.0)
        };
        out = HexColor::from_hsl(h, s, l);
    }
    out
}

/// Build a complete theme from the colors of an image.
///
/// Bright images give a light theme, everything else a dark one. Text colors are
/// adjusted until they meet WCAG AA contrast on every surface, and the accent until it
/// reaches 3:1 against the background.
pub fn theme_from_palette(name: &str, palette: &ImagePalette) -> ThemeFile {
    let is_light = palette.average_luma > 0.62;
    let base_id = if is_light {
        LIGHT_THEME_ID
    } else {
        DEFAULT_THEME_ID
    };
    let mut file = builtin_theme_file(base_id).expect("built-in base theme exists");

    let (hue, dominant_sat, _) = palette.dominant.to_hsl();
    let sat = (dominant_sat * 0.45).min(0.30);
    let tone = |l: f32| HexColor::from_hsl(hue, sat, l);

    let (bg, chrome, sidebar, surface, surface_alt, input) = if is_light {
        (
            tone(0.965),
            tone(0.925),
            tone(0.945),
            tone(0.99),
            tone(0.94),
            tone(0.99),
        )
    } else {
        (
            tone(0.085),
            tone(0.06),
            tone(0.085),
            tone(0.115),
            tone(0.105),
            tone(0.125),
        )
    };

    let text_sat = sat.min(0.12);
    let surfaces = [bg, chrome, sidebar, surface, surface_alt, input];
    let readable = |color: HexColor, ratio: f32| {
        surfaces
            .iter()
            .fold(color, |c, s| ensure_contrast(c, *s, ratio, !is_light))
    };
    let (primary, secondary, muted) = if is_light {
        (
            readable(HexColor::from_hsl(hue, text_sat, 0.12), 7.0),
            readable(HexColor::from_hsl(hue, text_sat, 0.30), 4.5),
            readable(HexColor::from_hsl(hue, text_sat, 0.42), 4.5),
        )
    } else {
        (
            readable(HexColor::from_hsl(hue, text_sat, 0.93), 7.0),
            readable(HexColor::from_hsl(hue, text_sat, 0.72), 4.5),
            readable(HexColor::from_hsl(hue, text_sat, 0.56), 4.5),
        )
    };

    let (accent_hue, accent_sat, _) = palette.accent.to_hsl();
    let accent_sat = accent_sat.clamp(0.45, 0.9);
    let accent_l = if is_light { 0.42 } else { 0.66 };
    let accent = ensure_contrast(
        HexColor::from_hsl(accent_hue, accent_sat, accent_l),
        bg,
        3.0,
        !is_light,
    );
    let (_, _, accent_l) = accent.to_hsl();
    let shift = |delta: f32| HexColor::from_hsl(accent_hue, accent_sat, accent_l + delta);
    let (hover, pressed) = if is_light {
        (shift(-0.06), shift(-0.12))
    } else {
        (shift(0.07), shift(-0.06))
    };

    file.name = name.to_string();
    file.appearance = Some(if is_light {
        ThemeAppearance::Light
    } else {
        ThemeAppearance::Dark
    });
    file.colors = ThemeColorsConfig {
        bg,
        chrome: Some(chrome),
        sidebar,
        surface,
        surface_alt,
        input,
        surface_pressed: None,
        divider: None,
        border_subtle: None,
        border_strong: None,
        border_active: Some(accent),
        backdrop: file.colors.backdrop,
        shadow: file.colors.shadow,
    };
    file.text = ThemeTextConfig {
        primary,
        secondary,
        muted,
    };
    file.accent = ThemeAccentConfig {
        base: accent,
        hover,
        pressed,
        soft: None,
        on_accent: Some(accent.best_on_color(chrome)),
    };
    file.terminal = ThemeTerminalConfig {
        bg: Some(bg),
        fg: Some(primary),
        cursor: Some(accent),
        selection_bg: None,
    };
    if !is_light {
        file.ansi.black = input;
        file.ansi.bright_black = muted;
        file.ansi.white = secondary;
        file.ansi.bright_white = primary;
    }
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(color: [u8; 3], n: usize) -> Vec<[u8; 3]> {
        vec![color; n]
    }

    #[test]
    fn empty_image_has_no_palette() {
        assert!(extract_palette(&[]).is_none());
    }

    #[test]
    fn dominant_and_accent_come_from_the_image() {
        // Mostly dark navy with a small orange highlight.
        let mut pixels = fill([12, 20, 48], 900);
        pixels.extend(fill([240, 130, 30], 100));
        let palette = extract_palette(&pixels).unwrap();
        let (dom_h, _, _) = palette.dominant.to_hsl();
        let (acc_h, acc_s, _) = palette.accent.to_hsl();
        assert!((200.0..260.0).contains(&dom_h), "dominant hue {dom_h}");
        assert!((15.0..45.0).contains(&acc_h), "accent hue {acc_h}");
        assert!(acc_s > 0.5);
        assert!(palette.average_luma < 0.3);
    }

    #[test]
    fn grey_image_still_gets_an_accent() {
        let palette = extract_palette(&fill([128, 128, 128], 50)).unwrap();
        let (_, s, _) = palette.accent.to_hsl();
        assert!(s > 0.4);
    }

    #[test]
    fn dark_image_gives_readable_dark_theme() {
        let mut pixels = fill([12, 20, 48], 900);
        pixels.extend(fill([240, 130, 30], 100));
        let palette = extract_palette(&pixels).unwrap();
        let theme = theme_from_palette("Navy", &palette);
        assert_eq!(theme.name, "Navy");
        assert_eq!(theme.appearance, Some(ThemeAppearance::Dark));
        for surface in [theme.colors.bg, theme.colors.surface, theme.colors.input] {
            assert!(theme.text.primary.contrast_ratio(surface) >= 7.0);
            assert!(theme.text.muted.contrast_ratio(surface) >= 4.5);
        }
        assert!(theme.accent.base.contrast_ratio(theme.colors.bg) >= 3.0);
        // Round-trips through the theme file format.
        let toml = theme.to_documented_toml().unwrap();
        let parsed = ThemeFile::from_toml_str(&toml).unwrap();
        assert_eq!(parsed, theme);
    }

    #[test]
    fn bright_image_gives_readable_light_theme() {
        let mut pixels = fill([245, 240, 225], 900);
        pixels.extend(fill([40, 150, 90], 100));
        let palette = extract_palette(&pixels).unwrap();
        let theme = theme_from_palette("Areia", &palette);
        assert_eq!(theme.appearance, Some(ThemeAppearance::Light));
        for surface in [
            theme.colors.bg,
            theme.colors.surface,
            theme.colors.chrome.unwrap(),
        ] {
            assert!(theme.text.primary.contrast_ratio(surface) >= 7.0);
            assert!(theme.text.muted.contrast_ratio(surface) >= 4.5);
        }
        assert!(theme.accent.base.contrast_ratio(theme.colors.bg) >= 3.0);
    }
}
