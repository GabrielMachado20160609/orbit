//! Fluxo da execução de uma aba do Claude, no modelo do Agent Control: uma árvore da esquerda
//! para a direita (pedido, ferramentas, subagentes e resposta), em cartões com uma barra da cor
//! do tipo, e a mesma árvore numa linha do tempo.
//!
//! Os passos vêm do leitor do transcript ([`orbit_core::agent_trace`]). Aqui ficam a árvore, o
//! agrupamento das ferramentas, a disposição dos cartões e os dois canvas (grafo e linha do
//! tempo); a montagem das colunas ao redor fica no app.

use std::cell::Cell;

use chrono::{DateTime, Local, Utc};
use iced::widget::canvas::{self, Frame, Geometry, LineDash, Path, Stroke};
use iced::{
    alignment, mouse, Color, Font, Pixels, Point, Radians, Rectangle, Renderer, Size, Theme, Vector,
};
use orbit_core::agent_trace::{StepKind, TraceStep};
use orbit_core::SubtaskState;

use crate::agent_flow;
use crate::i18n::{tr, trf};
use crate::orchestrator_ui::truncate_chars;
use crate::theme::{with_alpha, ThemeTokens};

/// Prefixo do id de um grupo de ferramentas; o resto é o id do passo pai.
pub const GROUP_PREFIX: &str = "group:";
/// Id do nó raiz quando o pedido não está no registro.
const ROOT_ID: &str = "root";

/// Tipo de nó no fluxo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    /// O pedido do usuário, raiz da árvore.
    Run,
    Subagent,
    Tool,
    /// Duas ou mais ferramentas do mesmo pai, num cartão empilhado.
    Group,
    Reply,
}

impl NodeKind {
    /// Cartão grande (pedido, subagente, resposta) ou pequeno (ferramentas).
    pub fn big(self) -> bool {
        matches!(self, NodeKind::Run | NodeKind::Subagent | NodeKind::Reply)
    }
}

/// Estado de um pedido inteiro, para a lista e o selo do cabeçalho.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunState {
    Running,
    Done,
    Error,
    Stopped,
}

impl RunState {
    pub fn label(self) -> &'static str {
        match self {
            RunState::Running => tr("Rodando"),
            RunState::Done => tr("Concluído"),
            RunState::Error => tr("Erro"),
            RunState::Stopped => tr("Interrompido"),
        }
    }

    pub fn color(self, t: &ThemeTokens) -> Color {
        match self {
            RunState::Running => t.accent,
            RunState::Done => t.success,
            RunState::Error => t.danger,
            RunState::Stopped => t.text_muted,
        }
    }
}

/// Um nó do fluxo.
#[derive(Debug, Clone, PartialEq)]
pub struct FlowNode {
    pub id: String,
    pub kind: NodeKind,
    /// Nome da ferramenta, ou o tipo do subagente.
    pub tool: String,
    pub title: String,
    pub state: SubtaskState,
    pub started: Option<DateTime<Utc>>,
    pub ended: Option<DateTime<Utc>>,
    /// Soma das durações, só nos grupos.
    pub summed_ms: Option<i64>,
    pub depth: usize,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    /// Ids dos passos de um grupo, em ordem.
    pub grouped: Vec<String>,
    /// Resumo de um grupo: `Read (3), Bash (2), +1`.
    pub summary: String,
    /// Passos dentro de um subagente, ou do pedido inteiro na raiz.
    pub steps: usize,
}

impl FlowNode {
    fn new(id: String, kind: NodeKind, depth: usize, parent: Option<usize>) -> Self {
        Self {
            id,
            kind,
            tool: String::new(),
            title: String::new(),
            state: SubtaskState::Done,
            started: None,
            ended: None,
            summed_ms: None,
            depth,
            parent,
            children: Vec::new(),
            grouped: Vec::new(),
            summary: String::new(),
            steps: 0,
        }
    }

    /// Quanto o nó levou (até agora, se ainda roda).
    pub fn duration_ms(&self, now: DateTime<Utc>) -> Option<i64> {
        if let Some(ms) = self.summed_ms {
            return Some(ms);
        }
        let start = self.started?;
        let end = match self.ended {
            Some(end) => end,
            None if is_live(self.state) => now,
            None => return None,
        };
        Some((end - start).num_milliseconds().max(0))
    }

    /// Rótulo curto do tipo, em cima do cartão.
    pub fn kind_label(&self) -> String {
        match self.kind {
            NodeKind::Run => tr("Pedido").to_string(),
            NodeKind::Subagent => tr("Subagente").to_string(),
            NodeKind::Reply => tr("Resposta").to_string(),
            NodeKind::Tool => self.tool.clone(),
            NodeKind::Group => trf("{count} ferramentas", &[("count", &self.grouped.len())]),
        }
    }

    /// Segunda linha dos cartões grandes.
    pub fn subtitle(&self) -> String {
        match self.kind {
            NodeKind::Run => step_count(self.steps),
            NodeKind::Subagent if self.steps > 0 => {
                format!("{} · {}", self.tool, step_count(self.steps))
            }
            NodeKind::Subagent => self.tool.clone(),
            _ => String::new(),
        }
    }
}

fn step_count(n: usize) -> String {
    if n == 1 {
        tr("1 passo").to_string()
    } else {
        trf("{count} passos", &[("count", &n)])
    }
}

fn is_live(state: SubtaskState) -> bool {
    matches!(state, SubtaskState::Running | SubtaskState::Pending)
}

/// A árvore de um pedido; o nó 0 é a raiz.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FlowTree {
    pub nodes: Vec<FlowNode>,
}

impl FlowTree {
    /// Monta a árvore de um pedido. Com `group`, as ferramentas sem filhos de um mesmo pai
    /// viram um cartão só, menos os grupos listados em `expanded`.
    pub fn build(
        turn: &[TraceStep],
        expanded: &[String],
        group: bool,
        live: bool,
        now: DateTime<Utc>,
    ) -> Self {
        let (prompt, rest) = match turn.first() {
            Some(s) if s.kind == StepKind::Prompt => (Some(s), &turn[1..]),
            _ => (None, turn),
        };
        let mut root = FlowNode::new(
            prompt.map_or_else(|| ROOT_ID.to_string(), |s| s.id.clone()),
            NodeKind::Run,
            0,
            None,
        );
        root.title = prompt.map(agent_flow::step_title).unwrap_or_default();
        root.started = prompt
            .and_then(|s| s.started)
            .or_else(|| rest.iter().find_map(|s| s.started));
        let mut tree = FlowTree { nodes: vec![root] };
        tree.add_children(0, rest, expanded, group, now);
        tree.nodes[0].steps = tree.nodes.len() - 1 - tree.group_count()
            + tree.nodes.iter().map(|n| n.grouped.len()).sum::<usize>();
        let state = run_state(turn, live);
        tree.nodes[0].state = match state {
            RunState::Running => SubtaskState::Running,
            RunState::Error => SubtaskState::Failed,
            RunState::Stopped => SubtaskState::Skipped,
            RunState::Done => SubtaskState::Done,
        };
        tree.nodes[0].ended = if state == RunState::Running {
            None
        } else {
            tree.nodes.iter().filter_map(|n| n.ended).max()
        };
        tree
    }

