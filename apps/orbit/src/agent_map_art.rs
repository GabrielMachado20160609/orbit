//! Arte do mapa da Órbita calculada em código: a esfera de cada projeto e o céu de fundo. Só
//! contas, sem tipos do iced. As texturas nascem destas contas: não há arquivo de imagem de
//! terceiros.

use orbit_core::PlanetTexture;

/// Quantas vezes a imagem (com o brilho em volta) é maior que o planeta.
pub const GLOW: f32 = 1.6;

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

/// Ruído estável em `0..1` para um par de inteiros.
fn hash(x: u32, y: u32) -> f32 {
    let mut h = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77);
    h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
    h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
    ((h ^ (h >> 15)) >> 8) as f32 / (1u32 << 24) as f32
}

/// Ruído suave: interpola os vizinhos de [`hash`].
fn noise(x: f32, y: f32, seed: u32) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (sx, sy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let at = |dx: f32, dy: f32| {
        hash(
            ((x0 + dx) as i32 as u32).wrapping_add(seed.wrapping_mul(131)),
            (y0 + dy) as i32 as u32,
        )
    };
    let top = at(0.0, 0.0) + (at(1.0, 0.0) - at(0.0, 0.0)) * sx;
    let bottom = at(0.0, 1.0) + (at(1.0, 1.0) - at(0.0, 1.0)) * sx;
    top + (bottom - top) * sy
}

/// O lado da imagem para desenhar um planeta em `side` pontos. O renderizador não usa mipmaps,
/// então a imagem não pode ser muito maior que o desenho; a folga cobre telas em 150%.
pub fn sprite_size(side: f32) -> usize {
    let pixels = side * 1.5;
    // Passos menores nos tamanhos de ícone, onde 32 pixels a mais já borram.
    let step = if pixels <= 64.0 { 8.0 } else { 32.0 };
    ((pixels / step).ceil() as usize * step as usize).clamp(16, 256)
}

/// Quantas vezes a imagem é maior que a esfera quando ela é pequena (agentes e ícones): sem
/// brilho em volta, e com lugar para os anéis.
pub fn small_reach(texture: PlanetTexture) -> f32 {
    if texture == PlanetTexture::Rings {
        RING_OUTER
    } else {
        1.06
    }
}

/// Uma imagem quadrada em RGB, para vestir um planeta.
pub struct Skin<'a> {
    pub rgb: &'a [u8],
    pub side: usize,
}

impl Skin<'_> {
    /// Cor em `u`, `v` (`0..1`), com os pixels vizinhos misturados.
    fn at(&self, u: f32, v: f32) -> [f32; 3] {
        let last = (self.side - 1) as f32;
        let (x, y) = (u.clamp(0.0, 1.0) * last, v.clamp(0.0, 1.0) * last);
        let (x0, y0) = (x as usize, y as usize);
        let pixel = |x: usize, y: usize| {
            let i = (y.min(self.side - 1) * self.side + x.min(self.side - 1)) * 3;
            [0, 1, 2].map(|c| self.rgb[i + c] as f32 / 255.0)
        };
        let top = mix(pixel(x0, y0), pixel(x0 + 1, y0), x.fract());
        let bottom = mix(pixel(x0, y0 + 1), pixel(x0 + 1, y0 + 1), x.fract());
        mix(top, bottom, y.fract())
    }
}

/// O que desenhar em [`planet_sprite`].
pub struct Sprite<'a> {
    pub color: [u8; 3],
    pub texture: PlanetTexture,
    /// Tema claro.
    pub light: bool,
    pub seed: u32,
    /// Quantas vezes a imagem é maior que a esfera; com [`GLOW`] há um brilho em volta.
    pub reach: f32,
    pub skin: Option<Skin<'a>>,
}

/// Os anéis, em raios da esfera, e a altura deles, vistos quase de lado.
const RING_INNER: f32 = 1.22;
const RING_OUTER: f32 = 1.56;
const RING_FLAT: f32 = 0.3;
const BLACK: [f32; 3] = [0.0; 3];
const WHITE: [f32; 3] = [1.0; 3];

/// Soma três camadas de [`noise`], da mancha grande ao detalhe.
fn clouds(x: f32, y: f32, seed: u32) -> f32 {
    noise(x, y, seed) * 0.55
        + noise(x * 2.1 + 5.3, y * 2.1 + 1.7, seed + 1) * 0.3
        + noise(x * 4.3 + 9.1, y * 4.3 + 6.2, seed + 2) * 0.15
}

