//! Turns the choices in `[look]` into something to draw: the color for the current theme, the
//! planet images and the picture that replaces the mark of an agent across the app.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

use iced::widget::canvas::{self, Frame, Path};
use iced::widget::image::Handle;
use iced::{Color, Point, Rectangle, Size};
use orbit_core::{
    AgentKind, LookConfig, PlanetColor, PlanetTexture, ProviderLook, ProviderPicture,
};

use crate::agent_map_art as art;
use crate::theme::{with_alpha, ThemeTokens};

/// Side of a picture kept in memory: enough for the largest planet on a dense screen.
pub const PICTURE_SIDE: u32 = 256;
/// Images kept at once. Going over it means many resizes or theme changes, so all are redrawn.
const MAX_SPRITES: usize = 160;

/// A picture chosen by the user, square and opaque.
#[derive(Clone)]
pub struct Picture {
    /// Its file in Orbit's folder. A new picture always gets a new name.
    pub name: String,
    rgb: Vec<u8>,
    side: usize,
    /// The same picture cut in a circle, for tabs and lists.
    round: Handle,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Picture").field(&self.name).finish()
    }
}

impl PartialEq for Picture {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Picture {
    /// Cuts the middle square out of `image`. Transparent parts become a neutral gray.
    pub fn new(name: String, image: &image::DynamicImage) -> Self {
        let square = image
            .resize_to_fill(
                PICTURE_SIDE,
                PICTURE_SIDE,
                image::imageops::FilterType::Triangle,
            )
            .into_rgba8();
        let mut rgb = Vec::with_capacity((PICTURE_SIDE * PICTURE_SIDE * 3) as usize);
        for pixel in square.pixels() {
            let alpha = pixel[3] as u32;
            for value in &pixel.0[..3] {
                rgb.push(((*value as u32 * alpha + 0x80 * (255 - alpha)) / 255) as u8);
            }
        }
        // Small, because icons are drawn without mipmaps.
        const ROUND: u32 = 96;
        let mut round =
            image::imageops::resize(&square, ROUND, ROUND, image::imageops::FilterType::Triangle);
        let half = ROUND as f32 / 2.0;
        for (x, y, pixel) in round.enumerate_pixels_mut() {
            let far = (x as f32 + 0.5 - half).hypot(y as f32 + 0.5 - half);
            pixel[3] = (pixel[3] as f32 * (half - far).clamp(0.0, 1.0)) as u8;
        }
        Self {
            name,
            rgb,
            side: PICTURE_SIDE as usize,
            round: Handle::from_rgba(ROUND, ROUND, round.into_raw()),
        }
    }

    pub fn round(&self) -> Handle {
        self.round.clone()
    }
}

/// Everything that decides how one planet is drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Skin {
    pub color: Color,
    pub texture: PlanetTexture,
    pub seed: usize,
    pub picture: Option<Arc<Picture>>,
}

#[derive(PartialEq, Eq, Hash)]
struct SpriteKey {
    color: [u8; 4],
    texture: PlanetTexture,
    seed: u32,
    light: bool,
    small: bool,
    side: usize,
    picture: Option<String>,
}

thread_local! {
    /// A new `Handle` for the same image would upload it again at every frame.
    static SPRITES: RefCell<HashMap<SpriteKey, Handle>> = RefCell::default();
}