    fn group_count(&self) -> usize {
        self.nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Group)
            .count()
    }

    fn push(&mut self, parent: usize, node: FlowNode) -> usize {
        let i = self.nodes.len();
        self.nodes.push(node);
        self.nodes[parent].children.push(i);
        i
    }

    fn add_children(
        &mut self,
        parent: usize,
        steps: &[TraceStep],
        expanded: &[String],
        group: bool,
        now: DateTime<Utc>,
    ) {
        let depth = self.nodes[parent].depth + 1;
        let group_id = format!("{GROUP_PREFIX}{}", self.nodes[parent].id);
        let tools = steps.iter().filter(|s| s.kind == StepKind::Tool).count();
        let grouping = group && tools >= 2 && !expanded.contains(&group_id);
        let mut group_at: Option<usize> = None;
        for step in steps {
            match step.kind {
                // O pedido de dentro de um subagente é a descrição dele.
                StepKind::Prompt => continue,
                StepKind::Tool if grouping => {
                    let gi = match group_at {
                        Some(gi) => gi,
                        None => {
                            let mut node = FlowNode::new(
                                group_id.clone(),
                                NodeKind::Group,
                                depth,
                                Some(parent),
                            );
                            node.summed_ms = Some(0);
                            let gi = self.push(parent, node);
                            group_at = Some(gi);
                            gi
                        }
                    };
                    let g = &mut self.nodes[gi];
                    g.grouped.push(step.id.clone());
                    g.started = match (g.started, step.started) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (a, b) => a.or(b),
                    };
                    g.ended = match (g.ended, step.ended) {
                        (Some(a), Some(b)) => Some(a.max(b)),
                        (a, b) => a.or(b),
                    };
                    let ms = agent_flow::duration_ms(step, now).unwrap_or(0);
                    g.summed_ms = Some(g.summed_ms.unwrap_or(0) + ms);
                    g.state = merge_state(g.state, step.state);
                    g.tool.clear();
                }
                _ => {
                    let kind = match step.kind {
                        StepKind::Subagent => NodeKind::Subagent,
                        StepKind::Reply => NodeKind::Reply,
                        _ => NodeKind::Tool,
                    };
                    let mut node = FlowNode::new(step.id.clone(), kind, depth, Some(parent));
                    node.tool = step.tool.clone();
                    node.title = agent_flow::step_title(step);
                    node.state = step.state;
                    node.started = step.started;
                    node.ended = step.ended;
                    node.steps = step
                        .inner
                        .iter()
                        .filter(|s| s.kind != StepKind::Prompt)
                        .count();
                    let i = self.push(parent, node);
                    if !step.inner.is_empty() {
                        self.add_children(i, &step.inner, expanded, group, now);
                    }
                }
            }
        }
        if let Some(gi) = group_at {
            let names: Vec<&str> = steps
                .iter()
                .filter(|s| s.kind == StepKind::Tool)
                .map(|s| s.tool.as_str())
                .collect();
            let g = &mut self.nodes[gi];
            g.summary = group_summary(&names);
            if is_live(g.state) {
                g.ended = None;
            }
        }
    }

    /// Índice do nó com este id.
    pub fn find(&self, id: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.id == id)
    }

    /// Nó em execução mais recente (sem a raiz).
    pub fn running(&self) -> Option<usize> {
        self.nodes
            .iter()
            .enumerate()
            .skip(1)
            .rev()
            .find(|(_, n)| is_live(n.state))
            .map(|(i, _)| i)
    }

    /// Nós na ordem da linha do tempo (pai antes dos filhos).
    pub fn ordered(&self) -> Vec<usize> {
        let mut out = Vec::with_capacity(self.nodes.len());
        let mut stack = vec![0];
        while let Some(i) = stack.pop() {
            out.push(i);
            stack.extend(self.nodes[i].children.iter().rev());
        }
        out
    }

    /// Ferramentas, subagentes e passos dentro deles (sem a raiz e a resposta final).
    pub fn tool_count(&self) -> usize {
        self.nodes
            .iter()
            .map(|n| match n.kind {
                NodeKind::Tool | NodeKind::Subagent => 1,
                NodeKind::Group => n.grouped.len(),
                _ => 0,
            })
            .sum()
    }
}

/// Pior estado de um grupo: rodando, depois falha.
fn merge_state(a: SubtaskState, b: SubtaskState) -> SubtaskState {
    let rank = |s: SubtaskState| match s {
        SubtaskState::Running | SubtaskState::Pending => 3,
        SubtaskState::Failed | SubtaskState::Attention => 2,
        SubtaskState::Skipped => 1,
        SubtaskState::Done => 0,
    };
    if rank(b) > rank(a) {
        b
    } else {
        a
    }
}

/// `Read (3), Bash (2)`; com mais de três nomes, os dois mais usados e `+N` para o resto.
pub fn group_summary(names: &[&str]) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for name in names {
        match counts.iter_mut().find(|(n, _)| n == name) {
            Some((_, c)) => *c += 1,
            None => counts.push((name, 1)),
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    if counts.len() <= 3 {
        return counts
            .iter()
            .map(|(n, c)| format!("{n} ({c})"))
            .collect::<Vec<_>>()
            .join(", ");
    }
    let top = &counts[..2];
    let shown: usize = top.iter().map(|(_, c)| c).sum();
    let mut parts: Vec<String> = top.iter().map(|(n, c)| format!("{n} ({c})")).collect();
    parts.push(format!("+{}", names.len() - shown));
    parts.join(", ")
}

/// Estado de um pedido. O último pedido sem resposta ainda roda; um anterior, foi interrompido.
pub fn run_state(turn: &[TraceStep], live: bool) -> RunState {
    fn walk(steps: &[TraceStep], running: &mut bool, failed: &mut bool) {
        for s in steps {
            match s.state {
                SubtaskState::Running | SubtaskState::Pending => *running = true,
                SubtaskState::Failed => *failed = true,
                _ => {}
            }
            walk(&s.inner, running, failed);
        }
    }
    let (mut running, mut failed) = (false, false);
    walk(turn, &mut running, &mut failed);
    let answered = turn.iter().any(|s| s.kind == StepKind::Reply);
    if live && (running || !answered) {
        RunState::Running
    } else if failed && !answered {
        RunState::Error
    } else if !answered || running {
        RunState::Stopped
    } else if failed {
        RunState::Error
    } else {
        RunState::Done
    }
}

/// Passo com este id, procurando dentro dos subagentes.
pub fn find_step<'a>(steps: &'a [TraceStep], id: &str) -> Option<&'a TraceStep> {
    steps.iter().find_map(|s| {
        (s.id == id)
            .then_some(s)
            .or_else(|| find_step(&s.inner, id))
    })
}

// ---------------------------------------------------------------------------------------------
// Disposição

/// Medidas de uma densidade (normal ou compacta).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dims {
    pub big: Size,
    pub small: Size,
    pub big_radius: f32,
    pub small_radius: f32,
    pub step_x: f32,
    pub gap_y: f32,
    pub pad_x: f32,
    pub pad_y: f32,
}

pub const NORMAL: Dims = Dims {
    big: Size::new(192.0, 58.0),
    small: Size::new(164.0, 44.0),
    big_radius: 12.0,
    small_radius: 10.0,
    step_x: 236.0,
    gap_y: 18.0,
    pad_x: 36.0,
    pad_y: 32.0,
};

pub const COMPACT: Dims = Dims {
    big: Size::new(158.0, 46.0),
    small: Size::new(148.0, 36.0),
    big_radius: 10.0,
    small_radius: 9.0,
    step_x: 188.0,
    gap_y: 8.0,
    pad_x: 20.0,
    pad_y: 18.0,
};

impl Dims {
    pub fn size(&self, kind: NodeKind) -> Size {
        if kind.big() {
            self.big
        } else {
            self.small
        }
    }

    pub fn radius(&self, kind: NodeKind) -> f32 {
        if kind.big() {
            self.big_radius
        } else {
            self.small_radius
        }
    }
}

/// Retângulos dos nós (mesma ordem da árvore) e o tamanho do conteúdo.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub rects: Vec<Rectangle>,
    pub size: Size,
}

/// Árvore da esquerda para a direita: as folhas descem uma a uma, e cada pai fica no meio
/// do primeiro e do último filho.
pub fn layout(tree: &FlowTree, dims: &Dims) -> Layout {
    let mut rects = vec![Rectangle::default(); tree.nodes.len()];
    if tree.nodes.is_empty() {
        return Layout {
            rects,
            size: Size::ZERO,
        };
    }
    let mut next_y = dims.pad_y;
    place(tree, 0, dims, &mut next_y, &mut rects);
    let min_y = rects.iter().map(|r| r.y).fold(f32::INFINITY, f32::min);
    let shift = dims.pad_y - min_y;
    let (mut w, mut h) = (0.0_f32, 0.0_f32);
    for r in &mut rects {
        r.y += shift;
        w = w.max(r.x + r.width);
        h = h.max(r.y + r.height);
    }
    Layout {
        rects,
        size: Size::new(w + dims.pad_x, h + dims.pad_y),
    }
}

