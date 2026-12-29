//! O mapa da Órbita: cada projeto é um planeta e os agentes dele giram em volta, na cor do
//! estado. Aqui ficam as contas de posição e o desenho; os cartões e as ações ficam em
//! `app/agent_map.rs`.
//!
//! O lugar de cada agente depende só da ordem das abas, nunca do estado: quem você achou no alto
//! à direita continua lá quando termina.

use std::cell::Cell;

use iced::widget::canvas::{self, gradient, Frame, Geometry, Path, Stroke};
use iced::{alignment, mouse, Color, Font, Pixels, Point, Rectangle, Renderer, Size, Theme};
use orbit_core::{AgentKind, AgentShape, ProjectShape, SessionId, WorkspaceId};

use crate::agent_look::AgentLook;
use crate::agent_map_art as art;
use crate::i18n::trf;
use crate::look_art::{self, Skin};
use crate::theme::{with_alpha, ThemeTokens};

/// Órbita em tamanho cheio: raios da elipse e inclinação (radianos, subindo para a direita).
const RX: f32 = 185.0;
const RY: f32 = 88.0;
const TILT: f32 = -0.36;
const PLANET: f32 = 37.0;
/// Espaço de cada lado da órbita para os nomes.
const LABEL: f32 = 112.0;
/// Do agente até o nome dele.
const LABEL_GAP: f32 = 15.0;
/// Distância mínima, na vertical, entre dois nomes do mesmo lado.
const LINE: f32 = 18.0;
/// Raio de um agente mostrado como planeta ou imagem, e a distância mínima entre dois deles.
const BIG_MOON: f32 = 13.0;
const BIG_LINE: f32 = 34.0;
/// Até onde vai o anel que pulsa em volta de um agente desses.
const BIG_RING: f32 = BIG_MOON + 7.0;
const MARGIN: f32 = 16.0;
const MAX_SCALE: f32 = 1.1;
/// Menor que isso, os nomes passam por cima das órbitas: os projetos que sobram ficam só na lista.
const MIN_SCALE: f32 = 0.34;
/// Largura média de uma letra dos nomes, para cortar o que não cabe.
const CHAR: f32 = 6.5;
/// Raio do clique em volta de um agente desenhado como bolinha.
const HIT: f32 = 14.0;

/// Do centro de um agente até onde o clique vale e os nomes dos projetos não chegam.
fn reach_of(shape: AgentShape) -> f32 {
    match shape {
        AgentShape::Ball => HIT,
        AgentShape::Planet | AgentShape::Provider => BIG_RING,
    }
}