fn step(from: f32, to: f32, value: f32) -> f32 {
    let t = ((value - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Distâncias ao ponto mais perto e ao segundo mais perto de uma malha irregular, e o número do
/// primeiro: servem às crateras, ao gelo e às rachaduras da lava.
fn cells(x: f32, y: f32, seed: u32) -> (f32, f32, f32) {
    let (cx, cy) = (x.floor(), y.floor());
    let (mut near, mut second, mut id) = (9.0_f32, 9.0_f32, 0.0);
    for dy in -1..=1 {
        for dx in -1..=1 {
            let (gx, gy) = (cx + dx as f32, cy + dy as f32);
            let (kx, ky) = (gx as i32 as u32, gy as i32 as u32);
            let salt = seed.wrapping_mul(977);
            let px = gx + 0.15 + 0.7 * hash(kx.wrapping_add(salt), ky);
            let py = gy + 0.15 + 0.7 * hash(kx, ky.wrapping_add(salt + 31));
            let d = (px - x).hypot(py - y);
            if d < near {
                second = near;
                near = d;
                id = hash(kx.wrapping_add(salt + 7), ky.wrapping_add(13));
            } else if d < second {
                second = d;
            }
        }
    }
    (near, second, id)
}

/// Clareia (`tone` positivo) ou escurece a cor.
fn shade(base: [f32; 3], tone: f32) -> [f32; 3] {
    if tone > 0.0 {
        mix(base, WHITE, tone)
    } else {
        mix(base, BLACK, -tone)
    }
}

/// A cor da superfície em `lon`, `lat` e quanto ela brilha sozinha, sem depender da luz.
fn surface(
    texture: PlanetTexture,
    base: [f32; 3],
    lon: f32,
    lat: f32,
    seed: u32,
) -> ([f32; 3], f32) {
    let bands = |amount: f32| {
        let warp = noise(lon * 2.2, lat * 3.0, seed) - 0.5;
        let bands = noise((lat + warp * 0.35) * 5.5, seed as f32 + 0.5, seed) - 0.5;
        let grain = noise(lon * 7.0, lat * 11.0, seed + 7) - 0.5;
        shade(base, (bands * 0.75 + grain * 0.3) * 0.8 * amount)
    };
    let color = match texture {
        PlanetTexture::Auto | PlanetTexture::Image => bands(1.0),
        PlanetTexture::Bands => {
            // Faixas de larguras diferentes, quase retas, de um gigante gasoso.
            let edge = (noise(lon * 5.0, lat * 9.0, seed) - 0.5) * 0.05;
            let at = lat + edge;
            let wide = noise(at * 4.2 + 3.0, seed as f32 + 0.5, seed) - 0.5;
            let thin = noise(at * 13.0, seed as f32 + 2.5, seed) - 0.5;
            let grain = noise(lon * 4.0, lat * 22.0, seed + 7) - 0.5;
            shade(base, wide * 1.05 + thin * 0.4 + grain * 0.12)
        }
        PlanetTexture::Rings => bands(0.7),
        PlanetTexture::Storm => {
            // Faixas fortes que se enrolam em volta de uma mancha oval.
            let (dx, dy) = ((lon - 0.3) / 0.42, (lat - 0.3) / 0.27);
            let d = dx.hypot(dy);
            let pull = (-d * d * 0.8).exp();
            let turn = noise(lon * 3.0 + lat, lat * 4.0, seed) - 0.5;
            let wave = ((lat + turn * 0.22 + pull * dx * 0.2) * 13.0 + seed as f32).sin();
            let around = shade(base, wave * 0.26 + turn * 0.18);
            let eye = shade(base, 0.4 + 0.14 * (d * 9.0).sin());
            let rim = step(1.18, 1.0, d) * step(0.86, 1.0, d);
            mix(
                mix(around, eye, step(1.06, 0.94, d)),
                shade(base, -0.45),
                rim * 0.7,
            )
        }
        PlanetTexture::Ocean => {
            let height = clouds(lon * 1.9 + 3.1, lat * 1.9, seed);
            let sea = shade(base, -0.12 - 0.3 * step(0.5, 0.25, height));
            let coast = mix(base, WHITE, 0.35);
            // Terra na cor de areia, puxada para a cor do mar, então serve a qualquer cor.
            let sand = mix([0.86, 0.79, 0.58], base, 0.22);
            let land = shade(sand, -0.42 * step(0.55, 0.72, height));
            let ground = mix(
                mix(sea, coast, step(0.485, 0.515, height)),
                land,
                step(0.515, 0.535, height),
            );
            let veil = clouds(lon * 1.6 + lat * 0.5 + 11.0, lat * 4.2, seed + 40);
            mix(ground, WHITE, step(0.56, 0.72, veil) * 0.85)
        }
        PlanetTexture::Rocky => {
            let dust = clouds(lon * 2.2, lat * 2.2, seed) - 0.5;
            let mut tone = dust * 0.9 - 0.04;
            // Crateras grandes e pequenas: fundo escuro, borda acesa do lado da luz.
            for (scale, depth) in [(1.7, 1.0), (3.6, 0.6)] {
                let (x, y) = (lon * scale + 2.0, lat * scale + 5.0);
                let (near, _, id) = cells(x, y, seed + scale as u32);
                let radius = 0.16 + 0.24 * id;
                let (lit, _, _) = cells(x + 0.07, y + 0.07, seed + scale as u32);
                let d = near / radius;
                tone -= step(1.0, 0.75, d) * 0.3 * depth;
                tone +=
                    step(1.32, 1.05, d) * step(0.8, 1.0, d) * (0.1 + (lit - near) * 3.6) * depth;
            }
            shade(base, tone.clamp(-0.6, 0.55))
        }
        PlanetTexture::Desert => {
            let sway =
                noise(lon * 1.3, lat * 1.6, seed) * 1.6 + noise(lon * 3.1, lat, seed + 3) * 0.5;
            let crest = ((lat * 1.25 + sway * 0.55 + lon * 0.25) * 17.0).sin();
            let grain = noise(lon * 15.0, lat * 15.0, seed + 9) - 0.5;
            let wide = clouds(lon * 1.2, lat * 1.2, seed + 5) - 0.5;
            shade(base, crest.powi(3) * 0.22 + wide * 0.75 + grain * 0.08)
        }
        PlanetTexture::Ice => {
            let ice = mix(base, WHITE, 0.45);
            let wide = clouds(lon * 1.5, lat * 1.5, seed) - 0.5;
            let bend = noise(lon * 3.0, lat * 3.0, seed + 4) * 0.35;
            let (near, second, id) = cells(lon * 1.5 + bend, lat * 1.5 - bend, seed);
            let crack = step(0.075, 0.0, second - near);
            let plate = shade(ice, (id - 0.5) * 0.3 + wide * 0.5);
            mix(plate, mix(base, BLACK, 0.45), crack * 0.75)
        }
        PlanetTexture::Lava => {
            let rough = clouds(lon * 3.2, lat * 3.2, seed) - 0.5;
            let crust = shade(mix(base, [0.07, 0.05, 0.06], 0.87), rough * 0.35);
            let bend = noise(lon * 3.4, lat * 3.4, seed + 4) * 0.5;
            let (near, second, _) = cells(lon * 1.8 + bend, lat * 1.8 + bend, seed);
            let gap = second - near;
            // Rios largos em alguns lugares, só uma rachadura em outros.
            let wide = 0.13 + 0.34 * step(0.42, 0.62, clouds(lon * 1.1 + 4.0, lat * 1.1, seed + 8));
            let heat = step(wide, 0.0, gap);
            let hot = mix(base, [1.0, 0.95, 0.72], step(wide * 0.5, 0.0, gap) * 0.65);
            return (mix(crust, hot, heat), heat);
        }
        PlanetTexture::Smooth => base,
    };
    (color, 0.0)
}

/// O planeta em RGBA (sem alfa pré-multiplicado): uma esfera iluminada de cima, à esquerda, com a
/// textura pedida, borda de atmosfera e, se houver lugar, um brilho em volta.
pub fn planet_sprite(sprite: &Sprite, size: usize) -> Vec<u8> {
    if size > 96 {
        return draw_planet(sprite, size);
    }
    // Pequeno, o detalhe da textura é menor que um pixel: desenha maior e tira a média.
    const TIMES: usize = 3;
    let big = draw_planet(sprite, size * TIMES);
    let mut out = Vec::with_capacity(size * size * 4);
    for y in 0..size {
        for x in 0..size {
            let (mut rgb, mut alpha) = ([0_u32; 3], 0_u32);
            for i in 0..TIMES * TIMES {
                let (px, py) = (x * TIMES + i % TIMES, y * TIMES + i / TIMES);
                let pixel = &big[(py * size * TIMES + px) * 4..][..4];
                let a = pixel[3] as u32;
                alpha += a;
                for c in 0..3 {
                    rgb[c] += pixel[c] as u32 * a;
                }
            }
            out.extend(rgb.map(|c| c.checked_div(alpha).unwrap_or(0) as u8));
            out.push((alpha / (TIMES * TIMES) as u32) as u8);
        }
    }
    out
}

fn draw_planet(sprite: &Sprite, size: usize) -> Vec<u8> {
    let Sprite {
        texture,
        light,
        seed,
        reach,
        ..
    } = *sprite;
    let base = sprite.color.map(|c| c as f32 / 255.0);
    let atmosphere = mix(base, WHITE, 0.55);
    let (lx, ly, lz) = (-0.62_f32, -0.55_f32, 0.56_f32);
    let half = size as f32 / 2.0;
    let radius = half / reach;
    let ringed = texture == PlanetTexture::Rings;
    let mut out = Vec::with_capacity(size * size * 4);
    for py in 0..size {
        for px in 0..size {
            let x = (px as f32 + 0.5 - half) / radius;
            let y = (py as f32 + 0.5 - half) / radius;
            let d = x.hypot(y);
            // Quanto o ponto olha para a luz, visto de frente.
            let facing = if d > 0.0 {
                ((x * lx + y * ly) / d / lx.hypot(ly)) * 0.5 + 0.5
            } else {
                0.5
            };
            let halo = if reach >= GLOW {
                let strength = if light { 0.3 } else { 0.2 };
                let fall = ((GLOW - d.max(1.0)) / (GLOW - 1.0)).clamp(0.0, 1.0);
                fall.powf(2.4) * strength * (0.3 + 0.7 * facing)
            } else {
                0.0
            };
            // Cobertura da esfera no pixel, para a borda não serrilhar.
            let inside = ((1.0 - d) * radius / 1.5 + 0.5).clamp(0.0, 1.0);
            let body = if inside > 0.0 {
                let k = 1.0 / d.max(1.0);
                let (x, y) = (x * k, y * k);
                let z = (1.0 - x * x - y * y).max(0.0).sqrt();
                let (ground, own_light) = match &sprite.skin {
                    Some(skin) => {
                        // A imagem de frente, esticada para as bordas como numa esfera.
                        let bulge = 1.0 / (0.55 + 0.45 * z) / 1.82;
                        (skin.at(0.5 + x * bulge * 0.98, 0.5 + y * bulge * 0.98), 0.0)
                    }
                    None => {
                        // Inclinada como a órbita; acompanha a curva.
                        let lat = (y * 0.94 + x * 0.35) / (0.55 + 0.45 * z);
                        let lon = (x * 0.94 - y * 0.35) / (0.55 + 0.45 * z);
                        surface(texture, base, lon, lat, seed)
                    }
                };
                let night = if light {
                    mix(ground, BLACK, 0.45)
                } else {
                    mix(ground, [0.01, 0.01, 0.04], 0.86)
                };
                let diffuse = (x * lx + y * ly + z * lz).max(0.0);
                let day = (diffuse * 1.25).min(1.0).powf(0.85);
                // Uma foto precisa ser reconhecida também do lado da sombra.
                let ambient = match (&sprite.skin, light) {
                    (Some(_), _) => 0.5,
                    (None, true) => 0.35,
                    (None, false) => 0.08,
                };
                let lit = mix(night, ground, ambient + (1.0 - ambient) * day);
                let lit = mix(lit, ground, own_light);
                let shine = mix(lit, WHITE, diffuse.powi(10) * 0.3);
                let rim = (1.0 - z).powf(2.2) * (0.12 + 0.88 * facing.powi(2));
                mix(shine, atmosphere, rim * 0.95)
            } else {
                atmosphere
            };
            let alpha = inside + halo * (1.0 - inside);
            let rgb = if alpha > 0.0 {
                mix(
                    mix(base, WHITE, 0.25),
                    body,
                    if inside > 0.0 { inside / alpha } else { 0.0 },
                )
            } else {
                base
            };
            let (rgb, alpha) = if ringed {
                ring_over(rgb, alpha, inside, (x, y), (base, light, radius))
            } else {
                (rgb, alpha)
            };
            out.extend(rgb.map(|c| (c * 255.0).round() as u8));
            out.push((alpha * 255.0).round() as u8);
        }
    }
    out
}

/// Põe os anéis num pixel: por cima da esfera na metade da frente, por trás dela na de trás.
fn ring_over(
    under: [f32; 3],
    alpha: f32,
    inside: f32,
    (x, y): (f32, f32),
    (base, light, radius): ([f32; 3], bool, f32),
) -> ([f32; 3], f32) {
    // Inclinado como as órbitas, subindo para a direita.
    let (along, across) = (x * 0.94 - y * 0.34, (x * 0.34 + y * 0.94) / RING_FLAT);
    let r = along.hypot(across);
    let soft = 1.2 / radius;
    let mut cover = step(RING_INNER - soft, RING_INNER + soft, r)
        * step(RING_OUTER, RING_OUTER - 2.0 * soft, r);
    let gap = (r - 1.42).abs();
    cover *= 1.0 - 0.75 * step(0.035, 0.012, gap);
    let front = across > 0.0;
    if !front {
        cover *= 1.0 - inside;
    }
    if cover <= 0.0 {
        return (under, alpha);
    }
    let stripe = 0.5 + 0.5 * (r * 46.0).sin();
    let ring = if light {
        shade(base, -0.1 - 0.25 * stripe)
    } else {
        shade(base, 0.45 - 0.25 * stripe)
    };
    cover *= 0.92;
    let total = cover + alpha * (1.0 - cover);
    (mix(under, ring, cover / total), total)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Star {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    /// Opacidade em `0..1`, no tema escuro.
    pub alpha: f32,
}

/// Estrelas de um céu `width` x `height`. Cada lugar da tela tem sempre a mesma, então mudar o
/// tamanho da janela só mostra mais ou menos céu.
pub fn stars(width: f32, height: f32) -> Vec<Star> {
    const CELL: f32 = 34.0;
    let mut out = Vec::new();
    let (columns, rows) = ((width / CELL).ceil() as u32, (height / CELL).ceil() as u32);
    for row in 0..rows {
        for column in 0..columns {
            let pick = |salt: u32| hash(column.wrapping_add(salt * 7919), row);
            if pick(0) > 0.62 {
                continue;
            }
            let x = (column as f32 + pick(1)) * CELL;
            let y = (row as f32 + pick(2)) * CELL;
            if x >= width || y >= height {
                continue;
            }
            // A maioria é pequena e fraca; poucas se destacam.
            let size = pick(3).powi(5);
            out.push(Star {
                x,
                y,
                radius: 0.5 + 1.1 * size,
                alpha: 0.12 + 0.3 * pick(4) + 0.45 * size,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sprite(texture: PlanetTexture, light: bool, reach: f32) -> Sprite<'static> {
        Sprite {
            color: [123, 147, 255],
            texture,
            light,
            seed: 1,
            reach,
            skin: None,
        }
    }

    #[test]
    fn a_sprite_is_opaque_in_the_middle_and_clear_in_the_corner() {
        let size = sprite_size(120.0);
        assert_eq!(size, 192);
        assert_eq!(sprite_size(14.0), 24);
        for texture in PlanetTexture::ALL {
            for reach in [GLOW, small_reach(*texture)] {
                let pixels = planet_sprite(&sprite(*texture, false, reach), size);
                assert_eq!(pixels.len(), size * size * 4);
                let alpha = |x: usize, y: usize| pixels[(y * size + x) * 4 + 3];
                assert_eq!(alpha(size / 2, size / 2), 255, "{texture:?}");
                assert_eq!(alpha(0, 0), 0, "{texture:?}");
            }
        }
    }

    #[test]
    fn every_texture_looks_different_from_the_others() {
        // `Auto` são as faixas e `Image` só existe com uma imagem.
        let own: Vec<_> = PlanetTexture::ALL
            .iter()
            .filter(|t| !matches!(t, PlanetTexture::Auto | PlanetTexture::Image))
            .map(|t| planet_sprite(&sprite(*t, false, GLOW), 64))
            .collect();
        for (i, one) in own.iter().enumerate() {
            for other in &own[..i] {
                let changed = one.iter().zip(other).filter(|(a, b)| a.abs_diff(**b) > 8);
                assert!(changed.count() > 1_000);
            }
        }
    }

    #[test]
    fn a_picture_dresses_the_planet() {
        // Metade de cima vermelha, metade de baixo azul.
        let rgb: Vec<u8> = (0..16 * 16)
            .flat_map(|i| {
                if i < 128 {
                    [220, 20, 20]
                } else {
                    [20, 20, 220]
                }
            })
            .collect();
        let dressed = Sprite {
            skin: Some(Skin {
                rgb: &rgb,
                side: 16,
            }),
            ..sprite(PlanetTexture::Image, false, 1.06)
        };
        let pixels = planet_sprite(&dressed, 64);
        let at = |x: usize, y: usize| &pixels[(y * 64 + x) * 4..][..3];
        assert!(at(32, 16)[0] > at(32, 16)[2]);
        assert!(at(32, 46)[2] > at(32, 46)[0]);
    }

    #[test]
    fn stars_stay_put_when_the_map_grows() {
        let small = stars(400.0, 300.0);
        let big = stars(900.0, 700.0);
        assert!(small.iter().all(|s| s.x < 400.0 && s.y < 300.0));
        assert!(small.iter().all(|s| big.contains(s)));
        assert!(small.len() < big.len());
    }
}