fn place(tree: &FlowTree, i: usize, dims: &Dims, next_y: &mut f32, rects: &mut [Rectangle]) {
    let node = &tree.nodes[i];
    let size = dims.size(node.kind);
    let x = dims.pad_x + node.depth as f32 * dims.step_x;
    let top = *next_y;
    let y = if node.children.is_empty() {
        *next_y += size.height + dims.gap_y;
        top
    } else {
        for &c in &node.children {
            place(tree, c, dims, next_y, rects);
        }
        let center = |r: &Rectangle| r.y + r.height / 2.0;
        let first = center(&rects[node.children[0]]);
        let last = center(&rects[*node.children.last().unwrap_or(&node.children[0])]);
        let y = (first + last) / 2.0 - size.height / 2.0;
        // Um pai maior que os filhos não pode subir sobre o vizinho de cima.
        if y < top {
            shift(tree, i, top - y, rects);
            *next_y += top - y;
            top
        } else {
            y
        }
    };
    rects[i] = Rectangle::new(Point::new(x, y), size);
    if !node.children.is_empty() {
        *next_y = next_y.max(y + size.height + dims.gap_y);
    }
}

/// Desce os descendentes de `i` em `dy`.
fn shift(tree: &FlowTree, i: usize, dy: f32, rects: &mut [Rectangle]) {
    for &c in &tree.nodes[i].children {
        rects[c].y += dy;
        shift(tree, c, dy, rects);
    }
}

/// Câmera do grafo: `tela = offset + escala * mundo`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub scale: f32,
    pub offset: Vector,
}

pub const ZOOM_MIN: f32 = 0.15;
pub const ZOOM_MAX: f32 = 2.2;
const FIT_MAX: f32 = 1.15;
const FIT_PAD: f32 = 28.0;

impl Camera {
    /// Enquadra o conteúdo inteiro, centralizado, sem passar de 115%.
    pub fn fit(content: Size, bounds: Size) -> Self {
        if content.width <= 0.0 || content.height <= 0.0 {
            return Camera {
                scale: 1.0,
                offset: Vector::ZERO,
            };
        }
        let sx = (bounds.width - 2.0 * FIT_PAD).max(1.0) / content.width;
        let sy = (bounds.height - 2.0 * FIT_PAD).max(1.0) / content.height;
        let scale = sx.min(sy).clamp(ZOOM_MIN, FIT_MAX);
        Self::framed(content, bounds, scale)
    }

    /// Enquadra pela largura, para o painel estreito: o texto não fica menor que `min` e o
    /// conteúdo começa no topo; o que passar da altura se arrasta.
    pub fn fit_width(content: Size, bounds: Size, min: f32) -> Self {
        if content.width <= 0.0 || content.height <= 0.0 {
            return Self::fit(content, bounds);
        }
        let scale = (bounds.width / content.width).clamp(min, 1.0);
        let mut cam = Self::framed(content, bounds, scale);
        cam.offset.y = CTRL_MARGIN + CTRL_SIZE + 2.0 * CTRL_PAD - 8.0;
        cam
    }

    fn framed(content: Size, bounds: Size, scale: f32) -> Self {
        let w = content.width * scale;
        let ox = if w > bounds.width {
            0.0
        } else {
            (bounds.width - w) / 2.0
        };
        // Mais alto que a tela: começa pelo topo, onde está o pedido.
        let oy = if content.height * scale > bounds.height {
            FIT_PAD
        } else {
            (bounds.height - content.height * scale) / 2.0
        };
        Camera {
            scale,
            offset: Vector::new(ox, oy),
        }
    }

    pub fn to_world(self, p: Point) -> Point {
        Point::new(
            (p.x - self.offset.x) / self.scale,
            (p.y - self.offset.y) / self.scale,
        )
    }

    /// Zoom mantendo fixo o ponto do mundo sob `at`.
    pub fn zoom_at(self, at: Point, factor: f32) -> Self {
        let scale = (self.scale * factor).clamp(ZOOM_MIN, ZOOM_MAX);
        let k = scale / self.scale;
        Camera {
            scale,
            offset: Vector::new(
                at.x - (at.x - self.offset.x) * k,
                at.y - (at.y - self.offset.y) * k,
            ),
        }
    }

    /// Centraliza o ponto do mundo `p` na tela, sem mudar o zoom.
    pub fn centered_on(self, p: Point, bounds: Size) -> Self {
        Camera {
            scale: self.scale,
            offset: Vector::new(
                bounds.width / 2.0 - p.x * self.scale,
                bounds.height / 2.0 - p.y * self.scale,
            ),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Cores

/// Cor do tipo: pedido no acento, subagente roxo, resposta verde-água, ferramentas cinza.
pub fn kind_color(kind: NodeKind, t: &ThemeTokens) -> Color {
    let rgb = |r: u8, g: u8, b: u8| Color::from_rgb8(r, g, b);
    match kind {
        NodeKind::Run => t.accent,
        NodeKind::Subagent if t.is_light => rgb(175, 82, 222),
        NodeKind::Subagent => rgb(191, 90, 242),
        NodeKind::Reply if t.is_light => rgb(48, 176, 199),
        NodeKind::Reply => rgb(64, 200, 224),
        NodeKind::Tool | NodeKind::Group => rgb(142, 142, 147),
    }
}

/// Cor do nó: a do tipo, ou vermelho quando falhou.
pub fn node_color(node: &FlowNode, t: &ThemeTokens) -> Color {
    if node.state == SubtaskState::Failed {
        t.danger
    } else {
        kind_color(node.kind, t)
    }
}

fn phase(now: DateTime<Utc>, period_ms: u32) -> f32 {
    now.timestamp_millis().rem_euclid(i64::from(period_ms)) as f32 / period_ms as f32
}

/// Color of the accent bar on the left of a card: it tells the state, not the kind.
fn state_color(state: SubtaskState, t: &ThemeTokens) -> Color {
    match state {
        SubtaskState::Running | SubtaskState::Pending => t.accent,
        SubtaskState::Done => t.success,
        SubtaskState::Failed => t.danger,
        SubtaskState::Attention => t.warning,
        SubtaskState::Skipped => t.line2,
    }
}

/// Card border: neutral hairline, typed when selected, danger when the step failed.
fn card_border(node: &FlowNode, selected: bool, t: &ThemeTokens) -> (Color, f32) {
    let width = if selected { 1.5 } else { 1.0 };
    let color = if node.state == SubtaskState::Failed {
        with_alpha(t.danger, if selected { 1.0 } else { 0.6 })
    } else if selected {
        kind_color(node.kind, t)
    } else {
        t.line2
    };
    (color, width)
}

/// Point at `u` (0..=1) of the horizontal S curve between two ports.
fn edge_point(p0: Point, p1: Point, u: f32) -> Point {
    let cx = (p0.x + p1.x) / 2.0;
    let v = 1.0 - u;
    let (a, b, c, d) = (v * v * v, 3.0 * v * v * u, 3.0 * v * u * u, u * u * u);
    Point::new(
        a * p0.x + (b + c) * cx + d * p1.x,
        (a + b) * p0.y + (c + d) * p1.y,
    )
}

/// What the cached dot grid depends on, besides the canvas size (the cache tracks that).
#[derive(Debug, Clone, Copy, PartialEq)]
struct GridKey {
    step: f32,
    offset: Vector,
    color: Color,
}

impl GridKey {
    fn new(camera: Camera, t: &ThemeTokens) -> Self {
        let step = GRID_STEP * camera.scale.max(0.5);
        Self {
            step,
            offset: Vector::new(
                camera.offset.x.rem_euclid(step),
                camera.offset.y.rem_euclid(step),
            ),
            color: Color {
                a: t.line2.a * 0.5,
                ..t.line2
            },
        }
    }

    fn paint(self, frame: &mut Frame) {
        let size = frame.size();
        let mut y = self.offset.y;
        while y < size.height {
            let mut x = self.offset.x;
            while x < size.width {
                frame.fill_rectangle(Point::new(x, y), Size::new(1.6, 1.6), self.color);
                x += self.step;
            }
            y += self.step;
        }
    }
}

const GRID_STEP: f32 = 22.0;
const ORBIT_SEGMENTS: usize = 12;

/// Opacity factor of the k-th segment of an orbital arc: full in the middle, faint at the ends.
fn orbit_fade(k: usize) -> f32 {
    let edge = k.min(ORBIT_SEGMENTS - 1 - k) as f32;
    ((edge + 0.5) / 3.5).min(1.0)
}

// ---------------------------------------------------------------------------------------------
// Canvas do grafo

/// Botões do controle no canto do grafo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Control {
    Compact,
    ZoomOut,
    ZoomIn,
    Fit,
    Focus,
}

const CONTROLS: [Control; 5] = [
    Control::Compact,
    Control::ZoomOut,
    Control::ZoomIn,
    Control::Fit,
    Control::Focus,
];
const CTRL_SIZE: f32 = 26.0;
const CTRL_PAD: f32 = 3.0;
const CTRL_MARGIN: f32 = 12.0;

impl Control {
    fn tip(self, compact: bool) -> &'static str {
        match self {
            Control::Compact if compact => tr("Espaçar"),
            Control::Compact => tr("Compactar"),
            Control::ZoomOut => tr("Diminuir zoom"),
            Control::ZoomIn => tr("Aumentar zoom"),
            Control::Fit => tr("Ajustar à tela"),
            Control::Focus => tr("Ir ao passo em execução"),
        }
    }
}

/// Estado do canvas do grafo entre eventos.
#[derive(Debug, Default)]
pub struct GraphState {
    /// Raiz a que a câmera pertence; outro pedido volta a enquadrar tudo.
    key: String,
    /// `None`: enquadrado automaticamente.
    camera: Option<Camera>,
    compact: Option<bool>,
    press: Option<(Point, Camera)>,
    dragging: bool,
    /// Dot grid, redrawn only when the camera, theme or size changes.
    grid: canvas::Cache,
    grid_key: Cell<Option<GridKey>>,
}

/// Grafo de um pedido.
pub struct GraphCanvas<Message> {
    pub tree: FlowTree,
    pub selected: Option<String>,
    pub tokens: ThemeTokens,
    pub ui_font: Font,
    pub strong_font: Font,
    pub mono_font: Font,
    pub now: DateTime<Utc>,
    pub decimal_comma: bool,
    /// Densidade inicial (o painel lateral começa compacto).
    pub compact: bool,
    /// Enquadra pela largura e pelo topo (painel lateral) em vez do conteúdo inteiro.
    pub fit_width: bool,
    pub on_select: fn(String) -> Message,
    pub on_toggle_group: fn(String) -> Message,
}

impl<Message> GraphCanvas<Message> {
    fn dims(&self, state: &GraphState) -> &'static Dims {
        if self.is_compact(state) {
            &COMPACT
        } else {
            &NORMAL
        }
    }