/// Distância mínima, na vertical, entre dois agentes do mesmo lado.
fn line_of(shape: AgentShape) -> f32 {
    match shape {
        AgentShape::Ball => LINE,
        AgentShape::Planet | AgentShape::Provider => BIG_LINE,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Moon {
    pub id: SessionId,
    pub name: String,
    pub look: AgentLook,
    /// `None` num agente cadastrado pela pessoa.
    pub agent: Option<AgentKind>,
    /// O planeta dele, quando os agentes são planetas.
    pub skin: Skin,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Planet {
    pub id: WorkspaceId,
    pub name: String,
    /// Cor e textura. Sem escolha, vêm da posição na lista de projetos, então não mudam quando
    /// outro projeto entra ou sai do mapa.
    pub skin: Skin,
    pub moons: Vec<Moon>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct PlacedMoon {
    at: Point,
    /// Ângulo na elipse, para o rastro de quem trabalha.
    angle: f32,
    label_right: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct PlacedPlanet {
    center: Point,
    scale: f32,
    /// Bordas da célula, onde os nomes têm de caber.
    left: f32,
    right: f32,
    /// Na ordem de [`Planet::moons`]; os que não couberam ficam de fora.
    moons: Vec<PlacedMoon>,
}

/// Meia largura e meia altura da elipse inclinada em tamanho cheio.
fn extent() -> (f32, f32) {
    let (sin, cos) = TILT.sin_cos();
    ((RX * cos).hypot(RY * sin), (RX * sin).hypot(RY * cos))
}

fn on_orbit(center: Point, scale: f32, angle: f32) -> Point {
    let (sin, cos) = TILT.sin_cos();
    let (x, y) = (RX * angle.cos(), RY * angle.sin());
    Point::new(
        center.x + (x * cos - y * sin) * scale,
        center.y + (x * sin + y * cos) * scale,
    )
}

/// O ângulo do ponto da elipse na altura `y` (em relação ao centro, em tamanho cheio), do lado
/// pedido. É sempre a borda de fora naquela altura, então o nome ao lado não cruza a órbita.
fn angle_at(y: f32, right: bool) -> f32 {
    let (sin, cos) = TILT.sin_cos();
    // y = RX·sin·cos(a) + RY·cos·sin(a)
    let (a, b) = (RX * sin, RY * cos);
    let half = (y / a.hypot(b)).clamp(-1.0, 1.0).acos();
    let middle = b.atan2(a);
    let x = |angle: f32| on_orbit(Point::ORIGIN, 1.0, angle).x;
    let (one, two) = (middle + half, middle - half);
    if (x(one) > x(two)) == right {
        one
    } else {
        two
    }
}

/// Alturas de `count` agentes de um lado, da borda de cima para a de baixo. Um sozinho fica fora
/// do meio, para os dois lados não formarem uma linha reta com o planeta.
fn heights(count: usize, right: bool) -> Vec<f32> {
    let (_, half) = extent();
    if count == 1 {
        return vec![if right { 0.42 * half } else { -0.42 * half }];
    }
    let step = 1.6 / (count - 1) as f32;
    (0..count)
        .map(|i| (-0.8 + step * i as f32) * half)
        .collect()
}

/// Quantos agentes cabem de cada lado sem um nome encostar no outro.
fn per_side(scale: f32, line: f32) -> usize {
    let (_, half) = extent();
    ((1.6 * half * scale / line).floor() as usize + 1).max(1)
}

fn place_moons(count: usize, center: Point, scale: f32, line: f32) -> Vec<PlacedMoon> {
    let count = count.min(per_side(scale, line) * 2);
    // Um de cada lado, começando pela esquerda.
    let (left, right) = (count.div_ceil(2), count / 2);
    let (left, right) = (heights(left.max(1), false), heights(right.max(1), true));
    (0..count)
        .map(|i| {
            let label_right = i % 2 == 1;
            let y = if label_right {
                right[i / 2]
            } else {
                left[i / 2]
            };
            let angle = angle_at(y, label_right);
            PlacedMoon {
                at: on_orbit(center, scale, angle),
                angle,
                label_right,
            }
        })
        .collect()
}

/// A escala que `columns` colunas dão a `count` projetos.
fn scale_for(count: usize, columns: usize, size: Size) -> f32 {
    let (half_w, half_h) = extent();
    let cell = Size::new(
        size.width / columns as f32,
        size.height / count.div_ceil(columns) as f32,
    );
    ((cell.width - 2.0 * LABEL) / (2.0 * half_w))
        .min((cell.height - 2.0 * MARGIN) / (2.0 * half_h))
        .min(MAX_SCALE)
}

/// O lugar de cada projeto, com pelo menos `line` entre os agentes de um lado. Devolve menos do
/// que recebeu quando não cabem todos.
fn place(planets: &[Planet], size: Size, line: f32) -> Vec<PlacedPlanet> {
    let (half_w, _) = extent();
    let best = |count: usize| {
        (1..=count)
            .map(|columns| (columns, scale_for(count, columns, size)))
            .fold((1, f32::MIN), |a, b| if b.1 > a.1 { b } else { a })
    };
    let mut count = planets.len();
    while count > 1 && best(count).1 < MIN_SCALE {
        count -= 1;
    }
    if count == 0 {
        return Vec::new();
    }
    let (columns, scale) = best(count);
    let scale = scale.max(MIN_SCALE);
    let rows = count.div_ceil(columns);
    let cell_h = size.height / rows as f32;
    planets[..count]
        .iter()
        .enumerate()
        .map(|(i, planet)| {
            let (row, column) = (i / columns, i % columns);
            // A última linha, incompleta, divide a largura entre os que tem.
            let in_row = columns.min(count - row * columns);
            let cell_w = size.width / in_row as f32;
            let left = column as f32 * cell_w;
            // Numa coluna só, os projetos vão e voltam, como na folga houver lugar.
            let spare = (cell_w - 2.0 * (half_w * scale + LABEL)).max(0.0);
            let shift = match (in_row, count) {
                (_, 1) => 0.0,
                (1, _) if row % 2 == 0 => spare * 0.3,
                (1, _) => -spare * 0.3,
                _ => 0.0,
            };
            let center = Point::new(left + cell_w / 2.0 + shift, (row as f32 + 0.5) * cell_h);
            PlacedPlanet {
                center,
                scale,
                left,
                right: left + cell_w,
                moons: place_moons(planet.moons.len(), center, scale, line),
            }
        })
        .collect()
}

/// Largura para o nome do projeto, centrado na altura `y`: sem passar por cima da órbita nem de um
/// agente que esteja ao lado.
fn name_width(spot: &PlacedPlanet, y: f32, reach: f32) -> f32 {
    let (half_w, _) = extent();
    let half = spot
        .moons
        .iter()
        .filter(|moon| (moon.at.y - y).abs() < LINE)
        .map(|moon| (moon.at.x - spot.center.x).abs() - reach)
        .fold(half_w * spot.scale * 0.65, f32::min);
    2.0 * half
}

/// Corta com reticências o que passa de `width`.
fn fit(name: &str, width: f32) -> String {
    let max = ((width / CHAR).floor().max(0.0) as usize).max(4);
    if name.chars().count() <= max {
        return name.to_string();
    }
    let cut: String = name.chars().take(max - 1).collect();
    format!("{}…", cut.trim_end())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit {
    Agent(SessionId),
    Project(WorkspaceId),
}

#[derive(Debug, Default)]
pub struct MapState {
    hover: Option<SessionId>,
    pressed: Option<Hit>,
    /// O céu de fundo, refeito quando o tema ou o tamanho mudam.
    sky: canvas::Cache,
    sky_theme: Cell<Option<([u8; 4], [u8; 4])>>,
}

pub struct MapCanvas<Message> {
    pub planets: Vec<Planet>,
    /// Agente sob o mouse, aqui ou no cartão dele.
    pub hover: Option<SessionId>,
    /// Projeto escolhido: os outros ficam apagados.
    pub only: Option<WorkspaceId>,
    /// Meio segundo aceso, meio apagado: o halo de quem espera você.
    pub pulse: bool,
    pub agents_as: AgentShape,
    pub projects_as: ProjectShape,
    pub stars: bool,
    pub tokens: ThemeTokens,
    pub font: Font,
    pub strong_font: Font,
    pub on_hover: fn(Option<SessionId>) -> Message,
    pub on_agent: fn(SessionId) -> Message,
    pub on_project: fn(WorkspaceId) -> Message,
}

impl<Message> MapCanvas<Message> {
    fn hit(&self, size: Size, at: Point) -> Option<Hit> {
        let placed = place(&self.planets, size, line_of(self.agents_as));
        let near = |p: Point, radius: f32| (p.x - at.x).hypot(p.y - at.y) <= radius;
        // Os agentes primeiro: eles ficam por cima. Entre dois, o mais perto.
        let agent = self
            .planets
            .iter()
            .zip(&placed)
            .flat_map(|(planet, spot)| planet.moons.iter().zip(&spot.moons))
            .filter(|(_, spot)| near(spot.at, reach_of(self.agents_as)))
            .min_by(|(_, a), (_, b)| {
                let far = |p: Point| (p.x - at.x).hypot(p.y - at.y);
                far(a.at).total_cmp(&far(b.at))
            })
            .map(|(moon, _)| Hit::Agent(moon.id));
        agent.or_else(|| {
            self.planets
                .iter()
                .zip(&placed)
                .find(|(_, spot)| near(spot.center, PLANET * spot.scale + 4.0))
                .map(|(planet, _)| Hit::Project(planet.id))
        })
    }

    fn text(
        &self,
        frame: &mut Frame,
        content: String,
        position: Point,
        color: Color,
        strong: bool,
        align: alignment::Horizontal,
    ) {
        frame.fill_text(canvas::Text {
            content,
            position,
            color,
            size: Pixels(if strong { 13.0 } else { 12.0 }),
            font: if strong { self.strong_font } else { self.font },
            horizontal_alignment: align,
            vertical_alignment: alignment::Vertical::Center,
            ..canvas::Text::default()
        });
    }

    /// As estrelas. Ficam em malhas, que o iced desenha antes das imagens dos planetas.
    fn draw_sky(&self, frame: &mut Frame) {
        let t = &self.tokens;
        let strength = if t.is_light { 0.4 } else { 0.5 };
        for star in art::stars(frame.width(), frame.height()) {
            let at = Point::new(star.x, star.y);
            let color = |alpha: f32| with_alpha(t.text_primary, alpha * strength);
            if star.radius > 1.25 && !t.is_light {
                frame.fill(
                    &Path::circle(at, star.radius * 2.6),
                    color(star.alpha * 0.12),
                );
            }
            frame.fill(&Path::circle(at, star.radius), color(star.alpha));
        }
    }

    fn draw_planet(&self, frame: &mut Frame, planet: &Planet, spot: &PlacedPlanet) {
        let t = &self.tokens;
        let chosen = self.only == Some(planet.id);
        // A mistura é em luz linear: no escuro, apagar pede um alfa bem menor.
        let dim = match self.only {
            Some(_) if !chosen => {
                if t.is_light {
                    0.35
                } else {
                    0.1
                }
            }
            _ => 1.0,
        };
        let fade = |color: Color| with_alpha(color, color.a * dim);
        let color = planet.skin.color;

        let ring = Path::new(|b| {
            const STEPS: usize = 96;
            for i in 0..=STEPS {
                let angle = std::f32::consts::TAU * i as f32 / STEPS as f32;
                let at = on_orbit(spot.center, spot.scale, angle);
                if i == 0 {
                    b.move_to(at);
                } else {
                    b.line_to(at);
                }
            }
        });
        // Fraca atrás, forte na frente: a órbita ganha profundidade.
        let half = extent().1 * spot.scale;
        let (back, front) = if t.is_light {
            (0.3, 0.85)
        } else {
            (0.025, 0.5)
        };
        let depth = gradient::Linear::new(
            Point::new(spot.center.x, spot.center.y - half),
            Point::new(spot.center.x, spot.center.y + half),
        )
        .add_stop(0.0, fade(with_alpha(color, back)))
        .add_stop(1.0, fade(with_alpha(color, front)));
        frame.stroke(
            &ring,
            Stroke {
                style: canvas::Style::Gradient(depth.into()),
                ..Stroke::default().with_width(1.4)
            },
        );

        let radius = PLANET * spot.scale;
        match self.projects_as {
            ProjectShape::Planet => {
                let side = 2.0 * radius * planet.skin.reach(false);
                frame.draw_image(
                    Rectangle::new(
                        Point::new(spot.center.x - side / 2.0, spot.center.y - side / 2.0),
                        Size::new(side, side),
                    ),
                    canvas::Image::new(planet.skin.image(t.is_light, false, side)).opacity(dim),
                );
            }
            ProjectShape::Ball => {
                frame.fill(&Path::circle(spot.center, radius * 0.72), fade(color));
            }
        }
        if chosen {
            frame.stroke(
                &Path::circle(spot.center, radius + 5.0),
                Stroke::default().with_width(1.5).with_color(color),
            );
        }

        let under = spot.center.y + radius + 14.0;
        self.text(
            frame,
            fit(
                &planet.name,
                name_width(spot, under, reach_of(self.agents_as)),
            ),
            Point::new(spot.center.x, under),
            fade(t.text_primary),
            true,
            alignment::Horizontal::Center,
        );
        let hidden = planet.moons.len() - spot.moons.len();
        if hidden > 0 {
            self.text(
                frame,
                format!("+{hidden}"),
                Point::new(spot.center.x, spot.center.y + radius + 30.0),
                fade(t.text_muted),
                false,
                alignment::Horizontal::Center,
            );
        }

        for (moon, place) in planet.moons.iter().zip(&spot.moons) {
            self.draw_moon(frame, moon, place, spot, dim);
        }
    }

    /// Um agente como planeta ou com a imagem do provider. O estado é o anel em volta, que fica
    /// fora da imagem: as marcas oficiais não são tingidas nem cobertas.
    fn draw_big_moon(&self, frame: &mut Frame, moon: &Moon, at: Point, radius: f32, dim: f32) {
        let t = &self.tokens;
        let provider = moon
            .agent
            .filter(|_| self.agents_as == AgentShape::Provider);
        // Um anel na cor do fundo separa o agente da linha da órbita.
        frame.fill(&Path::circle(at, radius + 4.0), t.bg_root);
        match provider {
            Some(kind) => {
                let official = look_art::is_official(kind);
                if official {
                    frame.fill(&Path::circle(at, radius), t.bg_surface);
                }
                // A marca oficial precisa de respiro; a escolhida ocupa o círculo todo.
                let half = if official { radius * 0.64 } else { radius };
                let area = Rectangle::new(
                    Point::new(at.x - half, at.y - half),
                    Size::new(2.0 * half, 2.0 * half),
                );
                crate::icons::draw_agent_brand(frame, kind, area, t.is_light);
            }
            None => moon.skin.draw_small(frame, at, radius, t.is_light, dim),
        }
        frame.stroke(
            &Path::circle(at, radius + 2.0),
            Stroke::default()
                .with_width(2.0)
                .with_color(with_alpha(moon.look.color(t), dim)),
        );
    }

    fn draw_moon(
        &self,
        frame: &mut Frame,
        moon: &Moon,
        place: &PlacedMoon,
        spot: &PlacedPlanet,
        dim: f32,
    ) {
        let t = &self.tokens;
        let fade = |color: Color| with_alpha(color, color.a * dim);
        let color = moon.look.color(t);
        let hovered = self.hover == Some(moon.id);

        if moon.look == AgentLook::Running {
            // Rastro atrás de quem trabalha: dá o movimento sem animar o mapa inteiro.
            const PARTS: usize = 16;
            const ARC: f32 = 0.9;
            for i in 0..PARTS {
                let from = place.angle - ARC * (1.0 - i as f32 / PARTS as f32);
                let to = from + ARC / PARTS as f32;
                frame.stroke(
                    &Path::line(
                        on_orbit(spot.center, spot.scale, from),
                        on_orbit(spot.center, spot.scale, to),
                    ),
                    Stroke::default()
                        .with_width(1.0 + 2.5 * (i + 1) as f32 / PARTS as f32)
                        .with_color(fade(with_alpha(color, 0.9 * (i + 1) as f32 / PARTS as f32))),
                );
            }
        }

        let quiet = matches!(
            moon.look,
            AgentLook::Idle | AgentLook::Exited | AgentLook::Finished { seen: true }
        );
        // Num projeto apagado todos são bolinhas: uma marca oficial não pode ficar transparente.
        let big = match self.agents_as {
            AgentShape::Ball => false,
            AgentShape::Planet => true,
            AgentShape::Provider => dim == 1.0,
        };
        let radius = match (big, quiet) {
            (true, _) => BIG_MOON,
            (false, true) => 5.0,
            (false, false) => 7.0,
        } + if hovered { 1.5 } else { 0.0 };
        let glow = |frame: &mut Frame, extra: f32, alpha: f32| {
            frame.fill(
                &Path::circle(place.at, radius + extra),
                fade(with_alpha(color, alpha)),
            );
        };
        if moon.look.needs_you() {
            // Um anel claro em volta de quem espera você, que pulsa.
            let ring = match (big, self.pulse) {
                (true, true) => BIG_RING,
                (true, false) => BIG_RING - 2.0,
                (false, true) => 15.0,
                (false, false) => 12.5,
            };
            frame.fill(
                &Path::circle(place.at, ring + 2.0),
                fade(with_alpha(color, 0.06)),
            );
            frame.stroke(
                &Path::circle(place.at, ring),
                Stroke::default()
                    .with_width(if big { 1.5 } else { 2.0 })
                    .with_color(fade(color)),
            );
        }
        if !big && (!quiet || hovered) {
            glow(frame, 6.0, 0.035);
            glow(frame, 3.5, if hovered { 0.12 } else { 0.065 });
        }
        if big {
            self.draw_big_moon(frame, moon, place.at, radius, dim);
        } else {
            // Um anel na cor do fundo separa o agente da linha da órbita.
            frame.fill(&Path::circle(place.at, radius + 2.0), t.bg_root);
            look_art::draw_ball(frame, place.at, radius, fade(color));
        }

        let gap = match self.agents_as {
            AgentShape::Ball => LABEL_GAP,
            AgentShape::Planet | AgentShape::Provider => BIG_RING + 5.0,
        };
        let (x, room, align) = if place.label_right {
            let x = place.at.x + gap;
            (x, spot.right - x, alignment::Horizontal::Left)
        } else {
            let x = place.at.x - gap;
            (x, x - spot.left, alignment::Horizontal::Right)
        };
        self.text(
            frame,
            fit(&moon.name, room - 4.0),
            Point::new(x, place.at.y),
            fade(if hovered || moon.look.needs_you() {
                t.text_primary
            } else {
                t.text_secondary
            }),
            false,
            align,
        );
    }
}

impl<Message> canvas::Program<Message> for MapCanvas<Message> {
    type State = MapState;

    fn update(
        &self,
        state: &mut MapState,
        event: canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> (canvas::event::Status, Option<Message>) {
        use canvas::event::Status::{Captured, Ignored};
        let canvas::Event::Mouse(event) = event else {
            return (Ignored, None);
        };
        let hit = cursor
            .position_in(bounds)
            .and_then(|at| self.hit(bounds.size(), at));
        match event {
            mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft => {
                let agent = match hit {
                    Some(Hit::Agent(id)) => Some(id),
                    _ => None,
                };
                if agent == state.hover {
                    return (Ignored, None);
                }
                state.hover = agent;
                (Ignored, Some((self.on_hover)(agent)))
            }
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                state.pressed = hit;
                (if hit.is_some() { Captured } else { Ignored }, None)
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) => {
                let pressed = state.pressed.take();
                match hit.filter(|_| hit == pressed) {
                    Some(Hit::Agent(id)) => (Captured, Some((self.on_agent)(id))),
                    Some(Hit::Project(id)) => (Captured, Some((self.on_project)(id))),
                    None => (Ignored, None),
                }
            }
            _ => (Ignored, None),
        }
    }

    fn mouse_interaction(
        &self,
        _state: &MapState,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        match cursor
            .position_in(bounds)
            .and_then(|at| self.hit(bounds.size(), at))
        {
            Some(_) => mouse::Interaction::Pointer,
            None => mouse::Interaction::default(),
        }
    }

    fn draw(
        &self,
        state: &MapState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        let mut layers = Vec::with_capacity(2);
        let theme = (
            self.tokens.text_primary.into_rgba8(),
            self.tokens.bg_root.into_rgba8(),
        );
        if state.sky_theme.replace(Some(theme)) != Some(theme) {
            state.sky.clear();
        }
        if self.stars {
            layers.push(state.sky.draw(renderer, size, |frame| self.draw_sky(frame)));
        }
        let mut frame = Frame::new(renderer, size);
        let placed = place(&self.planets, size, line_of(self.agents_as));
        for (planet, spot) in self.planets.iter().zip(&placed) {
            self.draw_planet(&mut frame, planet, spot);
        }
        let hidden = self.planets.len() - placed.len();
        if hidden > 0 {
            self.text(
                &mut frame,
                trf("+{count} na lista", &[("count", &hidden)]),
                Point::new(size.width / 2.0, size.height - 10.0),
                self.tokens.text_muted,
                false,
                alignment::Horizontal::Center,
            );
        }
        layers.push(frame.into_geometry());
        layers
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn skin(seed: usize) -> Skin {
        Skin {
            color: Color::WHITE,
            texture: orbit_core::PlanetTexture::Auto,
            seed,
            picture: None,
        }
    }

    fn planets(counts: &[usize]) -> Vec<Planet> {
        counts
            .iter()
            .enumerate()
            .map(|(hue, &count)| Planet {
                id: Uuid::new_v4(),
                name: format!("projeto {hue}"),
                skin: skin(hue),
                moons: (0..count)
                    .map(|i| Moon {
                        id: Uuid::new_v4(),
                        name: format!("agente {i}"),
                        look: AgentLook::Running,
                        agent: Some(AgentKind::Claude),
                        skin: skin(i),
                    })
                    .collect(),
            })
            .collect()
    }

    #[test]
    fn everything_stays_inside_the_map_and_names_on_a_side_do_not_touch() {
        for size in [
            Size::new(740.0, 860.0),
            Size::new(520.0, 640.0),
            Size::new(1200.0, 700.0),
            Size::new(700.0, 280.0),
        ] {
            for counts in [
                vec![1],
                vec![2, 2, 1],
                vec![12],
                vec![3; 8],
                vec![1, 9, 4, 2, 1],
            ] {
                let list = planets(&counts);
                for line in [LINE, BIG_LINE] {
                    let placed = place(&list, size, line);
                    assert!(!placed.is_empty(), "{size:?} {counts:?}");
                    for (planet, spot) in list.iter().zip(&placed) {
                        assert!(!spot.moons.is_empty() && spot.moons.len() <= planet.moons.len());
                        for side in [true, false] {
                            let mut last = f32::MIN;
                            for moon in spot.moons.iter().filter(|m| m.label_right == side) {
                                assert!(moon.at.x > spot.left && moon.at.x < spot.right);
                                assert!(moon.at.y > 0.0 && moon.at.y < size.height);
                                assert!(moon.at.y - last >= line - 0.1, "{size:?} {counts:?}");
                                last = moon.at.y;
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn an_agent_keeps_its_place_whatever_its_state() {
        let size = Size::new(740.0, 860.0);
        let mut list = planets(&[4, 2]);
        let before = place(&list, size, LINE);
        list[0].moons[2].look = AgentLook::NeedsYou;
        list[1].moons[0].look = AgentLook::Exited;
        assert_eq!(place(&list, size, LINE), before);
    }

    #[test]
    fn agents_sit_on_the_outer_edge_so_the_name_never_crosses_the_orbit() {
        for y in [-90.0, -40.0, 0.0, 33.0, 95.0] {
            let at = |right| on_orbit(Point::ORIGIN, 1.0, angle_at(y, right));
            let (left, right) = (at(false), at(true));
            assert!((left.y - y).abs() < 0.05 && (right.y - y).abs() < 0.05);
            assert!(left.x < right.x);
        }
    }

    #[test]
    fn projects_that_do_not_fit_are_left_to_the_list() {
        let list = planets(&[1; 40]);
        let placed = place(&list, Size::new(600.0, 500.0), LINE);
        assert!(!placed.is_empty() && placed.len() < 40);
        assert!(place(&[], Size::new(600.0, 500.0), LINE).is_empty());
    }

    #[test]
    fn clicks_find_agents_and_projects() {
        let list = planets(&[2, 1]);
        let size = Size::new(740.0, 860.0);
        let placed = place(&list, size, LINE);
        let (agent, project) = (list[0].moons[1].id, list[1].id);
        let map = MapCanvas {
            planets: list,
            hover: None,
            only: None,
            pulse: false,
            agents_as: AgentShape::Ball,
            projects_as: ProjectShape::Planet,
            stars: true,
            tokens: ThemeTokens::from_resolved(
                orbit_core::ThemeCatalog::builtins_only()
                    .find("orbit-dark")
                    .unwrap(),
            ),
            font: Font::DEFAULT,
            strong_font: Font::DEFAULT,
            on_hover: |_| (),
            on_agent: |_| (),
            on_project: |_| (),
        };
        assert_eq!(
            map.hit(size, placed[0].moons[1].at),
            Some(Hit::Agent(agent))
        );
        assert_eq!(map.hit(size, placed[1].center), Some(Hit::Project(project)));
        assert_eq!(map.hit(size, Point::new(1.0, 1.0)), None);
    }

    #[test]
    fn a_project_name_does_not_reach_an_agent_beside_it() {
        let list = planets(&[2, 2, 1]);
        let small = &place(&list, Size::new(820.0, 260.0), LINE)[0];
        let moon = small.moons[1].at;
        let width = name_width(small, moon.y, HIT);
        assert!(small.center.x + width / 2.0 < moon.x);
        assert!(name_width(small, small.center.y - 200.0, HIT) > width);
    }

    #[test]
    fn long_names_are_cut() {
        assert_eq!(fit("Loja", 200.0), "Loja");
        assert_eq!(fit("Totais por cliente", 65.0), "Totais po…");
    }
}