impl Skin {
    /// The planet to draw in `side` points. `small` leaves out the glow around it.
    pub fn image(&self, light: bool, small: bool, side: f32) -> Handle {
        let side = art::sprite_size(side);
        let color = self.color.into_rgba8();
        let seed = self.seed as u32 % 6;
        let key = SpriteKey {
            color,
            texture: self.texture,
            seed,
            light,
            small,
            side,
            picture: self.picture.as_ref().map(|p| p.name.clone()),
        };
        SPRITES.with_borrow_mut(|sprites| {
            if let Some(handle) = sprites.get(&key) {
                return handle.clone();
            }
            if sprites.len() >= MAX_SPRITES {
                sprites.clear();
            }
            let pixels = art::planet_sprite(
                &art::Sprite {
                    color: [color[0], color[1], color[2]],
                    texture: self.texture,
                    light,
                    seed,
                    reach: self.reach(small),
                    skin: self.picture.as_ref().map(|p| art::Skin {
                        rgb: &p.rgb,
                        side: p.side,
                    }),
                },
                side,
            );
            let handle = Handle::from_rgba(side as u32, side as u32, pixels);
            sprites.insert(key, handle.clone());
            handle
        })
    }

    /// How many times larger than the planet its image is.
    pub fn reach(&self, small: bool) -> f32 {
        if small {
            art::small_reach(self.texture)
        } else {
            art::GLOW
        }
    }

    /// A small planet that fills the circle of `radius`, rings included.
    pub fn draw_small(
        &self,
        frame: &mut Frame,
        center: Point,
        radius: f32,
        light: bool,
        opacity: f32,
    ) {
        let side = 2.0 * radius;
        frame.draw_image(
            Rectangle::new(
                Point::new(center.x - radius, center.y - radius),
                Size::new(side, side),
            ),
            canvas::Image::new(self.image(light, true, side)).opacity(opacity),
        );
    }
}

/// A ball with the same light as the planets.
pub fn draw_ball(frame: &mut Frame, center: Point, radius: f32, color: Color) {
    frame.fill(&Path::circle(center, radius), color);
    frame.fill(
        &Path::circle(
            Point::new(center.x - radius * 0.3, center.y - radius * 0.3),
            radius * 0.42,
        ),
        with_alpha(Color::WHITE, 0.45 * color.a),
    );
}

/// The color in the current theme; `None` for [`PlanetColor::Auto`], which depends on who asks.
pub fn color_of(color: PlanetColor, accent: Color, light: bool) -> Option<Color> {
    let (on_dark, on_light) = match color {
        PlanetColor::Auto => return None,
        PlanetColor::Accent => return Some(accent),
        PlanetColor::Blue => (0x5E9CE8, 0x2F6FC0),
        PlanetColor::Cyan => (0x37B5C8, 0x16879A),
        PlanetColor::Moss => (0x7FAE6B, 0x4C7A3A),
        PlanetColor::Sand => (0xD8B47A, 0x94692A),
        PlanetColor::Orange => (0xE08B55, 0xB8622B),
        PlanetColor::Rust => (0xC9685A, 0x9C3F33),
        PlanetColor::Pink => (0xD9709F, 0xB0406F),
        PlanetColor::Purple => (0xBE7BDB, 0x8F47B0),
        PlanetColor::Gray => (0xA3ABBD, 0x667085),
        PlanetColor::Snow => (0xDCE6F5, 0x71839D),
    };
    let hex: u32 = if light { on_light } else { on_dark };
    Some(Color::from_rgb8(
        (hex >> 16) as u8,
        (hex >> 8) as u8,
        hex as u8,
    ))
}

/// Color of a project that has none chosen. Green, yellow and red stay out: on the map they are
/// states. The user may still pick a muted one.
fn project_color(hue: usize) -> PlanetColor {
    match hue % 6 {
        0 => PlanetColor::Accent,
        1 => PlanetColor::Cyan,
        2 => PlanetColor::Orange,
        3 => PlanetColor::Purple,
        4 => PlanetColor::Blue,
        _ => PlanetColor::Pink,
    }
}

/// The color picked by the user, the natural one of the texture or `fallback`.
fn resolve(
    color: PlanetColor,
    texture: PlanetTexture,
    fallback: PlanetColor,
    accent: Color,
    light: bool,
) -> Color {
    [color, texture.natural_color(), fallback]
        .into_iter()
        .find_map(|c| color_of(c, accent, light))
        .unwrap_or(accent)
}