    fn is_compact(&self, state: &GraphState) -> bool {
        state.compact.unwrap_or(self.compact)
    }

    fn key(&self) -> &str {
        self.tree.nodes.first().map_or("", |n| n.id.as_str())
    }

    fn camera(&self, state: &GraphState, layout: &Layout, bounds: Size) -> Camera {
        match state.camera {
            Some(c) if state.key == self.key() => c,
            _ if self.fit_width => {
                self.follow(Camera::fit_width(layout.size, bounds, 0.9), layout, bounds)
            }
            _ => Camera::fit(layout.size, bounds),
        }
    }

    /// No painel estreito, puxa a câmera até o passo em execução ficar à vista.
    fn follow(&self, mut cam: Camera, layout: &Layout, bounds: Size) -> Camera {
        let Some(i) = self.tree.running() else {
            return cam;
        };
        let r = layout.rects[i];
        let right = (r.x + r.width) * cam.scale + cam.offset.x;
        if right > bounds.width - 12.0 {
            cam.offset.x -= right - (bounds.width - 12.0);
        }
        let bottom = (r.y + r.height) * cam.scale + cam.offset.y;
        if bottom > bounds.height - 12.0 {
            cam.offset.y -= bottom - (bounds.height - 12.0);
        }
        cam
    }

    fn controls_rect(bounds: Size) -> Rectangle {
        let w = CONTROLS.len() as f32 * CTRL_SIZE + 2.0 * CTRL_PAD;
        let h = CTRL_SIZE + 2.0 * CTRL_PAD;
        Rectangle::new(
            Point::new(bounds.width - CTRL_MARGIN - w, CTRL_MARGIN),
            Size::new(w, h),
        )
    }

    fn control_at(bounds: Size, p: Point) -> Option<Control> {
        let r = Self::controls_rect(bounds);
        if !r.contains(p) {
            return None;
        }
        let i = ((p.x - r.x - CTRL_PAD) / CTRL_SIZE).floor();
        (i >= 0.0)
            .then(|| CONTROLS.get(i as usize).copied())
            .flatten()
    }

    fn node_at(&self, layout: &Layout, camera: Camera, p: Point) -> Option<usize> {
        let w = camera.to_world(p);
        layout.rects.iter().rposition(|r| r.contains(w))
    }

    fn set_camera(&self, state: &mut GraphState, camera: Camera) {
        state.key = self.key().to_string();
        state.camera = Some(camera);
    }
}

impl<Message> canvas::Program<Message> for GraphCanvas<Message> {
    type State = GraphState;

    fn update(
        &self,
        state: &mut GraphState,
        event: canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> (canvas::event::Status, Option<Message>) {
        use canvas::event::Status::{Captured, Ignored};
        if state.key != self.key() {
            state.camera = None;
        }
        let size = bounds.size();
        let layout = layout(&self.tree, self.dims(state));
        let camera = self.camera(state, &layout, size);
        let canvas::Event::Mouse(ev) = event else {
            return (Ignored, None);
        };
        match ev {
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                let Some(p) = cursor.position_in(bounds) else {
                    return (Ignored, None);
                };
                if let Some(control) = Self::control_at(size, p) {
                    let center = Point::new(size.width / 2.0, size.height / 2.0);
                    match control {
                        Control::Compact => {
                            state.compact = Some(!self.is_compact(state));
                            state.camera = None;
                        }
                        Control::ZoomOut => {
                            self.set_camera(state, camera.zoom_at(center, 1.0 / 1.2))
                        }
                        Control::ZoomIn => self.set_camera(state, camera.zoom_at(center, 1.2)),
                        Control::Fit => state.camera = None,
                        Control::Focus => {
                            if let Some(i) = self.tree.running() {
                                let r = layout.rects[i];
                                let c = Point::new(r.center_x(), r.center_y());
                                let cam = Camera {
                                    scale: camera.scale.max(0.8),
                                    ..camera
                                };
                                self.set_camera(state, cam.centered_on(c, size));
                            }
                        }
                    }
                    return (Captured, None);
                }
                state.press = Some((p, camera));
                state.dragging = false;
                (Captured, None)
            }
            mouse::Event::CursorMoved { .. } => {
                let Some((start, cam0)) = state.press else {
                    return (Ignored, None);
                };
                let Some(pos) = cursor.position() else {
                    return (Ignored, None);
                };
                let p = Point::new(pos.x - bounds.x, pos.y - bounds.y);
                let delta = Vector::new(p.x - start.x, p.y - start.y);
                if !state.dragging && delta.x.hypot(delta.y) < 4.0 {
                    return (Captured, None);
                }
                state.dragging = true;
                let moved = Camera {
                    offset: cam0.offset + delta,
                    ..cam0
                };
                self.set_camera(state, moved);
                (Captured, None)
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) => {
                let Some((start, cam0)) = state.press.take() else {
                    return (Ignored, None);
                };
                if std::mem::take(&mut state.dragging) {
                    return (Captured, None);
                }
                let Some(i) = self.node_at(&layout, cam0, start) else {
                    return (Captured, None);
                };
                let node = &self.tree.nodes[i];
                let msg = if node.kind == NodeKind::Group {
                    (self.on_toggle_group)(node.id.clone())
                } else {
                    (self.on_select)(node.id.clone())
                };
                (Captured, Some(msg))
            }
            mouse::Event::WheelScrolled { delta } => {
                let Some(p) = cursor.position_in(bounds) else {
                    return (Ignored, None);
                };
                let y = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => y,
                    mouse::ScrollDelta::Pixels { y, .. } => y / 40.0,
                };
                if y == 0.0 {
                    return (Ignored, None);
                }
                self.set_camera(state, camera.zoom_at(p, 1.12_f32.powf(y)));
                (Captured, None)
            }
            _ => (Ignored, None),
        }
    }

    fn mouse_interaction(
        &self,
        state: &GraphState,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.dragging {
            return mouse::Interaction::Grabbing;
        }
        let Some(p) = cursor.position_in(bounds) else {
            return mouse::Interaction::default();
        };
        let size = bounds.size();
        if Self::control_at(size, p).is_some() {
            return mouse::Interaction::Pointer;
        }
        let layout = layout(&self.tree, self.dims(state));
        let camera = self.camera(state, &layout, size);
        if self.node_at(&layout, camera, p).is_some() {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::Grab
        }
    }

    fn draw(
        &self,
        state: &GraphState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let t = self.tokens;
        let size = bounds.size();
        let mut frame = Frame::new(renderer, size);
        let dims = self.dims(state);
        let layout = layout(&self.tree, dims);
        let camera = self.camera(state, &layout, size);

        let key = GridKey::new(camera, &t);
        if state.grid_key.replace(Some(key)) != Some(key) {
            state.grid.clear();
        }
        let grid = state.grid.draw(renderer, size, |frame| key.paint(frame));

        frame.with_save(|frame| {
            frame.translate(camera.offset);
            frame.scale(camera.scale);
            self.draw_orbits(frame, &layout);
            self.draw_edges(frame, &layout);
            for (i, r) in layout.rects.iter().enumerate() {
                self.draw_node(frame, i, *r, dims);
            }
        });

        self.draw_controls(&mut frame, state, size, cursor.position_in(bounds));
        vec![grid, frame.into_geometry()]
    }
}

