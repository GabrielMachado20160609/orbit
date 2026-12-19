//! Celula do grafo de branches, desenhada linha a linha ao lado de cada commit.

use iced::widget::canvas::{self, Canvas, Frame, Geometry, LineCap, Path, Stroke};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Theme};
use orbit_core::git_history::{GraphRow, Half};

use crate::theme::ThemeTokens;

/// Largura de uma faixa do grafo.
pub const LANE: f32 = 14.0;
/// Margem a esquerda da primeira faixa.
pub const PAD: f32 = 8.0;
/// Faixas desenhadas no maximo; o resto fica cortado na borda.
pub const MAX_LANES: usize = 14;

/// Cores das faixas: a primeira e o destaque do tema, as outras tons que conversam com ele.
pub fn lane_palette(tokens: &ThemeTokens) -> [Color; 8] {
    let c = |hex: u32| {
        Color::from_rgb8(
            ((hex >> 16) & 0xff) as u8,
            ((hex >> 8) & 0xff) as u8,
            (hex & 0xff) as u8,
        )
    };
    if tokens.is_light {
        [
            tokens.accent,
            c(0x0f8f80),
            c(0xc27a12),
            c(0xc23d6a),
            c(0x2f7fd0),
            c(0x8657d6),
            c(0x5b8f22),
            c(0xd4602e),
        ]
    } else {
        [
            tokens.accent,
            c(0x3fc1b0),
            c(0xe6b052),
            c(0xec6f95),
            c(0x5fb0f0),
            c(0xb38cff),
            c(0x93c95a),
            c(0xff9466),
        ]
    }
}

pub fn lane_color(palette: &[Color; 8], index: usize) -> Color {
    palette[index % palette.len()]
}

/// Largura da coluna do grafo para `lanes` faixas.
pub fn column_width(lanes: usize) -> f32 {
    PAD * 2.0 + LANE * lanes.clamp(1, MAX_LANES) as f32
}

fn lane_x(lane: usize) -> f32 {
    PAD + LANE * lane as f32 + LANE / 2.0
}

pub struct GraphCell {
    pub row: GraphRow,
    pub palette: [Color; 8],
    /// Fundo atras do no, para separar o no dos tracos.
    pub background: Color,
    pub is_head: bool,
    pub is_merge: bool,
    pub selected: bool,
    pub accent: Color,
}

impl<Message> canvas::Program<Message> for GraphCell {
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
        let h = bounds.height;
        let mid = h / 2.0;

        for edge in &self.row.edges {
            let color = lane_color(&self.palette, edge.color);
            let stroke = Stroke::default()
                .with_color(color)
                .with_width(1.8)
                .with_line_cap(LineCap::Round);
            let (x0, x1) = (lane_x(edge.from), lane_x(edge.to));
            let (y0, y1) = match edge.half {
                Half::Top => (0.0, mid),
                Half::Bottom => (mid, h),
            };
            let path = Path::new(|b| {
                b.move_to(Point::new(x0, y0));
                if edge.from == edge.to {
                    b.line_to(Point::new(x1, y1));
                } else {
                    // Curva suave entre faixas: sai na vertical e chega na vertical.
                    let k = (y1 - y0) * 0.55;
                    b.bezier_curve_to(
                        Point::new(x0, y0 + k),
                        Point::new(x1, y1 - k),
                        Point::new(x1, y1),
                    );
                }
            });
            frame.stroke(&path, stroke);
        }

        let center = Point::new(lane_x(self.row.lane), mid);
        let color = lane_color(&self.palette, self.row.color);
        if self.is_head {
            frame.fill(&Path::circle(center, 6.5), self.background);
            frame.stroke(
                &Path::circle(center, 5.2),
                Stroke::default().with_color(color).with_width(2.0),
            );
            frame.fill(&Path::circle(center, 2.6), color);
        } else if self.is_merge {
            frame.fill(&Path::circle(center, 5.0), self.background);
            frame.stroke(
                &Path::circle(center, 3.4),
                Stroke::default().with_color(color).with_width(1.8),
            );
        } else {
            frame.fill(&Path::circle(center, 5.6), self.background);
            frame.fill(&Path::circle(center, 4.0), color);
        }
        if self.selected {
            frame.stroke(
                &Path::circle(center, 7.6),
                Stroke::default()
                    .with_color(Color {
                        a: 0.55,
                        ..self.accent
                    })
                    .with_width(1.2),
            );
        }
        vec![frame.into_geometry()]
    }
}

pub fn cell<'a, Message: 'a>(cell: GraphCell, width: f32, height: f32) -> Element<'a, Message> {
    Canvas::new(cell)
        .width(Length::Fixed(width))
        .height(Length::Fixed(height))
        .into()
}