/// The planet of a project; `hue` is its position in the list of projects.
pub fn project_skin(
    look: &orbit_core::PlanetLook,
    hue: usize,
    picture: Option<Arc<Picture>>,
    tokens: &ThemeTokens,
) -> Skin {
    let picture = picture.filter(|_| look.texture == PlanetTexture::Image);
    Skin {
        color: resolve(
            look.color,
            look.texture,
            project_color(hue),
            tokens.accent,
            tokens.is_light,
        ),
        texture: look.texture,
        seed: hue,
        picture,
    }
}

/// Planet of an agent without a choice: one texture for each, so they are told apart by shape and
/// not only by color.
fn agent_default(kind: Option<AgentKind>) -> (PlanetTexture, PlanetColor) {
    match kind {
        Some(AgentKind::Claude) => (PlanetTexture::Desert, PlanetColor::Orange),
        Some(AgentKind::Codex) => (PlanetTexture::Ocean, PlanetColor::Cyan),
        Some(AgentKind::Agy) => (PlanetTexture::Rings, PlanetColor::Blue),
        Some(AgentKind::Copilot) => (PlanetTexture::Storm, PlanetColor::Purple),
        Some(AgentKind::OpenCode) => (PlanetTexture::Rocky, PlanetColor::Gray),
        Some(AgentKind::Qwen) => (PlanetTexture::Ice, PlanetColor::Accent),
        None => (PlanetTexture::Smooth, PlanetColor::Gray),
    }
}

/// The planet of an agent.
pub fn agent_skin(
    look: &ProviderLook,
    kind: Option<AgentKind>,
    accent: Color,
    light: bool,
) -> Skin {
    let (texture, color) = agent_default(kind);
    // A picture belongs to the planet of a project; here it is its own choice.
    let chosen = !matches!(look.texture, PlanetTexture::Auto | PlanetTexture::Image);
    let fallback = if chosen { PlanetColor::Auto } else { color };
    let texture = if chosen { look.texture } else { texture };
    let color = if look.color.is_default() {
        fallback
    } else {
        look.color
    };
    Skin {
        color: resolve(color, texture, PlanetColor::Accent, accent, light),
        texture,
        seed: kind.map_or(5, |k| k as usize),
        picture: None,
    }
}

/// What replaces the official mark of one agent.
#[derive(Debug, Clone, PartialEq)]
struct Replacement {
    kind: AgentKind,
    look: ProviderLook,
    picture: Option<Arc<Picture>>,
    accent: Color,
}

/// Global, like the interface language, because the marks are drawn from many places. A change
/// shows on the next window draw.
fn replacements() -> &'static RwLock<Vec<Replacement>> {
    static ALL: OnceLock<RwLock<Vec<Replacement>>> = OnceLock::new();
    ALL.get_or_init(RwLock::default)
}

/// Uses the pictures chosen in `look` wherever an agent shows up.
pub fn use_provider_pictures(
    look: &LookConfig,
    pictures: &HashMap<String, Arc<Picture>>,
    accent: Color,
) {
    let next = AgentKind::ALL
        .iter()
        .filter_map(|kind| {
            let look = look.provider_of(*kind);
            let picture = look.image.as_ref().and_then(|n| pictures.get(n)).cloned();
            // A picture that is gone, or still loading, shows the official mark.
            let shown = match look.picture {
                ProviderPicture::Official => false,
                ProviderPicture::Image => picture.is_some(),
                ProviderPicture::Planet | ProviderPicture::Ball => true,
            };
            shown.then_some(Replacement {
                kind: *kind,
                look,
                picture,
                accent,
            })
        })
        .collect();
    *replacements()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = next;
}