impl<Message> GraphCanvas<Message> {
    /// Faint arcs centered on the request, one through each column, fading at both ends.
    fn draw_orbits(&self, frame: &mut Frame, layout: &Layout) {
        let Some(root) = layout.rects.first() else {
            return;
        };
        let center = Point::new(root.center_x(), root.center_y());
        let ring = self.tokens.line2;
        let mut columns: Vec<f32> = layout.rects[1..]
            .iter()
            .map(|r| r.center_x() - center.x)
            .collect();
        columns.sort_by(f32::total_cmp);
        columns.dedup_by(|a, b| (*a - *b).abs() < 40.0);
        let reach = layout.size.height.max(320.0) * 0.75;
        for radius in columns {
            let sweep = (reach / radius).min(1.0).asin();
            // Flat segments instead of a gradient stroke: the gradient shader crashes
            // software OpenGL (llvmpipe) on ARM.
            let step = 2.0 * sweep / ORBIT_SEGMENTS as f32;
            for k in 0..ORBIT_SEGMENTS {
                let from = -sweep + k as f32 * step;
                let arc = Path::new(|p| {
                    p.arc(canvas::path::Arc {
                        center,
                        radius,
                        start_angle: Radians(from),
                        end_angle: Radians(from + step),
                    });
                });
                let alpha = ring.a * orbit_fade(k);
                frame.stroke(
                    &arc,
                    Stroke::default()
                        .with_width(1.0)
                        .with_color(Color { a: alpha, ..ring }),
                );
            }
        }
    }

    fn draw_edges(&self, frame: &mut Frame, layout: &Layout) {
        let t = self.tokens;
        let neutral = with_alpha(t.text_muted, 0.35);
        for (i, node) in self.tree.nodes.iter().enumerate() {
            let Some(parent) = node.parent else { continue };
            let (a, b) = (layout.rects[parent], layout.rects[i]);
            let p0 = Point::new(a.x + a.width, a.center_y());
            let p1 = Point::new(b.x, b.center_y());
            let cx = (p0.x + p1.x) / 2.0;
            let path = Path::new(|p| {
                p.move_to(p0);
                p.bezier_curve_to(Point::new(cx, p0.y), Point::new(cx, p1.y), p1);
            });
            let hot = self
                .selected
                .as_deref()
                .is_some_and(|s| s == node.id || s == self.tree.nodes[parent].id);
            let live = is_live(node.state);
            let (color, width) = match node.state {
                SubtaskState::Failed => (with_alpha(t.danger, 0.75), 1.5),
                SubtaskState::Attention => (t.warning, 1.5),
                _ if live => (t.accent, 1.5),
                _ if hot => (with_alpha(t.accent, 0.8), 1.5),
                SubtaskState::Skipped => (t.line2, 1.25),
                _ => (neutral, 1.5),
            };
            let mut stroke = Stroke::default().with_width(width).with_color(color);
            if node.state == SubtaskState::Attention {
                stroke.line_dash = LineDash {
                    segments: &[3.0, 5.0],
                    offset: 0,
                };
            }
            frame.stroke(&path, stroke);
            if live {
                let at = edge_point(p0, p1, phase(self.now, 2200));
                frame.fill(&Path::circle(at, 2.6), t.accent);
            }
            let port = Path::circle(p1, 3.0);
            frame.fill(&port, t.raised);
            frame.stroke(&port, Stroke::default().with_width(1.5).with_color(color));
        }
    }

    fn draw_node(&self, frame: &mut Frame, i: usize, r: Rectangle, dims: &Dims) {
        let t = self.tokens;
        let node = &self.tree.nodes[i];
        let color = node_color(node, &t);
        let radius = dims.radius(node.kind);
        let selected = self.selected.as_deref() == Some(node.id.as_str());
        let card = |frame: &mut Frame, at: Point, stroke: Color, width: f32| {
            let shape = Path::rounded_rectangle(at, r.size(), radius.into());
            frame.fill(&shape, t.raised);
            frame.stroke(
                &shape,
                Stroke::default().with_width(width).with_color(stroke),
            );
        };

        if node.kind == NodeKind::Group {
            for k in [2.0, 1.0] {
                let back = Point::new(r.x + 5.0 * k, r.y + 4.0 * k);
                card(frame, back, t.line2, 1.0);
            }
        }
        if is_live(node.state) {
            let pulse = 0.5 + 0.5 * (phase(self.now, 1600) * std::f32::consts::TAU).sin();
            let halo = Path::rounded_rectangle(
                Point::new(r.x - 4.0, r.y - 4.0),
                Size::new(r.width + 8.0, r.height + 8.0),
                (radius + 4.0).into(),
            );
            frame.stroke(
                &halo,
                Stroke::default()
                    .with_width(4.0)
                    .with_color(with_alpha(t.accent, 0.05 + 0.08 * pulse)),
            );
        }
        let (ring, width) = card_border(node, selected, &t);
        card(frame, r.position(), ring, width);
        if node.state == SubtaskState::Failed {
            let shape = Path::rounded_rectangle(r.position(), r.size(), radius.into());
            frame.fill(&shape, with_alpha(t.danger, 0.08));
        }
        let inset = (r.height * 0.18).min(11.0);
        let bar = Path::rounded_rectangle(
            Point::new(r.x + 6.0, r.y + inset),
            Size::new(3.0, r.height - 2.0 * inset),
            1.5.into(),
        );
        frame.fill(&bar, state_color(node.state, &t));

        let big = node.kind.big();
        let h = r.height;
        let left = r.x + 17.0;
        let label_y = r.y + if big { h * 0.29 } else { h * 0.32 };
        let text = |frame: &mut Frame,
                    content: String,
                    at: Point,
                    color: Color,
                    size: f32,
                    font: Font,
                    right: bool| {
            frame.fill_text(canvas::Text {
                content,
                position: at,
                color,
                size: Pixels(size),
                font,
                horizontal_alignment: if right {
                    alignment::Horizontal::Right
                } else {
                    alignment::Horizontal::Left
                },
                vertical_alignment: alignment::Vertical::Center,
                ..canvas::Text::default()
            });
        };
        let duration = node
            .duration_ms(self.now)
            .map(|ms| agent_flow::duration_label(ms, self.decimal_comma));
        let dur_chars = duration.as_ref().map_or(0, |d| d.chars().count() + 2);
        let inner_w = r.width - 29.0;
        let fits =
            |px: f32, chars_off: usize| ((inner_w / px) as usize).saturating_sub(chars_off).max(4);
        text(
            frame,
            truncate_chars(&node.kind_label(), fits(6.2, dur_chars)),
            Point::new(left, label_y),
            color,
            11.0,
            self.strong_font,
            false,
        );
        if let Some(d) = duration {
            let live = is_live(node.state);
            text(
                frame,
                d,
                Point::new(r.x + r.width - 10.0, label_y),
                if live { t.accent } else { t.text_muted },
                10.5,
                if live {
                    self.strong_font
                } else {
                    self.mono_font
                },
                true,
            );
        }
        let title = match node.kind {
            NodeKind::Group => node.summary.clone(),
            _ if node.title.is_empty() => node.tool.clone(),
            _ => node.title.clone(),
        };
        if big {
            // No cartão compacto só cabem duas linhas: a terceira sairia por cima do título.
            let sub = if h < 54.0 {
                String::new()
            } else {
                node.subtitle()
            };
            text(
                frame,
                truncate_chars(&title, fits(6.9, 0)),
                Point::new(left, r.y + h * if h < 54.0 { 0.68 } else { 0.6 }),
                t.text_primary,
                12.5,
                self.strong_font,
                false,
            );
            if !sub.is_empty() {
                text(
                    frame,
                    truncate_chars(&sub, fits(5.9, 0)),
                    Point::new(left, r.y + h * 0.84),
                    t.text_muted,
                    10.5,
                    self.ui_font,
                    false,
                );
            }
        } else {
            let font = if node.kind == NodeKind::Group {
                self.ui_font
            } else {
                self.mono_font
            };
            text(
                frame,
                truncate_chars(
                    &title,
                    fits(
                        if node.kind == NodeKind::Group {
                            6.0
                        } else {
                            6.9
                        },
                        0,
                    ),
                ),
                Point::new(left, r.y + h * 0.7),
                t.text_primary,
                11.5,
                font,
                false,
            );
        }
    }

