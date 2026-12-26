//! Arte do mapa da Órbita calculada em código: a esfera de cada projeto e o céu de fundo. Só
//! contas, sem tipos do iced.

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
    (((side * 1.5 / 32.0).ceil() as usize) * 32).clamp(64, 256)
}

/// O planeta em RGBA (sem alfa pré-multiplicado): uma esfera iluminada de cima, à esquerda, com
/// faixas, borda de atmosfera e um brilho em volta. `light` é o tema claro.
pub fn planet_sprite(color: [u8; 3], light: bool, seed: u32, size: usize) -> Vec<u8> {
    let base = color.map(|c| c as f32 / 255.0);
    let white = [1.0; 3];
    let night = if light {
        mix(base, [0.0; 3], 0.45)
    } else {
        mix(base, [0.01, 0.01, 0.04], 0.86)
    };
    let atmosphere = mix(base, white, 0.55);
    let (lx, ly, lz) = (-0.62_f32, -0.55_f32, 0.56_f32);
    let half = size as f32 / 2.0;
    let radius = half / GLOW;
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
            let strength = if light { 0.3 } else { 0.2 };
            let fall = ((GLOW - d.max(1.0)) / (GLOW - 1.0)).clamp(0.0, 1.0);
            let halo = fall.powf(2.4) * strength * (0.3 + 0.7 * facing);
            // Cobertura da esfera no pixel, para a borda não serrilhar.
            let inside = ((1.0 - d) * radius / 1.5 + 0.5).clamp(0.0, 1.0);
            let body = if inside > 0.0 {
                let k = 1.0 / d.max(1.0);
                let (x, y) = (x * k, y * k);
                let z = (1.0 - x * x - y * y).max(0.0).sqrt();
                // Faixas inclinadas como a órbita, tortas pelo ruído; acompanham a curva.
                let lat = (y * 0.94 + x * 0.35) / (0.55 + 0.45 * z);
                let lon = (x * 0.94 - y * 0.35) / (0.55 + 0.45 * z);
                let warp = noise(lon * 2.2, lat * 3.0, seed) - 0.5;
                let bands = noise((lat + warp * 0.35) * 5.5, seed as f32 + 0.5, seed) - 0.5;
                let grain = noise(lon * 7.0, lat * 11.0, seed + 7) - 0.5;
                let tone = bands * 0.75 + grain * 0.3;
                let surface = if tone > 0.0 {
                    mix(base, white, tone * 0.8)
                } else {
                    mix(base, [0.0; 3], -tone * 0.8)
                };
                let diffuse = (x * lx + y * ly + z * lz).max(0.0);
                let day = (diffuse * 1.25).min(1.0).powf(0.85);
                let ambient = if light { 0.35 } else { 0.08 };
                let lit = mix(night, surface, ambient + (1.0 - ambient) * day);
                let shine = mix(lit, white, diffuse.powi(10) * 0.3);
                let rim = (1.0 - z).powf(2.2) * (0.12 + 0.88 * facing.powi(2));
                mix(shine, atmosphere, rim * 0.95)
            } else {
                atmosphere
            };
            let alpha = inside + halo * (1.0 - inside);
            let rgb = if alpha > 0.0 {
                mix(
                    mix(base, white, 0.25),
                    body,
                    if inside > 0.0 { inside / alpha } else { 0.0 },
                )
            } else {
                base
            };
            out.extend(rgb.map(|c| (c * 255.0).round() as u8));
            out.push((alpha * 255.0).round() as u8);
        }
    }
    out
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

    #[test]
    fn a_sprite_is_opaque_in_the_middle_and_clear_in_the_corner() {
        let size = sprite_size(120.0);
        assert_eq!(size, 192);
        let sprite = planet_sprite([123, 147, 255], false, 1, size);
        assert_eq!(sprite.len(), size * size * 4);
        let alpha = |x: usize, y: usize| sprite[(y * size + x) * 4 + 3];
        assert_eq!(alpha(size / 2, size / 2), 255);
        assert_eq!(alpha(0, 0), 0);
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