/// Draws the picture chosen for `kind`, if any. `false` leaves the official mark to the caller.
pub fn draw_replacement(frame: &mut Frame, kind: AgentKind, area: Rectangle, light: bool) -> bool {
    let all = replacements()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(found) = all.iter().find(|r| r.kind == kind) else {
        return false;
    };
    let center = area.center();
    let radius = area.width.min(area.height) / 2.0;
    match (found.look.picture, &found.picture) {
        (ProviderPicture::Image, Some(picture)) => frame.draw_image(area, &picture.round()),
        (ProviderPicture::Ball, _) => {
            let skin = agent_skin(&found.look, Some(kind), found.accent, light);
            draw_ball(frame, center, radius * 0.86, skin.color);
        }
        _ => {
            let skin = agent_skin(&found.look, Some(kind), found.accent, light);
            skin.draw_small(frame, center, radius, light, 1.0);
        }
    }
    true
}

/// `kind` shows its official mark, which needs clear space around it.
pub fn is_official(kind: AgentKind) -> bool {
    replacements()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .all(|r| r.kind != kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_core::PlanetLook;

    fn tokens(id: &str) -> ThemeTokens {
        ThemeTokens::from_resolved(orbit_core::ThemeCatalog::builtins_only().find(id).unwrap())
    }

    fn luminance(color: Color) -> f32 {
        let [r, g, b, _] = color.into_linear();
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    /// WCAG 1.4.11: 3:1 for graphics against what is behind them.
    #[test]
    fn every_color_stands_out_in_the_light_and_dark_themes() {
        for id in ["orbit-dark", "orbit-light"] {
            let t = tokens(id);
            for color in PlanetColor::ALL {
                let Some(shown) = color_of(*color, t.accent, t.is_light) else {
                    continue;
                };
                let (a, b) = (luminance(shown), luminance(t.bg_root));
                let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(ratio >= 3.0, "{color:?} on {id}: {ratio:.2}");
            }
        }
    }

    #[test]
    fn a_texture_brings_its_color_until_another_is_picked() {
        let t = tokens("orbit-dark");
        let mut look = PlanetLook::default();
        let project = |look: &PlanetLook| project_skin(look, 1, None, &t).color;
        let color = |c| color_of(c, t.accent, false).unwrap();
        assert_eq!(project(&look), color(PlanetColor::Cyan));
        look.texture = PlanetTexture::Ocean;
        assert_eq!(project(&look), color(PlanetColor::Blue));
        look.color = PlanetColor::Purple;
        assert_eq!(project(&look), color(PlanetColor::Purple));
    }

    #[test]
    fn agents_without_a_choice_differ_by_texture() {
        let look = ProviderLook::default();
        let skins: Vec<_> = AgentKind::ALL
            .iter()
            .map(|kind| agent_skin(&look, Some(*kind), Color::WHITE, false).texture)
            .collect();
        for (i, texture) in skins.iter().enumerate() {
            assert!(!skins[..i].contains(texture));
        }
    }

    #[test]
    fn the_same_planet_keeps_its_image() {
        let skin = Skin {
            color: Color::from_rgb8(90, 120, 200),
            texture: PlanetTexture::Ocean,
            seed: 2,
            picture: None,
        };
        assert_eq!(
            skin.image(false, true, 22.0).id(),
            skin.image(false, true, 22.0).id()
        );
        assert_ne!(
            skin.image(false, true, 22.0).id(),
            skin.image(true, true, 22.0).id()
        );
    }

    #[test]
    fn a_picture_is_cut_square_and_loses_transparency() {
        let mut wide = image::RgbaImage::from_pixel(60, 20, image::Rgba([200, 10, 10, 255]));
        wide.put_pixel(30, 10, image::Rgba([0, 0, 0, 0]));
        let picture = Picture::new("a.png".into(), &image::DynamicImage::ImageRgba8(wide));
        assert_eq!(picture.rgb.len(), picture.side * picture.side * 3);
        assert!(picture.rgb[0] > 190 && picture.rgb[1] < 20);
    }
}