    fn draw_controls(
        &self,
        frame: &mut Frame,
        state: &GraphState,
        size: Size,
        cursor: Option<Point>,
    ) {
        let t = self.tokens;
        let pill = Self::controls_rect(size);
        let shape =
            Path::rounded_rectangle(pill.position(), pill.size(), (pill.height / 2.0).into());
        frame.fill(&shape, t.raised);
        frame.stroke(&shape, Stroke::default().with_width(1.0).with_color(t.line));
        let hover = cursor.and_then(|p| Self::control_at(size, p));
        let compact = self.is_compact(state);
        let has_running = self.tree.running().is_some();
        for (k, control) in CONTROLS.iter().enumerate() {
            let x = pill.x + CTRL_PAD + k as f32 * CTRL_SIZE;
            let c = Point::new(x + CTRL_SIZE / 2.0, pill.y + CTRL_PAD + CTRL_SIZE / 2.0);
            let enabled = *control != Control::Focus || has_running;
            if hover == Some(*control) && enabled {
                frame.fill(&Path::circle(c, CTRL_SIZE / 2.0 - 1.0), t.hover);
            }
            let on = *control == Control::Compact && compact;
            let ink = if !enabled {
                with_alpha(t.text_muted, 0.4)
            } else if on {
                t.accent
            } else {
                t.text_secondary
            };
            let stroke = Stroke::default().with_width(1.4).with_color(ink);
            match control {
                Control::Compact => {
                    for (dy, w) in [(-3.5, 10.0), (0.0, 10.0), (3.5, 10.0)] {
                        let p = Path::line(
                            Point::new(c.x - w / 2.0, c.y + dy),
                            Point::new(c.x + w / 2.0, c.y + dy),
                        );
                        frame.stroke(&p, stroke);
                    }
                }
                Control::ZoomOut | Control::ZoomIn => {
                    frame.stroke(
                        &Path::line(Point::new(c.x - 5.0, c.y), Point::new(c.x + 5.0, c.y)),
                        stroke,
                    );
                    if *control == Control::ZoomIn {
                        frame.stroke(
                            &Path::line(Point::new(c.x, c.y - 5.0), Point::new(c.x, c.y + 5.0)),
                            stroke,
                        );
                    }
                }
                Control::Fit => {
                    let (h, l) = (5.5, 3.0);
                    for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                        let corner = Point::new(c.x + sx * h, c.y + sy * h);
                        let p = Path::new(|b| {
                            b.move_to(Point::new(corner.x, corner.y - sy * l));
                            b.line_to(corner);
                            b.line_to(Point::new(corner.x - sx * l, corner.y));
                        });
                        frame.stroke(&p, stroke);
                    }
                }
                Control::Focus => {
                    frame.stroke(&Path::circle(c, 5.0), stroke);
                    frame.fill(&Path::circle(c, 1.8), ink);
                }
            }
        }
        if let Some(control) = hover {
            let tip = control.tip(compact);
            let w = tip.chars().count() as f32 * 6.3 + 16.0;
            let r = Rectangle::new(
                Point::new(pill.x + pill.width - w, pill.y + pill.height + 6.0),
                Size::new(w, 22.0),
            );
            let bg = Path::rounded_rectangle(r.position(), r.size(), 6.0.into());
            frame.fill(&bg, t.raised);
            frame.stroke(&bg, Stroke::default().with_width(1.0).with_color(t.line));
            frame.fill_text(canvas::Text {
                content: tip.to_string(),
                position: Point::new(r.center_x(), r.center_y()),
                color: t.text_secondary,
                size: Pixels(11.0),
                font: self.ui_font,
                horizontal_alignment: alignment::Horizontal::Center,
                vertical_alignment: alignment::Vertical::Center,
                ..canvas::Text::default()
            });
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Linha do tempo

const TL_NAME_W: f32 = 270.0;
const TL_ROW_H: f32 = 28.0;
const TL_RULER_H: f32 = 28.0;
const TL_INDENT: f32 = 14.0;
const TL_BAR_H: f32 = 10.0;

/// Linha do tempo de um pedido: um nome por linha (com a árvore à esquerda) e a barra de
/// cada passo no tempo do pedido. Os passos lentos (40% ou mais do total) ganham contorno.
pub struct TimelineCanvas<Message> {
    pub tree: FlowTree,
    pub selected: Option<String>,
    pub tokens: ThemeTokens,
    pub ui_font: Font,
    pub mono_font: Font,
    pub now: DateTime<Utc>,
    pub decimal_comma: bool,
    pub on_select: fn(String) -> Message,
}

/// Altura do conteúdo da linha do tempo para uma árvore.
pub fn timeline_height(tree: &FlowTree) -> f32 {
    TL_RULER_H + tree.nodes.len() as f32 * TL_ROW_H + 8.0
}

/// Início e fim do pedido, em milissegundos desde o início.
fn timeline_range(tree: &FlowTree, now: DateTime<Utc>) -> (Option<DateTime<Utc>>, i64) {
    let start = tree.nodes.iter().filter_map(|n| n.started).min();
    let Some(start) = start else {
        return (None, 0);
    };
    let end = tree
        .nodes
        .iter()
        .filter_map(|n| match n.ended {
            Some(e) => Some(e),
            None if is_live(n.state) => Some(now),
            None => n.started,
        })
        .max()
        .unwrap_or(start);
    (Some(start), (end - start).num_milliseconds().max(1))
}

/// Posição de uma barra `(x, largura)` dentro da pista `[x0, x0 + width]`.
pub fn bar_span(from_ms: i64, to_ms: i64, total_ms: i64, x0: f32, width: f32) -> (f32, f32) {
    if total_ms <= 0 {
        return (x0, 3.0_f32.min(width));
    }
    let a = (from_ms as f32 / total_ms as f32).clamp(0.0, 1.0);
    let b = (to_ms as f32 / total_ms as f32).clamp(a, 1.0);
    (x0 + a * width, ((b - a) * width).max(3.0).min(width))
}

/// Passo lento: não é a raiz e levou 40% ou mais de um pedido de pelo menos 200 ms.
pub fn is_bottleneck(duration_ms: i64, total_ms: i64, root: bool) -> bool {
    !root && total_ms >= 200 && duration_ms as f64 >= total_ms as f64 * 0.4
}

impl<Message> TimelineCanvas<Message> {
    fn row_at(&self, p: Point) -> Option<usize> {
        if p.y < TL_RULER_H {
            return None;
        }
        let row = ((p.y - TL_RULER_H) / TL_ROW_H) as usize;
        (row < self.tree.nodes.len()).then_some(row)
    }
}

impl<Message> canvas::Program<Message> for TimelineCanvas<Message> {
    type State = ();

    fn update(
        &self,
        _state: &mut (),
        event: canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> (canvas::event::Status, Option<Message>) {
        use canvas::event::Status::{Captured, Ignored};
        let canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) = event else {
            return (Ignored, None);
        };
        let Some(p) = cursor.position_in(bounds) else {
            return (Ignored, None);
        };
        let order = self.tree.ordered();
        match self.row_at(p).and_then(|row| order.get(row)) {
            Some(&i) => (
                Captured,
                Some((self.on_select)(self.tree.nodes[i].id.clone())),
            ),
            None => (Ignored, None),
        }
    }

    fn mouse_interaction(
        &self,
        _state: &(),
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        match cursor.position_in(bounds).and_then(|p| self.row_at(p)) {
            Some(_) => mouse::Interaction::Pointer,
            None => mouse::Interaction::default(),
        }
    }

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let t = self.tokens;
        let size = bounds.size();
        let mut frame = Frame::new(renderer, size);
        let (start, total) = timeline_range(&self.tree, self.now);
        let lane_x = TL_NAME_W + 12.0;
        let lane_w = (size.width - lane_x - 84.0).max(40.0);
        let hover = cursor.position_in(bounds).and_then(|p| self.row_at(p));
        let text = |frame: &mut Frame,
                    content: String,
                    at: Point,
                    color: Color,
                    size: f32,
                    font: Font,
                    align: alignment::Horizontal| {
            frame.fill_text(canvas::Text {
                content,
                position: at,
                color,
                size: Pixels(size),
                font,
                horizontal_alignment: align,
                vertical_alignment: alignment::Vertical::Center,
                ..canvas::Text::default()
            });
        };

        // Régua: cinco marcas, com linhas verticais leves.
        for k in 0..=4 {
            let x = lane_x + lane_w * k as f32 / 4.0;
            frame.fill_rectangle(
                Point::new(x, TL_RULER_H - 6.0),
                Size::new(1.0, size.height),
                with_alpha(t.text_muted, 0.14),
            );
            let label = agent_flow::duration_label(total * k / 4, self.decimal_comma);
            let align = match k {
                0 => alignment::Horizontal::Left,
                4 => alignment::Horizontal::Right,
                _ => alignment::Horizontal::Center,
            };
            text(
                &mut frame,
                label,
                Point::new(x, TL_RULER_H / 2.0 - 2.0),
                t.text_muted,
                10.5,
                self.mono_font,
                align,
            );
        }
        frame.fill_rectangle(
            Point::new(0.0, TL_RULER_H - 1.0),
            Size::new(size.width, 1.0),
            t.line,
        );

        let order = self.tree.ordered();
        for (row, &i) in order.iter().enumerate() {
            let node = &self.tree.nodes[i];
            let y = TL_RULER_H + row as f32 * TL_ROW_H;
            let cy = y + TL_ROW_H / 2.0;
            let selected = self.selected.as_deref() == Some(node.id.as_str());
            if selected || hover == Some(row) {
                frame.fill_rectangle(
                    Point::new(0.0, y),
                    Size::new(size.width, TL_ROW_H),
                    if selected { t.sel } else { t.hover },
                );
            }
            let color = node_color(node, &t);
            // Guias da árvore: um cotovelo do pai até o nome.
            let x = 12.0 + node.depth as f32 * TL_INDENT;
            if node.depth > 0 {
                let gx = x - TL_INDENT + 4.0;
                let guide = Path::new(|b| {
                    b.move_to(Point::new(gx, y - 2.0));
                    b.line_to(Point::new(gx, cy));
                    b.line_to(Point::new(x - 2.0, cy));
                });
                frame.stroke(
                    &guide,
                    Stroke::default().with_width(1.0).with_color(t.line2),
                );
            }
            frame.fill(&Path::circle(Point::new(x + 3.0, cy), 3.0), color);
            let name = match node.kind {
                NodeKind::Tool if !node.title.is_empty() => {
                    format!("{} · {}", node.tool, node.title)
                }
                NodeKind::Group => format!("{} · {}", node.kind_label(), node.summary),
                NodeKind::Subagent if !node.title.is_empty() => {
                    format!("{} · {}", node.kind_label(), node.title)
                }
                NodeKind::Run | NodeKind::Reply if !node.title.is_empty() => {
                    format!("{} · {}", node.kind_label(), node.title)
                }
                _ => node.kind_label(),
            };
            let max = ((TL_NAME_W - x - 14.0) / 6.6) as usize;
            text(
                &mut frame,
                truncate_chars(&name, max.max(6)),
                Point::new(x + 11.0, cy),
                if node.state == SubtaskState::Failed {
                    t.danger
                } else {
                    t.text_primary
                },
                12.0,
                self.ui_font,
                alignment::Horizontal::Left,
            );

            let (Some(origin), Some(s)) = (start, node.started) else {
                continue;
            };
            let from = (s - origin).num_milliseconds();
            let dur = node.duration_ms(self.now).unwrap_or(0);
            let span_ms = match node.ended {
                Some(e) => (e - s).num_milliseconds(),
                None => dur,
            };
            let (bx, bw) = bar_span(from, from + span_ms, total, lane_x, lane_w);
            let bar = Path::rounded_rectangle(
                Point::new(bx, cy - TL_BAR_H / 2.0),
                Size::new(bw, TL_BAR_H),
                3.0.into(),
            );
            let live = is_live(node.state);
            let alpha = if live {
                0.55 + 0.35 * (phase(self.now, 1400) * std::f32::consts::TAU).sin().abs()
            } else {
                0.85
            };
            frame.fill(&bar, with_alpha(color, alpha));
            if is_bottleneck(dur, total, node.parent.is_none()) {
                let outline = Path::rounded_rectangle(
                    Point::new(bx - 2.0, cy - TL_BAR_H / 2.0 - 2.0),
                    Size::new(bw + 4.0, TL_BAR_H + 4.0),
                    4.0.into(),
                );
                frame.stroke(
                    &outline,
                    Stroke::default().with_width(1.2).with_color(t.warning),
                );
            }
            text(
                &mut frame,
                agent_flow::duration_label(dur, self.decimal_comma),
                Point::new(bx + bw + 6.0, cy),
                if live { t.accent } else { t.text_muted },
                10.5,
                self.mono_font,
                alignment::Horizontal::Left,
            );
        }
        vec![frame.into_geometry()]
    }
}

// ---------------------------------------------------------------------------------------------
// Lista de pedidos

/// Filtro da lista de pedidos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RunFilter {
    #[default]
    All,
    Live,
    Errors,
}

impl RunFilter {
    pub fn keeps(self, state: RunState) -> bool {
        match self {
            RunFilter::All => true,
            RunFilter::Live => state == RunState::Running,
            RunFilter::Errors => state == RunState::Error,
        }
    }
}

/// O que o centro mostra: o grafo ou a linha do tempo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FlowMode {
    #[default]
    Graph,
    Timeline,
}

/// Um pedido na lista da esquerda.
#[derive(Debug, Clone, PartialEq)]
pub struct RunSummary {
    pub title: String,
    pub state: RunState,
    pub started: Option<DateTime<Utc>>,
    pub tools: usize,
    pub duration_ms: Option<i64>,
}

impl RunSummary {
    pub fn of(turn: &[TraceStep], live: bool, now: DateTime<Utc>) -> Self {
        let tree = FlowTree::build(turn, &[], false, live, now);
        let root = &tree.nodes[0];
        let title = if root.title.is_empty() {
            tr("Pedido sem texto").to_string()
        } else {
            root.title.clone()
        };
        let (_, total) = timeline_range(&tree, now);
        Self {
            title,
            state: run_state(turn, live),
            started: root.started,
            tools: tree.tool_count(),
            duration_ms: root.started.map(|_| total),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Textos da lista de pedidos

/// "agora", "há 3 min", "há 2 h", ou a data.
pub fn relative_time(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let secs = (now - at).num_seconds().max(0);
    if secs < 45 {
        tr("agora").to_string()
    } else if secs < 3_600 {
        trf("há {count} min", &[("count", &((secs + 30) / 60).max(1))])
    } else if secs < 86_400 {
        trf("há {count} h", &[("count", &(secs / 3_600))])
    } else {
        at.with_timezone(&Local).format("%d/%m %H:%M").to_string()
    }
}

/// Hora local de um passo, com segundos.
pub fn clock_time(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local).format("%H:%M:%S").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(s: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, s).unwrap()
    }

    fn step(id: &str, kind: StepKind, tool: &str, from: u32, to: Option<u32>) -> TraceStep {
        TraceStep {
            id: id.into(),
            kind,
            tool: tool.into(),
            title: format!("t-{id}"),
            input: String::new(),
            output: String::new(),
            state: if to.is_some() {
                SubtaskState::Done
            } else {
                SubtaskState::Running
            },
            started: Some(at(from)),
            ended: to.map(at),
            level: 0,
            inner: Vec::new(),
        }
    }

    fn turn() -> Vec<TraceStep> {
        let mut sub = step("s", StepKind::Subagent, "Explore", 3, Some(8));
        sub.inner = vec![
            step("sp", StepKind::Prompt, "", 3, Some(3)),
            step("s1", StepKind::Tool, "Grep", 4, Some(5)),
        ];
        vec![
            step("p", StepKind::Prompt, "", 0, Some(0)),
            step("a", StepKind::Tool, "Read", 1, Some(2)),
            step("b", StepKind::Tool, "Read", 2, Some(3)),
            sub,
            step("c", StepKind::Tool, "Bash", 8, Some(9)),
            step("r", StepKind::Reply, "", 9, Some(10)),
        ]
    }

    #[test]
    fn leaf_tools_of_a_parent_become_one_group_until_expanded() {
        let tree = FlowTree::build(&turn(), &[], true, false, at(20));
        let kinds: Vec<NodeKind> = tree.nodes[0]
            .children
            .iter()
            .map(|&i| tree.nodes[i].kind)
            .collect();
        assert_eq!(
            kinds,
            [NodeKind::Group, NodeKind::Subagent, NodeKind::Reply]
        );
        let g = &tree.nodes[tree.nodes[0].children[0]];
        assert_eq!(g.id, "group:p");
        assert_eq!(g.grouped, ["a", "b", "c"]);
        assert_eq!(g.summary, "Read (2), Bash (1)");
        assert_eq!(g.summed_ms, Some(3_000));
        // Um só filho do subagente não vira grupo, e o pedido interno some.
        let s = &tree.nodes[tree.find("s").unwrap()];
        assert_eq!(s.children.len(), 1);
        assert_eq!(tree.nodes[s.children[0]].id, "s1");
        assert_eq!(tree.nodes[0].steps, 6);
        assert_eq!(tree.nodes[0].state, SubtaskState::Done);

        let open = FlowTree::build(&turn(), &["group:p".to_string()], true, false, at(20));
        assert_eq!(open.nodes[0].children.len(), 5);
        assert_eq!(open.tool_count(), 5);
    }

    #[test]
    fn summary_keeps_the_two_most_used_tools_past_three() {
        assert_eq!(
            group_summary(&["Read", "Bash", "Read"]),
            "Read (2), Bash (1)"
        );
        assert_eq!(
            group_summary(&["Read", "Bash", "Read", "Edit", "Grep", "Bash", "Read"]),
            "Read (3), Bash (2), +2"
        );
    }

    #[test]
    fn layout_runs_left_to_right_with_parents_between_their_children() {
        let tree = FlowTree::build(&turn(), &["group:p".to_string()], true, false, at(20));
        let l = layout(&tree, &NORMAL);
        let root = l.rects[0];
        assert_eq!(root.x, NORMAL.pad_x);
        let kids: Vec<Rectangle> = tree.nodes[0].children.iter().map(|&c| l.rects[c]).collect();
        assert!(kids.iter().all(|r| r.x == NORMAL.pad_x + NORMAL.step_x));
        assert!(kids
            .windows(2)
            .all(|w| w[1].y >= w[0].y + w[0].height + NORMAL.gap_y - 0.01));
        let mid = (kids[0].center_y() + kids[kids.len() - 1].center_y()) / 2.0;
        assert!((root.center_y() - mid).abs() < 0.01);
        let inner = l.rects[tree.find("s1").unwrap()];
        assert_eq!(inner.x, NORMAL.pad_x + 2.0 * NORMAL.step_x);
        assert!(l.rects.iter().all(|r| r.y >= NORMAL.pad_y - 0.01));
        assert!(l.size.width >= inner.x + inner.width);
    }

    #[test]
    fn run_state_tells_live_stopped_and_failed_turns_apart() {
        let done = turn();
        assert_eq!(run_state(&done, true), RunState::Done);
        let mut open = done.clone();
        open.pop();
        assert_eq!(run_state(&open, true), RunState::Running);
        assert_eq!(run_state(&open, false), RunState::Stopped);
        let mut failed = open.clone();
        failed[1].state = SubtaskState::Failed;
        assert_eq!(run_state(&failed, false), RunState::Error);
        let tree = FlowTree::build(&open, &[], true, true, at(20));
        assert_eq!(tree.nodes[0].state, SubtaskState::Running);
        assert_eq!(tree.nodes[0].ended, None);
    }

    #[test]
    fn fit_centers_small_graphs_and_never_zooms_past_115_percent() {
        let c = Camera::fit(Size::new(100.0, 50.0), Size::new(800.0, 600.0));
        assert_eq!(c.scale, FIT_MAX);
        assert!((c.offset.x - (800.0 - 115.0) / 2.0).abs() < 0.01);
        let tall = Camera::fit(Size::new(400.0, 40_000.0), Size::new(400.0, 300.0));
        assert_eq!(tall.scale, ZOOM_MIN);
        assert_eq!(tall.offset.y, FIT_PAD);
        let z = c.zoom_at(Point::new(10.0, 10.0), 100.0);
        assert_eq!(z.scale, ZOOM_MAX);
        let w = c.to_world(Point::new(10.0, 10.0));
        let w2 = z.to_world(Point::new(10.0, 10.0));
        assert!((w.x - w2.x).abs() < 0.01 && (w.y - w2.y).abs() < 0.01);
    }

    #[test]
    fn timeline_bars_and_bottlenecks() {
        assert_eq!(bar_span(0, 500, 1_000, 10.0, 200.0), (10.0, 100.0));
        assert_eq!(bar_span(900, 900, 1_000, 0.0, 100.0), (90.0, 3.0));
        assert!(is_bottleneck(400, 1_000, false));
        assert!(!is_bottleneck(400, 1_000, true));
        assert!(!is_bottleneck(90, 150, false));
        let tree = FlowTree::build(&turn(), &[], false, false, at(20));
        let order = tree.ordered();
        assert_eq!(order.len(), tree.nodes.len());
        let ids: Vec<&str> = order.iter().map(|&i| tree.nodes[i].id.as_str()).collect();
        assert_eq!(ids, ["p", "a", "b", "s", "s1", "c", "r"]);
    }

    #[test]
    fn find_step_looks_inside_subagents() {
        let t = turn();
        assert_eq!(find_step(&t, "s1").map(|s| s.tool.as_str()), Some("Grep"));
        assert!(find_step(&t, "nope").is_none());
    }

    #[test]
    fn card_border_is_neutral_typed_when_selected_and_danger_when_failed() {
        let t = ThemeTokens::from_resolved(
            orbit_core::ThemeCatalog::builtins_only()
                .find("orbit-obsidian")
                .unwrap(),
        );
        let mut node = FlowNode::new("a".into(), NodeKind::Subagent, 1, Some(0));
        assert_eq!(card_border(&node, false, &t), (t.line2, 1.0));
        assert_eq!(
            card_border(&node, true, &t),
            (kind_color(NodeKind::Subagent, &t), 1.5)
        );
        node.state = SubtaskState::Failed;
        assert_eq!(card_border(&node, true, &t), (t.danger, 1.5));
        assert_eq!(state_color(node.state, &t), t.danger);
    }

    #[test]
    fn orbital_arcs_fade_symmetrically_towards_the_ends() {
        assert!(orbit_fade(0) < orbit_fade(2));
        assert_eq!(orbit_fade(ORBIT_SEGMENTS / 2), 1.0);
        for k in 0..ORBIT_SEGMENTS {
            assert_eq!(orbit_fade(k), orbit_fade(ORBIT_SEGMENTS - 1 - k));
        }
    }

    #[test]
    fn edge_point_starts_and_ends_on_the_ports() {
        let (a, b) = (Point::new(10.0, 20.0), Point::new(110.0, 80.0));
        assert_eq!(edge_point(a, b, 0.0), a);
        assert_eq!(edge_point(a, b, 1.0), b);
        assert_eq!(edge_point(a, b, 0.5), Point::new(60.0, 50.0));
    }

    #[test]
    fn grid_key_changes_with_the_camera_and_theme_only() {
        let t = ThemeTokens::from_resolved(
            orbit_core::ThemeCatalog::builtins_only()
                .find("orbit-obsidian")
                .unwrap(),
        );
        let camera = Camera {
            scale: 1.0,
            offset: Vector::new(5.0, 7.0),
        };
        let key = GridKey::new(camera, &t);
        assert_eq!(key, GridKey::new(camera, &t));
        let moved = Camera {
            offset: Vector::new(6.0, 7.0),
            ..camera
        };
        assert_ne!(key, GridKey::new(moved, &t));
        let mut other = t;
        other.line2 = t.accent;
        assert_ne!(key, GridKey::new(camera, &other));
    }
}
