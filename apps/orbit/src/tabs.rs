use std::collections::HashMap;
use std::path::Path;

use iced::widget::pane_grid;
use orbit_core::{PersistedPaneNode, PersistedSplitAxis, SessionId};
use uuid::Uuid;

pub type TabId = Uuid;
pub type FileId = Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolTabKind {
    Notes,
    Browser,
    Orchestrator,
    Git,
    /// Órbita: o mapa dos agentes de todos os projetos.
    AgentMap,
    /// Resumo de enquanto você estava fora.
    Away,
}

impl ToolTabKind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Notes => "Notas",
            Self::Browser => "Navegador",
            Self::Orchestrator => "Flow",
            Self::Git => "Git",
            Self::AgentMap => "Órbita",
            Self::Away => "Resumo",
        }
    }
}

/// Outcome returned when closing a pane, tab, or exited session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseOutcome {
    /// All terminal sessions that were removed and must have their PTYs terminated.
    pub closed_sessions: Vec<SessionId>,
    /// All file buffers that were closed with the removed tab.
    pub closed_files: Vec<FileId>,
    /// Whether an entire tab was closed as a result of this operation.
    pub closed_tab: bool,
    /// The session that should receive focus next, or `None` if no terminal is focused.
    pub next_focused_session: Option<SessionId>,
}

/// Content hosted inside a workspace tab.
pub enum TabContent {
    Terminal {
        panes: pane_grid::State<SessionId>,
        focused_pane: pane_grid::Pane,
        fallback_title: String,
    },
    File(FileId),
    Tool(ToolTabKind),
}

/// A single tab in the main area, hosting either one or more terminal panes or a text editor file.
pub struct TerminalTab {
    pub id: TabId,
    pub content: TabContent,
    /// Titulo dado pelo usuario (F2). Vence o titulo automatico (shell, OSC, CLI do agente).
    pub custom_title: Option<String>,
}

/// Passo de redimensionamento pelo teclado (Ctrl+Shift+setas, Home e End).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneResize {
    Left,
    Right,
    Up,
    Down,
    /// Painel focado no tamanho minimo (Home).
    Min,
    /// Painel focado no tamanho maximo (End).
    Max,
}

/// Passo de 5% por tecla.
pub const RESIZE_STEP: f32 = 0.05;
/// Limites da divisoria (os mesmos que o estado salvo aceita).
pub const MIN_RATIO: f32 = 0.1;
pub const MAX_RATIO: f32 = 0.9;
/// Tamanho maximo do titulo manual.
pub const MAX_CUSTOM_TITLE_CHARS: usize = 60;

/// Nova proporcao da divisoria (fracao do lado `a`, esquerda ou topo). Setas movem a
/// divisoria 5% na direcao da tecla, alinhando a grade de 5%; Home e End levam o painel
/// focado ao minimo ou maximo.
pub fn next_ratio(current: f32, step: PaneResize, focused_in_a: bool) -> f32 {
    let snapped = |delta: f32| ((current + delta) * 20.0).round() / 20.0;
    let ratio = match step {
        PaneResize::Left | PaneResize::Up => snapped(-RESIZE_STEP),
        PaneResize::Right | PaneResize::Down => snapped(RESIZE_STEP),
        PaneResize::Min if focused_in_a => MIN_RATIO,
        PaneResize::Min => MAX_RATIO,
        PaneResize::Max if focused_in_a => MAX_RATIO,
        PaneResize::Max => MIN_RATIO,
    };
    ratio.clamp(MIN_RATIO, MAX_RATIO)
}

/// Eixo da divisoria que a tecla move: setas laterais mexem em divisorias verticais (paineis
/// lado a lado), setas verticais em horizontais; Home e End na divisoria mais proxima.
fn resize_axis(step: PaneResize) -> Option<pane_grid::Axis> {
    match step {
        PaneResize::Left | PaneResize::Right => Some(pane_grid::Axis::Vertical),
        PaneResize::Up | PaneResize::Down => Some(pane_grid::Axis::Horizontal),
        PaneResize::Min | PaneResize::Max => None,
    }
}

/// Divisoria mais proxima acima de `pane` (com o eixo pedido): (id, proporcao, painel no
/// lado `a`).
fn nearest_split(
    node: &pane_grid::Node,
    pane: pane_grid::Pane,
    axis: Option<pane_grid::Axis>,
) -> Option<(pane_grid::Split, f32, bool)> {
    fn contains(node: &pane_grid::Node, pane: pane_grid::Pane) -> bool {
        match node {
            pane_grid::Node::Pane(p) => *p == pane,
            pane_grid::Node::Split { a, b, .. } => contains(a, pane) || contains(b, pane),
        }
    }
    let pane_grid::Node::Split {
        id,
        axis: split_axis,
        ratio,
        a,
        b,
    } = node
    else {
        return None;
    };
    let in_a = contains(a, pane);
    if !in_a && !contains(b, pane) {
        return None;
    }
    let child = if in_a { a } else { b };
    nearest_split(child, pane, axis).or_else(|| {
        axis.is_none_or(|wanted| wanted == *split_axis)
            .then_some((*id, *ratio, in_a))
    })
}

/// Titulo manual limpo: uma linha, espacos colapsados, ate 60 caracteres; vazio volta ao
/// automatico (`None`).
pub fn normalize_custom_title(raw: &str) -> Option<String> {
    let joined = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.is_empty() {
        return None;
    }
    Some(joined.chars().take(MAX_CUSTOM_TITLE_CHARS).collect())
}

/// Titulo exibido: o manual, se houver; senao o automatico.
pub fn resolve_tab_label(custom: Option<&str>, automatic: impl FnOnce() -> String) -> String {
    match custom {
        Some(title) if !title.trim().is_empty() => title.to_string(),
        _ => automatic(),
    }
}

impl TerminalTab {
    pub fn new(session_id: SessionId, fallback_title: impl Into<String>) -> Self {
        let (panes, initial_pane) = pane_grid::State::new(session_id);
        Self {
            id: Uuid::new_v4(),
            content: TabContent::Terminal {
                panes,
                focused_pane: initial_pane,
                fallback_title: fallback_title.into(),
            },
            custom_title: None,
        }
    }

    pub fn new_file(file_id: FileId) -> Self {
        Self {
            id: Uuid::new_v4(),
            content: TabContent::File(file_id),
            custom_title: None,
        }
    }

    pub fn new_tool(kind: ToolTabKind) -> Self {
        Self {
            id: Uuid::new_v4(),
            content: TabContent::Tool(kind),
            custom_title: None,
        }
    }

    #[allow(dead_code)]
    pub fn is_terminal(&self) -> bool {
        matches!(self.content, TabContent::Terminal { .. })
    }

    #[allow(dead_code)]
    pub fn is_file(&self) -> bool {
        matches!(self.content, TabContent::File(_))
    }

    pub fn file_id(&self) -> Option<FileId> {
        match self.content {
            TabContent::File(id) => Some(id),
            TabContent::Terminal { .. } | TabContent::Tool(_) => None,
        }
    }

    pub fn tool_kind(&self) -> Option<ToolTabKind> {
        match self.content {
            TabContent::Tool(kind) => Some(kind),
            TabContent::Terminal { .. } | TabContent::File(_) => None,
        }
    }

    pub fn terminal_parts(&self) -> Option<(&pane_grid::State<SessionId>, pane_grid::Pane, &str)> {
        match &self.content {
            TabContent::Terminal {
                panes,
                focused_pane,
                fallback_title,
            } => Some((panes, *focused_pane, fallback_title.as_str())),
            TabContent::File(_) | TabContent::Tool(_) => None,
        }
    }

    pub fn fallback_title(&self) -> &str {
        match &self.content {
            TabContent::Terminal { fallback_title, .. } => fallback_title.as_str(),
            TabContent::File(_) => "Arquivo",
            TabContent::Tool(kind) => kind.title(),
        }
    }

    pub fn focused_session(&self) -> Option<SessionId> {
        match &self.content {
            TabContent::Terminal {
                panes,
                focused_pane,
                ..
            } => panes.get(*focused_pane).copied(),
            TabContent::File(_) | TabContent::Tool(_) => None,
        }
    }

    /// Foca um painel desta aba (usado pelas janelas destacadas, que nao sao a aba ativa).
    pub fn focus_pane(&mut self, pane: pane_grid::Pane) -> Option<SessionId> {
        let TabContent::Terminal {
            panes,
            focused_pane,
            ..
        } = &mut self.content
        else {
            return None;
        };
        let session_id = panes.get(pane).copied()?;
        *focused_pane = pane;
        Some(session_id)
    }

    /// Move pelo teclado a divisoria mais proxima do painel focado. Devolve `false` sem
    /// divisoria no eixo da tecla (aba com um painel so, por exemplo).
    pub fn resize_focused(&mut self, step: PaneResize) -> bool {
        let TabContent::Terminal {
            panes,
            focused_pane,
            ..
        } = &mut self.content
        else {
            return false;
        };
        let Some((split, ratio, in_a)) =
            nearest_split(panes.layout(), *focused_pane, resize_axis(step))
        else {
            return false;
        };
        let next = next_ratio(ratio, step, in_a);
        if (next - ratio).abs() < f32::EPSILON {
            return false;
        }
        panes.resize(split, next);
        true
    }

    /// Define o titulo manual (vazio volta ao automatico).
    pub fn set_custom_title(&mut self, raw: &str) {
        self.custom_title = normalize_custom_title(raw);
    }

    pub fn resize_pane(&mut self, event: pane_grid::ResizeEvent) {
        if let TabContent::Terminal { panes, .. } = &mut self.content {
            panes.resize(event.split, event.ratio);
        }
    }

    pub fn pane_count(&self) -> usize {
        match &self.content {
            TabContent::Terminal { panes, .. } => panes.len(),
            TabContent::File(_) | TabContent::Tool(_) => 0,
        }
    }

    pub fn contains_session(&self, session_id: SessionId) -> Option<pane_grid::Pane> {
        match &self.content {
            TabContent::Terminal { panes, .. } => panes
                .iter()
                .find_map(|(&pane, &sid)| (sid == session_id).then_some(pane)),
            TabContent::File(_) | TabContent::Tool(_) => None,
        }
    }

    pub fn session_ids(&self) -> Vec<SessionId> {
        match &self.content {
            TabContent::Terminal { panes, .. } => panes.iter().map(|(_, &sid)| sid).collect(),
            TabContent::File(_) | TabContent::Tool(_) => Vec::new(),
        }
    }

    /// Export this tab's sessions in deterministic layout order along with its split tree
    /// and the index of the focused session. Returns `None` for file tabs.
    pub fn export_layout(&self) -> Option<(Vec<SessionId>, usize, PersistedPaneNode)> {
        let TabContent::Terminal {
            panes,
            focused_pane,
            ..
        } = &self.content
        else {
            return None;
        };
        let mut sessions = Vec::new();
        let mut index_by_pane = HashMap::new();
        let tree = export_pane_node(panes.layout(), panes, &mut sessions, &mut index_by_pane);
        let active_idx = index_by_pane.get(focused_pane).copied().unwrap_or(0);
        Some((sessions, active_idx, tree))
    }

    /// Reconstruct a terminal tab from a persisted list of session IDs, optional split layout tree,
    /// and focused session index. Falls back to sequential vertical splits if the tree is
    /// absent or does not match `session_ids`.
    pub fn from_persisted(
        session_ids: &[SessionId],
        layout: Option<&PersistedPaneNode>,
        active_session_index: usize,
        fallback_title: impl Into<String>,
    ) -> Option<Self> {
        let first = *session_ids.first()?;
        let fallback_title = fallback_title.into();

        if let Some(node) = layout {
            let mut used = vec![false; session_ids.len()];
            if let Some(config) = build_pane_config(node, session_ids, &mut used) {
                if used.iter().all(|&seen| seen) {
                    let panes = pane_grid::State::with_configuration(config);
                    let target_sid = session_ids
                        .get(active_session_index)
                        .copied()
                        .unwrap_or(first);
                    let focused_pane = panes
                        .iter()
                        .find_map(|(&pane, &sid)| (sid == target_sid).then_some(pane))
                        .or_else(|| panes.iter().next().map(|(&pane, _)| pane))?;
                    return Some(Self {
                        id: Uuid::new_v4(),
                        content: TabContent::Terminal {
                            panes,
                            focused_pane,
                            fallback_title,
                        },
                        custom_title: None,
                    });
                }
            }
        }

        let mut tab = Self::new(first, fallback_title);
        if let TabContent::Terminal {
            panes,
            focused_pane,
            ..
        } = &mut tab.content
        {
            for &sid in &session_ids[1..] {
                if let Some((new_pane, _)) =
                    panes.split(pane_grid::Axis::Vertical, *focused_pane, sid)
                {
                    *focused_pane = new_pane;
                }
            }
            if let Some(&target_sid) = session_ids.get(active_session_index) {
                if let Some(pane) = panes
                    .iter()
                    .find_map(|(&p, &sid)| (sid == target_sid).then_some(p))
                {
                    *focused_pane = pane;
                }
            }
        }
        Some(tab)
    }
}

fn export_pane_node(
    node: &pane_grid::Node,
    state: &pane_grid::State<SessionId>,
    sessions: &mut Vec<SessionId>,
    index_by_pane: &mut HashMap<pane_grid::Pane, usize>,
) -> PersistedPaneNode {
    match node {
        pane_grid::Node::Pane(pane) => {
            let idx = *index_by_pane.entry(*pane).or_insert_with(|| {
                let next_idx = sessions.len();
                if let Some(&sid) = state.get(*pane) {
                    sessions.push(sid);
                }
                next_idx
            });
            PersistedPaneNode::Pane { session_index: idx }
        }
        pane_grid::Node::Split {
            axis, ratio, a, b, ..
        } => {
            let persisted_axis = match axis {
                pane_grid::Axis::Vertical => PersistedSplitAxis::Vertical,
                pane_grid::Axis::Horizontal => PersistedSplitAxis::Horizontal,
            };
            let ratio_milli = (ratio.clamp(0.1, 0.9) * 1000.0).round() as u16;
            PersistedPaneNode::Split {
                axis: persisted_axis,
                ratio_milli,
                a: Box::new(export_pane_node(a, state, sessions, index_by_pane)),
                b: Box::new(export_pane_node(b, state, sessions, index_by_pane)),
            }
        }
    }
}

fn build_pane_config(
    node: &PersistedPaneNode,
    session_ids: &[SessionId],
    used: &mut [bool],
) -> Option<pane_grid::Configuration<SessionId>> {
    match node {
        PersistedPaneNode::Pane { session_index } => {
            let &sid = session_ids.get(*session_index)?;
            if used[*session_index] {
                return None;
            }
            used[*session_index] = true;
            Some(pane_grid::Configuration::Pane(sid))
        }
        PersistedPaneNode::Split {
            axis,
            ratio_milli,
            a,
            b,
        } => {
            let iced_axis = match axis {
                PersistedSplitAxis::Vertical => pane_grid::Axis::Vertical,
                PersistedSplitAxis::Horizontal => pane_grid::Axis::Horizontal,
            };
            let ratio = f32::from((*ratio_milli).clamp(100, 900)) / 1000.0;
            let cfg_a = build_pane_config(a, session_ids, used)?;
            let cfg_b = build_pane_config(b, session_ids, used)?;
            Some(pane_grid::Configuration::Split {
                axis: iced_axis,
                ratio,
                a: Box::new(cfg_a),
                b: Box::new(cfg_b),
            })
        }
    }
}

/// Lado da aba de destino onde a aba arrastada vai cair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropSide {
    Before,
    After,
}

/// Manages the ordered list of tabs and split panes within a workspace.
#[derive(Default)]
pub struct TabManager {
    tabs: Vec<TerminalTab>,
    active_index: Option<usize>,
}

impl TabManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_initial_tab(
        session_id: SessionId,
        fallback_title: impl Into<String>,
    ) -> (Self, TabId) {
        let mut mgr = Self::new();
        let tab_id = mgr.open_tab(session_id, fallback_title);
        (mgr, tab_id)
    }

    pub fn tabs(&self) -> &[TerminalTab] {
        &self.tabs
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn active_index(&self) -> Option<usize> {
        self.active_index
    }

    pub fn active_tab(&self) -> Option<&TerminalTab> {
        self.active_index.and_then(|idx| self.tabs.get(idx))
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut TerminalTab> {
        self.active_index.and_then(|idx| self.tabs.get_mut(idx))
    }

    pub fn active_session(&self) -> Option<SessionId> {
        self.active_tab().and_then(TerminalTab::focused_session)
    }

    #[allow(dead_code)]
    pub fn active_file(&self) -> Option<FileId> {
        self.active_tab().and_then(TerminalTab::file_id)
    }

    #[allow(dead_code)]
    pub fn tab_by_id(&self, tab_id: TabId) -> Option<&TerminalTab> {
        self.tabs.iter().find(|t| t.id == tab_id)
    }

    pub fn tab_mut_by_id(&mut self, tab_id: TabId) -> Option<&mut TerminalTab> {
        self.tabs.iter_mut().find(|t| t.id == tab_id)
    }

    #[allow(dead_code)]
    pub fn file_ids(&self) -> Vec<FileId> {
        self.tabs.iter().filter_map(TerminalTab::file_id).collect()
    }

    pub fn open_tab(&mut self, session_id: SessionId, fallback_title: impl Into<String>) -> TabId {
        let tab = TerminalTab::new(session_id, fallback_title);
        let id = tab.id;
        self.tabs.push(tab);
        self.active_index = Some(self.tabs.len() - 1);
        id
    }

    #[allow(dead_code)]
    pub fn open_file_tab(&mut self, file_id: FileId) -> TabId {
        let tab = TerminalTab::new_file(file_id);
        let id = tab.id;
        self.tabs.push(tab);
        self.active_index = Some(self.tabs.len() - 1);
        id
    }

    pub fn open_tool_tab(&mut self, kind: ToolTabKind) -> TabId {
        if let Some(idx) = self
            .tabs
            .iter()
            .position(|tab| tab.tool_kind() == Some(kind))
        {
            self.active_index = Some(idx);
            return self.tabs[idx].id;
        }

        let tab = TerminalTab::new_tool(kind);
        let id = tab.id;
        self.tabs.push(tab);
        self.active_index = Some(self.tabs.len() - 1);
        id
    }

    #[allow(dead_code)]
    pub fn push_restored_file_tab(&mut self, file_id: FileId) -> TabId {
        let tab = TerminalTab::new_file(file_id);
        let id = tab.id;
        self.tabs.push(tab);
        if self.active_index.is_none() {
            self.active_index = Some(0);
        }
        id
    }

    #[allow(dead_code)]
    pub fn focus_file(&mut self, file_id: FileId) -> bool {
        if let Some(idx) = self.tabs.iter().position(|t| t.file_id() == Some(file_id)) {
            self.active_index = Some(idx);
            true
        } else {
            false
        }
    }

    pub fn push_restored_tab(&mut self, tab: TerminalTab) -> TabId {
        let id = tab.id;
        self.tabs.push(tab);
        if self.active_index.is_none() {
            self.active_index = Some(0);
        }
        id
    }

    /// Põe uma aba reaberta de volta na posição que tinha (ou no fim) e a seleciona.
    pub fn insert_reopened_tab(&mut self, index: usize, tab: TerminalTab) -> TabId {
        let id = tab.id;
        let index = index.min(self.tabs.len());
        self.tabs.insert(index, tab);
        self.active_index = Some(index);
        id
    }

    pub fn select_tab(&mut self, tab_id: TabId) -> Option<SessionId> {
        let idx = self.tabs.iter().position(|t| t.id == tab_id)?;
        self.active_index = Some(idx);
        self.active_session()
    }

    pub fn select_tab_index(&mut self, index: usize) -> Option<SessionId> {
        if index >= self.tabs.len() {
            return None;
        }
        self.active_index = Some(index);
        self.active_session()
    }

    pub fn next_tab(&mut self) -> Option<SessionId> {
        let len = self.tabs.len();
        if len == 0 {
            return None;
        }
        let next = match self.active_index {
            Some(idx) => (idx + 1) % len,
            None => 0,
        };
        self.active_index = Some(next);
        self.active_session()
    }

    pub fn prev_tab(&mut self) -> Option<SessionId> {
        let len = self.tabs.len();
        if len == 0 {
            return None;
        }
        let prev = match self.active_index {
            Some(idx) => (idx + len - 1) % len,
            None => len - 1,
        };
        self.active_index = Some(prev);
        self.active_session()
    }

    /// Split the focused pane of the active terminal tab along `axis` and focus the new pane.
    /// Returns `None` if there is no active tab or if the active tab is a file tab.
    pub fn split_focused(
        &mut self,
        axis: pane_grid::Axis,
        new_session_id: SessionId,
    ) -> Option<pane_grid::Pane> {
        let tab = self.active_tab_mut()?;
        let TabContent::Terminal {
            panes,
            focused_pane,
            ..
        } = &mut tab.content
        else {
            return None;
        };
        let (new_pane, _) = panes.split(axis, *focused_pane, new_session_id)?;
        *focused_pane = new_pane;
        Some(new_pane)
    }

    /// Direção da próxima divisão: o contrário da que criou o painel focado, para alternar
    /// entre lado a lado e empilhado. Um painel só começa lado a lado.
    pub fn next_split_axis(&self) -> pane_grid::Axis {
        fn parent_axis(node: &pane_grid::Node, pane: pane_grid::Pane) -> Option<pane_grid::Axis> {
            let pane_grid::Node::Split { axis, a, b, .. } = node else {
                return None;
            };
            let is_it = |n: &pane_grid::Node| matches!(n, pane_grid::Node::Pane(p) if *p == pane);
            if is_it(a) || is_it(b) {
                return Some(*axis);
            }
            parent_axis(a, pane).or_else(|| parent_axis(b, pane))
        }
        let parent = match self.active_tab().map(|tab| &tab.content) {
            Some(TabContent::Terminal {
                panes,
                focused_pane,
                ..
            }) => parent_axis(panes.layout(), *focused_pane),
            _ => None,
        };
        match parent {
            Some(pane_grid::Axis::Vertical) => pane_grid::Axis::Horizontal,
            _ => pane_grid::Axis::Vertical,
        }
    }

    /// Põe `new_session` ao lado do painel de `beside`, na aba em que ele estiver, e
    /// seleciona essa aba. `false` se `beside` não está em nenhuma.
    pub fn split_session(
        &mut self,
        beside: SessionId,
        axis: pane_grid::Axis,
        new_session: SessionId,
    ) -> bool {
        self.focus_session(beside) && self.split_focused(axis, new_session).is_some()
    }

    /// Leva a aba para a posição `index` (a última, se passar do fim); a selecionada continua
    /// a mesma.
    pub fn move_tab(&mut self, tab_id: TabId, index: usize) -> bool {
        let Some(from) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return false;
        };
        let selected = self.active_tab().map(|t| t.id);
        let tab = self.tabs.remove(from);
        self.tabs.insert(index.min(self.tabs.len()), tab);
        self.active_index = selected.and_then(|id| self.tabs.iter().position(|t| t.id == id));
        true
    }

    /// Lado de `target` onde `source` cai ao ser solta sobre ela; `None` se não há o que mover.
    pub fn drop_side(&self, source: TabId, target: TabId) -> Option<DropSide> {
        let from = self.tabs.iter().position(|t| t.id == source)?;
        let to = self.tabs.iter().position(|t| t.id == target)?;
        match from.cmp(&to) {
            std::cmp::Ordering::Less => Some(DropSide::After),
            std::cmp::Ordering::Greater => Some(DropSide::Before),
            std::cmp::Ordering::Equal => None,
        }
    }

    /// Solta `source` sobre `target`: ela passa a ocupar a posição dessa aba.
    pub fn drop_tab(&mut self, source: TabId, target: TabId) -> bool {
        if self.drop_side(source, target).is_none() {
            return false;
        }
        let Some(to) = self.tabs.iter().position(|t| t.id == target) else {
            return false;
        };
        self.move_tab(source, to)
    }

    pub fn focus_pane(&mut self, pane: pane_grid::Pane) -> Option<SessionId> {
        self.active_tab_mut()?.focus_pane(pane)
    }

    /// Cycle focus to the next pane within the active terminal tab.
    pub fn focus_next_pane(&mut self) -> Option<SessionId> {
        let tab = self.active_tab_mut()?;
        let TabContent::Terminal {
            panes: grid,
            focused_pane,
            ..
        } = &mut tab.content
        else {
            return None;
        };
        let mut panes: Vec<(pane_grid::Pane, SessionId)> =
            grid.iter().map(|(&p, &s)| (p, s)).collect();
        if panes.len() <= 1 {
            return grid.get(*focused_pane).copied();
        }
        // Sort by pane's layout order via pane_regions so cycling feels spatial (left-to-right, top-to-bottom).
        let regions = grid
            .layout()
            .pane_regions(0.0, iced::Size::new(1000.0, 1000.0));
        panes.sort_by(|(a, _), (b, _)| {
            let ra = regions.get(a);
            let rb = regions.get(b);
            match (ra, rb) {
                (Some(ra), Some(rb)) => ra.y.total_cmp(&rb.y).then_with(|| ra.x.total_cmp(&rb.x)),
                _ => std::cmp::Ordering::Equal,
            }
        });

        let pos = panes
            .iter()
            .position(|(p, _)| *p == *focused_pane)
            .unwrap_or(0);
        let (next_pane, next_session) = panes[(pos + 1) % panes.len()];
        *focused_pane = next_pane;
        Some(next_session)
    }

    /// Locate a session across all tabs and focus both its tab and its pane.
    pub fn focus_session(&mut self, session_id: SessionId) -> bool {
        for (idx, tab) in self.tabs.iter_mut().enumerate() {
            if let Some(pane) = tab.contains_session(session_id) {
                if let TabContent::Terminal { focused_pane, .. } = &mut tab.content {
                    *focused_pane = pane;
                }
                self.active_index = Some(idx);
                return true;
            }
        }
        false
    }

    pub fn resize_pane(&mut self, event: pane_grid::ResizeEvent) {
        if let Some(tab) = self.active_tab_mut() {
            tab.resize_pane(event);
        }
    }

    /// Close the currently focused pane in the active terminal tab, or close the active file tab.
    /// If it is the last pane in a terminal tab, closes the tab itself.
    pub fn close_focused_pane(&mut self) -> Option<CloseOutcome> {
        let active_idx = self.active_index?;
        match &self.tabs.get(active_idx)?.content {
            TabContent::Terminal { focused_pane, .. } => {
                let pane = *focused_pane;
                self.close_pane_in_tab_index(active_idx, pane)
            }
            TabContent::File(_) => {
                let id = self.tabs.get(active_idx)?.id;
                self.close_tab(id)
            }
            TabContent::Tool(_) => {
                let id = self.tabs.get(active_idx)?.id;
                self.close_tab(id)
            }
        }
    }

    /// Close a specific pane in the active terminal tab.
    pub fn close_pane_in_active_tab(&mut self, pane: pane_grid::Pane) -> Option<CloseOutcome> {
        let active_idx = self.active_index?;
        self.close_pane_in_tab_index(active_idx, pane)
    }

    /// Close an entire tab (returning all removed sessions and/or file IDs for cleanup).
    pub fn close_tab(&mut self, tab_id: TabId) -> Option<CloseOutcome> {
        let idx = self.tabs.iter().position(|t| t.id == tab_id)?;
        let removed = self.tabs.remove(idx);
        let closed_sessions = removed.session_ids();
        let closed_files = removed.file_id().into_iter().collect();
        self.adjust_active_after_tab_removal(idx);

        Some(CloseOutcome {
            closed_sessions,
            closed_files,
            closed_tab: true,
            next_focused_session: self.active_session(),
        })
    }

    /// Close the pane hosting `session_id` anywhere in this workspace (e.g., on shell exit).
    /// Preserves the user's current active tab when a background tab's pane exits.
    pub fn close_session(&mut self, session_id: SessionId) -> Option<CloseOutcome> {
        let (tab_idx, pane) = self
            .tabs
            .iter()
            .enumerate()
            .find_map(|(idx, tab)| tab.contains_session(session_id).map(|pane| (idx, pane)))?;
        self.close_pane_in_tab_index(tab_idx, pane)
    }

    fn close_pane_in_tab_index(
        &mut self,
        tab_idx: usize,
        pane: pane_grid::Pane,
    ) -> Option<CloseOutcome> {
        let pane_count = self.tabs.get(tab_idx)?.pane_count();
        if pane_count <= 1 {
            let removed = self.tabs.remove(tab_idx);
            let closed_sessions = removed.session_ids();
            let closed_files = removed.file_id().into_iter().collect();
            self.adjust_active_after_tab_removal(tab_idx);
            return Some(CloseOutcome {
                closed_sessions,
                closed_files,
                closed_tab: true,
                next_focused_session: self.active_session(),
            });
        }

        let tab = self.tabs.get_mut(tab_idx)?;
        let TabContent::Terminal {
            panes,
            focused_pane,
            ..
        } = &mut tab.content
        else {
            return None;
        };
        let (closed_session, sibling) = panes.close(pane)?;
        if *focused_pane == pane {
            *focused_pane = sibling;
        }

        Some(CloseOutcome {
            closed_sessions: vec![closed_session],
            closed_files: Vec::new(),
            closed_tab: false,
            next_focused_session: self.active_session(),
        })
    }

    /// Junta `sessions`, na ordem dada, numa aba nova em grade e a deixa ativa. Cada sessao sai
    /// do painel onde estava (abas que ficam vazias somem), mas continua viva. Sessoes que nao
    /// estao em nenhuma aba deste workspace ficam de fora. Precisa de pelo menos duas.
    pub fn gather_into_grid(
        &mut self,
        sessions: &[SessionId],
        fallback_title: impl Into<String>,
    ) -> Option<TabId> {
        let present: Vec<SessionId> = sessions
            .iter()
            .copied()
            .filter(|sid| self.tabs.iter().any(|t| t.contains_session(*sid).is_some()))
            .collect();
        if present.len() < 2 {
            return None;
        }
        for &sid in &present {
            // So desencaixa o painel; quem chama nao encerra as sessoes.
            let _ = self.close_session(sid);
        }
        let panes = pane_grid::State::with_configuration(grid_config(&present));
        let focused_pane = panes
            .iter()
            .find_map(|(&pane, &sid)| (sid == present[0]).then_some(pane))?;
        let tab = TerminalTab {
            id: Uuid::new_v4(),
            content: TabContent::Terminal {
                panes,
                focused_pane,
                fallback_title: fallback_title.into(),
            },
            custom_title: None,
        };
        let id = tab.id;
        self.tabs.push(tab);
        self.active_index = Some(self.tabs.len() - 1);
        Some(id)
    }

    /// Separa os paineis da aba ativa em abas proprias, no lugar dela e na ordem do layout.
    /// Devolve quantas abas ficaram (0 se a aba ativa nao tem mais de um painel).
    pub fn split_active_into_tabs(&mut self, title: impl Fn(SessionId) -> String) -> usize {
        let Some(idx) = self.active_index else {
            return 0;
        };
        let Some((sessions, focused)) = self.tabs.get(idx).and_then(|tab| {
            let (sessions, active, _) = tab.export_layout()?;
            Some((sessions.clone(), sessions.get(active).copied()))
        }) else {
            return 0;
        };
        if sessions.len() < 2 {
            return 0;
        }
        self.tabs.remove(idx);
        for (offset, &sid) in sessions.iter().enumerate() {
            self.tabs
                .insert(idx + offset, TerminalTab::new(sid, title(sid)));
        }
        let focus_offset = focused
            .and_then(|f| sessions.iter().position(|&s| s == f))
            .unwrap_or(0);
        self.active_index = Some(idx + focus_offset);
        sessions.len()
    }

    fn adjust_active_after_tab_removal(&mut self, removed_idx: usize) {
        if self.tabs.is_empty() {
            self.active_index = None;
            return;
        }

        let next = match self.active_index {
            Some(active) if active > removed_idx => active - 1,
            Some(active) if active == removed_idx => removed_idx.min(self.tabs.len() - 1),
            Some(active) => active.min(self.tabs.len() - 1),
            None => 0,
        };
        self.active_index = Some(next);
    }
}

/// Grade equilibrada: `ceil(sqrt(n))` colunas, linhas de cima para baixo; a ultima linha
/// pode ter menos paineis, que ocupam a largura toda.
fn grid_config(sessions: &[SessionId]) -> pane_grid::Configuration<SessionId> {
    let n = sessions.len().max(1);
    let mut cols = 1;
    while cols * cols < n {
        cols += 1;
    }
    let rows: Vec<pane_grid::Configuration<SessionId>> = sessions
        .chunks(cols)
        .map(|row| {
            chain(
                row.iter().map(|&sid| pane_grid::Configuration::Pane(sid)),
                pane_grid::Axis::Vertical,
            )
        })
        .collect();
    chain(rows.into_iter(), pane_grid::Axis::Horizontal)
}

/// Divide `items` em partes iguais ao longo de `axis` (primeiro contra o resto, com razao 1/k).
fn chain(
    items: impl ExactSizeIterator<Item = pane_grid::Configuration<SessionId>>,
    axis: pane_grid::Axis,
) -> pane_grid::Configuration<SessionId> {
    let mut items: Vec<_> = items.collect();
    let mut acc = items.pop().expect("grade com pelo menos um painel");
    let mut k = 1usize;
    while let Some(item) = items.pop() {
        k += 1;
        acc = pane_grid::Configuration::Split {
            axis,
            ratio: 1.0 / k as f32,
            a: Box::new(item),
            b: Box::new(acc),
        };
    }
    acc
}

/// Resolve a clean display title for a tab or pane:
/// 1. Terminal OSC 0/2 title (when set and non-empty),
/// 2. `<shell>: <cwd_folder>` or `<shell>` / `<cwd_folder>`,
/// 3. Fallback title (e.g. `"Shell 1"`).
#[cfg(test)]
pub fn resolve_tab_title(
    osc_title: Option<&str>,
    shell_name: Option<&str>,
    cwd: Option<&Path>,
    fallback: &str,
) -> String {
    join_tab_parts(tab_title_parts(osc_title, shell_name, cwd, fallback))
}

/// As duas partes do título numa linha só: `bash: orbit`, `api: cargo test`.
pub fn join_tab_parts((primary, secondary): (String, Option<String>)) -> String {
    match secondary {
        Some(beside) => truncate_title(&format!("{beside}: {primary}"), 32),
        None => primary,
    }
}

/// Título da aba em duas partes: o nome que a identifica (a pasta, ou o título que o
/// programa definiu) e, à parte, o shell, que a aba mostra mais apagado.
///
/// O título de prompt que o bash de muitas distros define (`caio@fedora:~/dev/orbit`)
/// vira só a pasta, como quando nada define título.
pub fn tab_title_parts(
    osc_title: Option<&str>,
    shell_name: Option<&str>,
    cwd: Option<&Path>,
    fallback: &str,
) -> (String, Option<String>) {
    let shell = shell_name.and_then(short_shell_name);
    if let Some(title) = osc_title
        .map(str::trim)
        .filter(|t| !t.is_empty() && !is_executable_path(t))
    {
        return match prompt_title_folder(title) {
            Some(folder) => (truncate_title(&folder, 32), shell),
            None => (truncate_title(title, 32), None),
        };
    }

    match (shell, cwd.and_then(folder_basename)) {
        (Some(s), Some(dir)) => (truncate_title(&dir, 32), Some(s)),
        (Some(s), None) => (truncate_title(&s, 32), None),
        (None, Some(dir)) => (truncate_title(&dir, 32), None),
        (None, None) => (fallback.to_string(), None),
    }
}

/// Comandos que não dizem o que a aba faz: a aba continua com o nome anterior.
const QUIET_COMMANDS: &[&str] = &[
    "alias",
    "cat",
    "cd",
    "chdir",
    "clear",
    "cls",
    "dir",
    "echo",
    "exit",
    "export",
    "false",
    "history",
    "l",
    "la",
    "ll",
    "logout",
    "ls",
    "popd",
    "pushd",
    "pwd",
    "set",
    "source",
    "true",
    "type",
    "unset",
    "which",
    "whoami",
    "z",
    "gci",
    "get-childitem",
    "set-location",
    "where",
    ".",
];

/// Nome de aba tirado de um comando: a primeira linha, sem as variáveis postas antes dele
/// (`TOKEN=... npm run dev` vira `npm run dev`). `None` para comandos que só olham ou andam.
pub fn command_tab_name(command: &str) -> Option<String> {
    let line = command.lines().find(|line| !line.trim().is_empty())?;
    let (line, _) = orbit_core::secrets::mask_secrets(line);
    let mut words = line.split_whitespace().peekable();
    while words.peek().is_some_and(|word| is_assignment(word)) {
        // Um valor entre aspas pode ter espaços, e o resto dele iria para o nome.
        if words.next().is_some_and(|word| word.contains(['"', '\''])) {
            return None;
        }
    }
    let first = *words.peek()?;
    let program = short_shell_name(first)?.to_lowercase();
    if QUIET_COMMANDS.contains(&program.as_str()) || first.starts_with(['$', '#', '(', '{']) {
        return None;
    }
    Some(truncate_title(&words.collect::<Vec<_>>().join(" "), 28))
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// O último comando de `blocks` que dá nome à aba. Os rodados em outra pasta não contam: depois
/// de um `cd`, vale a pasta nova.
pub fn last_command_name(
    blocks: &[orbit_core::CommandBlock],
    cwd: Option<&Path>,
) -> Option<String> {
    let here = cwd.and_then(folder_basename);
    blocks
        .iter()
        .rev()
        .take(50)
        .take_while(|block| {
            let there = block
                .cwd
                .as_deref()
                .map(Path::new)
                .and_then(folder_basename);
            there.is_none() || here.is_none() || there == here
        })
        .find_map(|block| command_tab_name(&block.command))
}

/// [`tab_title_parts`] com o último comando: ele vira o nome da aba, e a pasta fica apagada ao
/// lado quando não é a do projeto. Um título posto por um programa continua valendo.
pub fn shell_tab_parts(
    osc_title: Option<&str>,
    shell_name: Option<&str>,
    cwd: Option<&Path>,
    command: Option<String>,
    project: Option<&Path>,
    fallback: &str,
) -> (String, Option<String>) {
    let title = osc_title
        .map(str::trim)
        .filter(|t| !t.is_empty() && !is_executable_path(t));
    let prompt_folder = title.and_then(prompt_title_folder);
    let named_by_program = title.is_some() && prompt_folder.is_none();
    let Some(command) = command.filter(|_| !named_by_program) else {
        return tab_title_parts(osc_title, shell_name, cwd, fallback);
    };
    let folder = cwd
        .and_then(folder_basename)
        .or(prompt_folder)
        .filter(|folder| project.and_then(folder_basename).as_ref() != Some(folder));
    (command, folder.map(|folder| truncate_title(&folder, 20)))
}

/// Pasta de um título no formato do prompt, `usuario@maquina:caminho`. Devolve `None`
/// para qualquer outro título (`vim Cargo.toml`, `npm run dev`...).
fn prompt_title_folder(title: &str) -> Option<String> {
    let (who, path) = title.split_once(':')?;
    let (user, host) = who.split_once('@')?;
    let plain = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    if !plain(user) || !plain(host) {
        return None;
    }
    let path = path.trim();
    if !(path.starts_with('/') || path.starts_with('~')) {
        return None;
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return Some("/".to_string());
    }
    trimmed
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .map(str::to_string)
}

/// Título que é só o caminho de um executável (`C:\Program Files\PowerShell\7\pwsh.exe`):
/// o ConPTY do Windows usa isso como título inicial. A aba mostra `pwsh: pasta` no lugar.
fn is_executable_path(title: &str) -> bool {
    let unquoted = title.trim_matches('"');
    unquoted.contains(['\\', '/']) && unquoted.to_ascii_lowercase().ends_with(".exe")
}

fn short_shell_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Handle both Unix `/` and Windows `\` path separators cross-platform.
    let base = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let clean = base
        .strip_suffix(".exe")
        .or_else(|| base.strip_suffix(".EXE"))
        .unwrap_or(base);
    if clean.is_empty() {
        None
    } else {
        Some(clean.to_string())
    }
}

fn folder_basename(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

fn truncate_title(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(3)).collect();
        out.push_str("...");
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn reopened_tab_goes_back_to_its_place_and_is_selected() {
        let mut mgr = TabManager::new();
        let a = mgr.open_tab(Uuid::new_v4(), "a");
        let c = mgr.open_tab(Uuid::new_v4(), "c");
        let b = mgr.insert_reopened_tab(1, TerminalTab::new(Uuid::new_v4(), "b"));
        let order: Vec<TabId> = mgr.tabs().iter().map(|t| t.id).collect();
        assert_eq!(order, vec![a, b, c]);
        assert_eq!(mgr.active_index(), Some(1));
        let d = mgr.insert_reopened_tab(99, TerminalTab::new(Uuid::new_v4(), "d"));
        assert_eq!(mgr.tabs().last().map(|t| t.id), Some(d));
    }

    #[test]
    fn keyboard_resize_moves_in_five_percent_steps_within_limits() {
        assert!((next_ratio(0.5, PaneResize::Right, true) - 0.55).abs() < 1e-6);
        assert!((next_ratio(0.5, PaneResize::Left, false) - 0.45).abs() < 1e-6);
        assert!((next_ratio(0.5, PaneResize::Down, true) - 0.55).abs() < 1e-6);
        assert!((next_ratio(0.5, PaneResize::Up, true) - 0.45).abs() < 1e-6);
        // Fora da grade (tres paineis): alinha em 5%.
        assert!((next_ratio(1.0 / 3.0, PaneResize::Right, true) - 0.4).abs() < 1e-6);
        assert!((next_ratio(1.0 / 3.0, PaneResize::Left, true) - 0.3).abs() < 1e-6);
        // Limites.
        assert!((next_ratio(0.12, PaneResize::Left, true) - MIN_RATIO).abs() < 1e-6);
        assert!((next_ratio(0.9, PaneResize::Right, true) - MAX_RATIO).abs() < 1e-6);
        // Home/End pelo lado do painel focado.
        assert!((next_ratio(0.5, PaneResize::Min, true) - MIN_RATIO).abs() < 1e-6);
        assert!((next_ratio(0.5, PaneResize::Min, false) - MAX_RATIO).abs() < 1e-6);
        assert!((next_ratio(0.5, PaneResize::Max, true) - MAX_RATIO).abs() < 1e-6);
        assert!((next_ratio(0.5, PaneResize::Max, false) - MIN_RATIO).abs() < 1e-6);
    }

    fn split_ratios(tab: &TerminalTab) -> Vec<(pane_grid::Axis, f32)> {
        fn walk(node: &pane_grid::Node, out: &mut Vec<(pane_grid::Axis, f32)>) {
            if let pane_grid::Node::Split {
                axis, ratio, a, b, ..
            } = node
            {
                out.push((*axis, *ratio));
                walk(a, out);
                walk(b, out);
            }
        }
        let (panes, _, _) = tab.terminal_parts().unwrap();
        let mut out = Vec::new();
        walk(panes.layout(), &mut out);
        out
    }

    #[test]
    fn keyboard_resize_targets_the_split_on_the_key_axis() {
        let mut tab = TerminalTab::new(Uuid::new_v4(), "t");
        assert!(
            !tab.resize_focused(PaneResize::Right),
            "um painel: nada a fazer"
        );
        let TabContent::Terminal {
            panes,
            focused_pane,
            ..
        } = &mut tab.content
        else {
            unreachable!()
        };
        // Lado a lado e, no painel da direita, um embaixo do outro.
        let (right, _) = panes
            .split(pane_grid::Axis::Vertical, *focused_pane, Uuid::new_v4())
            .unwrap();
        let (bottom, _) = panes
            .split(pane_grid::Axis::Horizontal, right, Uuid::new_v4())
            .unwrap();
        *focused_pane = bottom;
        assert!(tab.resize_focused(PaneResize::Left));
        assert!(tab.resize_focused(PaneResize::Down));
        let ratios = split_ratios(&tab);
        assert_eq!(ratios[0].0, pane_grid::Axis::Vertical);
        assert!((ratios[0].1 - 0.45).abs() < 1e-6);
        assert!((ratios[1].1 - 0.55).abs() < 1e-6);
        // End: o painel focado (lado b) vai ao maximo na divisoria mais proxima.
        assert!(tab.resize_focused(PaneResize::Max));
        assert!((split_ratios(&tab)[1].1 - MIN_RATIO).abs() < 1e-6);
        assert!(!tab.resize_focused(PaneResize::Max), "ja no maximo");
        // O estado salvo guarda a proporcao.
        let (_, _, node) = tab.export_layout().unwrap();
        let PersistedPaneNode::Split { ratio_milli, .. } = node else {
            panic!("esperava divisoria");
        };
        assert_eq!(ratio_milli, 450);
    }

    #[test]
    fn manual_title_wins_and_empty_goes_back_to_automatic() {
        let mut tab = TerminalTab::new(Uuid::new_v4(), "t");
        assert_eq!(
            resolve_tab_label(tab.custom_title.as_deref(), || "claude".into()),
            "claude"
        );
        tab.set_custom_title("  Deploy   prod \n");
        assert_eq!(tab.custom_title.as_deref(), Some("Deploy prod"));
        // O CLI do agente muda o titulo automatico, mas o manual continua.
        assert_eq!(
            resolve_tab_label(tab.custom_title.as_deref(), || "Revisando PR".into()),
            "Deploy prod"
        );
        tab.set_custom_title("   ");
        assert_eq!(tab.custom_title, None);
        assert_eq!(
            resolve_tab_label(None, || "bash: orbit".into()),
            "bash: orbit"
        );
        let long = "x".repeat(100);
        assert_eq!(
            normalize_custom_title(&long).map(|t| t.chars().count()),
            Some(MAX_CUSTOM_TITLE_CHARS)
        );
    }

    #[test]
    fn gathers_sessions_into_a_grid_tab_and_splits_it_back() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let c = Uuid::new_v4();
        let shell = Uuid::new_v4();
        let (mut mgr, _) = TabManager::with_initial_tab(a, "a");
        mgr.open_tab(shell, "shell");
        mgr.open_tab(b, "b");
        // c divide a aba do shell.
        mgr.select_tab_index(1);
        mgr.split_focused(pane_grid::Axis::Vertical, c);
        assert_eq!(mgr.len(), 3);

        let unknown = Uuid::new_v4();
        let grid = mgr
            .gather_into_grid(&[a, b, c, unknown], "Agentes")
            .unwrap();
        // A aba de "a" e a de "b" somem; a do shell fica so com o shell.
        assert_eq!(mgr.len(), 2);
        assert_eq!(mgr.tabs()[0].session_ids(), vec![shell]);
        let tab = mgr.active_tab().unwrap();
        assert_eq!(tab.id, grid);
        assert_eq!(tab.pane_count(), 3);
        assert_eq!(tab.focused_session(), Some(a));
        let (order, _, _) = tab.export_layout().unwrap();
        assert_eq!(order, vec![a, b, c]);

        let count = mgr.split_active_into_tabs(|sid| format!("{sid}"));
        assert_eq!(count, 3);
        assert_eq!(mgr.len(), 4);
        let flat: Vec<_> = mgr.tabs().iter().map(|t| t.session_ids()).collect();
        assert_eq!(flat, vec![vec![shell], vec![a], vec![b], vec![c]]);
        assert_eq!(mgr.active_session(), Some(a));
        assert_eq!(mgr.split_active_into_tabs(|_| String::new()), 0);
    }

    #[test]
    fn splits_beside_a_session_and_moves_tabs_keeping_the_selected_one() {
        let ids: Vec<SessionId> = (0..4).map(|_| SessionId::new_v4()).collect();
        let (mut tabs, first) = TabManager::with_initial_tab(ids[0], "a");
        let second = tabs.open_tab(ids[1], "b");
        let third = tabs.open_tab(ids[2], "c");
        assert!(tabs.split_session(ids[0], pane_grid::Axis::Vertical, ids[3]));
        assert_eq!(tabs.active_tab().unwrap().id, first);
        assert_eq!(tabs.active_tab().unwrap().pane_count(), 2);
        assert!(!tabs.split_session(SessionId::new_v4(), pane_grid::Axis::Vertical, ids[3]));

        tabs.select_tab(second);
        assert!(tabs.move_tab(first, 99));
        let order: Vec<TabId> = tabs.tabs().iter().map(|t| t.id).collect();
        assert_eq!(order, vec![second, third, first]);
        assert_eq!(tabs.active_tab().unwrap().id, second);
        assert!(tabs.move_tab(third, 0));
        assert_eq!(tabs.active_index(), Some(1));
    }

    #[test]
    fn splits_alternate_between_side_by_side_and_stacked() {
        let (mut tabs, _) = TabManager::with_initial_tab(SessionId::new_v4(), "a");
        let mut axes = Vec::new();
        for _ in 0..4 {
            let axis = tabs.next_split_axis();
            axes.push(axis);
            tabs.split_focused(axis, SessionId::new_v4()).unwrap();
        }
        use pane_grid::Axis::{Horizontal as H, Vertical as V};
        assert_eq!(axes, vec![V, H, V, H]);
    }

    #[test]
    fn dropping_a_tab_on_another_takes_its_position() {
        let ids: Vec<SessionId> = (0..3).map(|_| SessionId::new_v4()).collect();
        let (mut tabs, a) = TabManager::with_initial_tab(ids[0], "a");
        let b = tabs.open_tab(ids[1], "b");
        let c = tabs.open_tab(ids[2], "c");
        let order = |tabs: &TabManager| tabs.tabs().iter().map(|t| t.id).collect::<Vec<_>>();

        assert_eq!(tabs.drop_side(a, c), Some(DropSide::After));
        assert!(tabs.drop_tab(a, c));
        assert_eq!(order(&tabs), vec![b, c, a]);
        assert_eq!(tabs.drop_side(a, b), Some(DropSide::Before));
        assert!(tabs.drop_tab(a, b));
        assert_eq!(order(&tabs), vec![a, b, c]);
        assert_eq!(tabs.active_tab().unwrap().id, c);
        assert_eq!(tabs.drop_side(a, a), None);
        assert!(!tabs.drop_tab(a, a));
    }

    #[test]
    fn grid_needs_two_sessions_and_balances_columns() {
        let a = Uuid::new_v4();
        let (mut mgr, _) = TabManager::with_initial_tab(a, "a");
        assert!(mgr.gather_into_grid(&[a], "x").is_none());
        assert_eq!(mgr.len(), 1);

        let ids: Vec<SessionId> = (0..5).map(|_| Uuid::new_v4()).collect();
        let cfg = grid_config(&ids);
        // 5 paineis: 3 colunas, 2 linhas.
        let pane_grid::Configuration::Split {
            axis,
            ratio,
            a: top,
            b: bottom,
        } = cfg
        else {
            panic!("esperava divisao")
        };
        assert_eq!(axis, pane_grid::Axis::Horizontal);
        assert!((ratio - 0.5).abs() < f32::EPSILON);
        let pane_grid::Configuration::Split { axis, ratio, .. } = *top else {
            panic!("esperava linha")
        };
        assert_eq!(axis, pane_grid::Axis::Vertical);
        assert!((ratio - 1.0 / 3.0).abs() < 1e-6);
        assert!(matches!(*bottom, pane_grid::Configuration::Split { .. }));
    }

    #[test]
    fn focuses_pane_of_a_background_tab_by_id() {
        let s1 = Uuid::new_v4();
        let s2 = Uuid::new_v4();
        let s3 = Uuid::new_v4();
        let (mut mgr, t1) = TabManager::with_initial_tab(s1, "Shell 1");
        mgr.split_focused(pane_grid::Axis::Vertical, s2).unwrap();
        mgr.open_tab(s3, "Shell 3");
        assert_eq!(mgr.active_session(), Some(s3));

        let tab = mgr.tab_mut_by_id(t1).unwrap();
        let (panes, focused, _) = tab.terminal_parts().unwrap();
        assert_eq!(panes.get(focused), Some(&s2));
        let first = panes
            .iter()
            .find_map(|(p, s)| (*s == s1).then_some(*p))
            .unwrap();
        assert_eq!(tab.focus_pane(first), Some(s1));
        assert_eq!(tab.focused_session(), Some(s1));
        // A aba ativa do gerenciador nao muda.
        assert_eq!(mgr.active_session(), Some(s3));
    }

    #[test]
    fn opens_navigates_and_selects_tabs_with_wrap_around() {
        let s1 = Uuid::new_v4();
        let s2 = Uuid::new_v4();
        let s3 = Uuid::new_v4();

        let (mut mgr, t1) = TabManager::with_initial_tab(s1, "Shell 1");
        let t2 = mgr.open_tab(s2, "Shell 2");
        let _t3 = mgr.open_tab(s3, "Shell 3");

        assert_eq!(mgr.len(), 3);
        assert_eq!(mgr.active_session(), Some(s3));

        // Wrap forward: tab 3 -> tab 1
        assert_eq!(mgr.next_tab(), Some(s1));
        assert_eq!(mgr.active_tab().unwrap().id, t1);

        // Wrap backward: tab 1 -> tab 3
        assert_eq!(mgr.prev_tab(), Some(s3));

        // Direct index access (Ctrl+1..9)
        assert_eq!(mgr.select_tab_index(1), Some(s2));
        assert_eq!(mgr.active_tab().unwrap().id, t2);
        assert_eq!(mgr.select_tab_index(8), None);
        assert_eq!(mgr.active_session(), Some(s2));
    }

    #[test]
    fn tool_views_are_sibling_tabs_and_each_tool_is_singleton() {
        let session = Uuid::new_v4();
        let (mut mgr, terminal_id) = TabManager::with_initial_tab(session, "Shell");

        let notes_id = mgr.open_tool_tab(ToolTabKind::Notes);
        assert_eq!(
            mgr.active_tab().unwrap().tool_kind(),
            Some(ToolTabKind::Notes)
        );
        assert_eq!(mgr.open_tool_tab(ToolTabKind::Notes), notes_id);
        assert_eq!(
            mgr.open_tool_tab(ToolTabKind::Browser),
            mgr.active_tab().unwrap().id
        );
        assert_eq!(mgr.len(), 3);

        mgr.select_tab(terminal_id);
        assert_eq!(mgr.active_session(), Some(session));
        mgr.select_tab(notes_id);
        let closed = mgr.close_focused_pane().expect("close tool tab");
        assert!(closed.closed_sessions.is_empty());
        assert!(closed.closed_files.is_empty());
        assert!(closed.closed_tab);
        assert_eq!(mgr.len(), 2);
    }

    #[test]
    fn splits_focuses_and_closes_panes_before_closing_tab() {
        let s1 = Uuid::new_v4();
        let s2 = Uuid::new_v4();
        let s3 = Uuid::new_v4();

        let (mut mgr, _) = TabManager::with_initial_tab(s1, "Shell 1");
        let p2 = mgr
            .split_focused(pane_grid::Axis::Vertical, s2)
            .expect("vertical split");
        assert_eq!(mgr.active_tab().unwrap().pane_count(), 2);
        assert_eq!(mgr.active_session(), Some(s2));

        let _p3 = mgr
            .split_focused(pane_grid::Axis::Horizontal, s3)
            .expect("horizontal split");
        assert_eq!(mgr.active_tab().unwrap().pane_count(), 3);
        assert_eq!(mgr.active_session(), Some(s3));

        // Focus explicit pane
        assert_eq!(mgr.focus_pane(p2), Some(s2));
        assert_eq!(mgr.active_session(), Some(s2));

        // Close focused pane (s2) -> tab remains open with 2 panes
        let out1 = mgr.close_focused_pane().expect("close pane s2");
        assert_eq!(out1.closed_sessions, vec![s2]);
        assert!(!out1.closed_tab);
        assert_eq!(mgr.active_tab().unwrap().pane_count(), 2);

        // Close another pane -> 1 pane left
        let out2 = mgr.close_focused_pane().expect("close second pane");
        assert!(!out2.closed_tab);
        assert_eq!(mgr.active_tab().unwrap().pane_count(), 1);

        // Closing the final pane closes the tab itself -> empty state
        let out3 = mgr.close_focused_pane().expect("close last pane");
        assert!(out3.closed_tab);
        assert_eq!(out3.next_focused_session, None);
        assert!(mgr.is_empty());
    }

    #[test]
    fn closing_tab_returns_all_split_sessions_for_cleanup() {
        let s1 = Uuid::new_v4();
        let s2 = Uuid::new_v4();
        let s3 = Uuid::new_v4();

        let (mut mgr, t1) = TabManager::with_initial_tab(s1, "Shell 1");
        mgr.split_focused(pane_grid::Axis::Vertical, s2);
        let t2 = mgr.open_tab(s3, "Shell 2");

        let outcome = mgr.close_tab(t1).expect("close tab 1");
        assert!(outcome.closed_tab);
        assert_eq!(outcome.closed_sessions.len(), 2);
        assert!(outcome.closed_sessions.contains(&s1));
        assert!(outcome.closed_sessions.contains(&s2));
        assert_eq!(mgr.len(), 1);
        assert_eq!(mgr.active_tab().unwrap().id, t2);
        assert_eq!(outcome.next_focused_session, Some(s3));
    }

    #[test]
    fn closing_exited_background_session_keeps_active_tab_focused() {
        let s1 = Uuid::new_v4();
        let s2 = Uuid::new_v4();

        let (mut mgr, _t1) = TabManager::with_initial_tab(s1, "Shell 1");
        let t2 = mgr.open_tab(s2, "Shell 2");
        assert_eq!(mgr.active_tab().unwrap().id, t2);

        // Background tab 1's shell exits
        let outcome = mgr.close_session(s1).expect("close exited background");
        assert!(outcome.closed_tab);
        assert_eq!(outcome.closed_sessions, vec![s1]);
        assert_eq!(mgr.len(), 1);
        assert_eq!(mgr.active_tab().unwrap().id, t2);
        assert_eq!(mgr.active_session(), Some(s2));
    }

    #[test]
    fn focuses_session_across_tabs_and_cycles_split_panes() {
        let s1 = Uuid::new_v4();
        let s2 = Uuid::new_v4();
        let s3 = Uuid::new_v4();

        let (mut mgr, _t1) = TabManager::with_initial_tab(s1, "Shell 1");
        mgr.split_focused(pane_grid::Axis::Vertical, s2);
        mgr.open_tab(s3, "Shell 2");
        assert_eq!(mgr.active_session(), Some(s3));

        // Clicking s1 in sidebar focuses tab 1 and pane s1
        assert!(mgr.focus_session(s1));
        assert_eq!(mgr.active_session(), Some(s1));

        // Cycling panes moves from s1 -> s2 -> s1
        assert_eq!(mgr.focus_next_pane(), Some(s2));
        assert_eq!(mgr.focus_next_pane(), Some(s1));

        // Unknown session returns false
        assert!(!mgr.focus_session(Uuid::new_v4()));
    }

    #[test]
    fn resolves_tab_title_from_osc_or_shell_and_cwd() {
        let cwd = PathBuf::from("/home/node/workspace/orbit");
        assert_eq!(
            resolve_tab_title(
                Some("vim Cargo.toml"),
                Some("/bin/bash"),
                Some(&cwd),
                "Shell 1"
            ),
            "vim Cargo.toml"
        );
        assert_eq!(
            resolve_tab_title(Some("   "), Some("/bin/bash"), Some(&cwd), "Shell 1"),
            "bash: orbit"
        );
        assert_eq!(
            resolve_tab_title(
                None,
                Some(r"C:\Program Files\PowerShell\7\pwsh.exe"),
                Some(&cwd),
                "Shell 1"
            ),
            "pwsh: orbit"
        );
        assert_eq!(resolve_tab_title(None, None, None, "Shell 1"), "Shell 1");
    }

    #[test]
    fn prompt_titles_from_bash_show_only_the_folder() {
        let shell = Some("/bin/bash");
        let cwd = PathBuf::from("/home/caio/dev/orbit");
        assert_eq!(
            tab_title_parts(
                Some("caio@fedora:~/dev/orbit"),
                shell,
                Some(&cwd),
                "Shell 1"
            ),
            ("orbit".to_string(), Some("bash".to_string()))
        );
        assert_eq!(
            tab_title_parts(Some("caio@fedora:~"), shell, None, "Shell 1"),
            ("~".to_string(), Some("bash".to_string()))
        );
        assert_eq!(
            tab_title_parts(Some("root@vm: /"), shell, None, "Shell 1"),
            ("/".to_string(), Some("bash".to_string()))
        );
        assert_eq!(
            resolve_tab_title(Some("caio@fedora:~/dev/orbit/"), shell, None, "Shell 1"),
            "bash: orbit"
        );
        // Outros títulos ficam como o programa definiu, sem o shell ao lado.
        assert_eq!(
            tab_title_parts(Some("vim Cargo.toml"), shell, Some(&cwd), "Shell 1"),
            ("vim Cargo.toml".to_string(), None)
        );
        assert_eq!(
            tab_title_parts(Some("ssh user@host: ok"), shell, None, "Shell 1"),
            ("ssh user@host: ok".to_string(), None)
        );
        assert_eq!(
            tab_title_parts(None, shell, Some(&cwd), "Shell 1"),
            ("orbit".to_string(), Some("bash".to_string()))
        );
    }

    #[test]
    fn a_command_names_the_tab_without_values_or_noise() {
        for (command, name) in [
            ("npm run dev", Some("npm run dev")),
            (
                "  cargo   test -p orbit\nresto",
                Some("cargo test -p orbit"),
            ),
            ("API_KEY=segredo PORT=3000 npm start", Some("npm start")),
            ("API_KEY='a b' npm start", None),
            ("API_KEY=segredo", None),
            ("export API_KEY=segredo", None),
            ("$env:API_KEY = 'segredo'", None),
            ("ls -la", None),
            ("cd ../web", None),
            ("Get-ChildItem", None),
            ("", None),
            (
                r"C:\tools\node.exe app.js",
                Some(r"C:\tools\node.exe app.js"),
            ),
            (
                "docker compose -f docker/prod.yml up --build",
                Some("docker compose -f docker/..."),
            ),
        ] {
            assert_eq!(command_tab_name(command).as_deref(), name, "{command}");
        }
    }

    #[test]
    fn tabs_of_the_same_project_get_different_names() {
        let project = Path::new("/dev/loja");
        let block = |command: &str, cwd: &str| {
            let mut block = orbit_core::CommandBlock::new(command);
            block.cwd = Some(cwd.to_string());
            block
        };
        let name = |blocks: &[orbit_core::CommandBlock], cwd: &str, osc: Option<&str>| {
            let cwd = Path::new(cwd);
            shell_tab_parts(
                osc,
                Some("bash"),
                Some(cwd),
                last_command_name(blocks, Some(cwd)),
                Some(project),
                "Shell 1",
            )
        };
        let mut blocks = vec![block("npm run dev", "/dev/loja"), block("ls", "/dev/loja")];
        assert_eq!(
            name(&blocks, "/dev/loja", Some("caio@pc:/dev/loja")),
            ("npm run dev".to_string(), None)
        );
        // Outra pasta: vale o nome dela, até rodar algo lá.
        blocks.push(block("cd api", "/dev/loja"));
        assert_eq!(
            name(&blocks, "/dev/loja/api", None),
            ("api".to_string(), Some("bash".to_string()))
        );
        blocks.push(block("cargo test", "/dev/loja/api"));
        assert_eq!(
            name(&blocks, "/dev/loja/api", None),
            ("cargo test".to_string(), Some("api".to_string()))
        );
        assert_eq!(
            join_tab_parts(name(&blocks, "/dev/loja/api", None)),
            "api: cargo test"
        );
        // Um programa que põe o próprio título continua mandando.
        assert_eq!(
            name(&blocks, "/dev/loja/api", Some("vim Cargo.toml")),
            ("vim Cargo.toml".to_string(), None)
        );
        assert_eq!(
            name(&[], "/dev/loja", None),
            ("loja".to_string(), Some("bash".to_string()))
        );
    }

    #[test]
    fn executable_path_title_from_conpty_falls_back_to_shell_and_folder() {
        let cwd = PathBuf::from("/c/Users/caio/orbit");
        let shell = Some("pwsh.exe");
        for osc in [
            r"C:\Program Files\PowerShell\7\pwsh.exe",
            r#""C:\WINDOWS\System32\WindowsPowerShell\v1.0\powershell.EXE""#,
        ] {
            assert_eq!(
                resolve_tab_title(Some(osc), shell, Some(&cwd), "Shell 1"),
                "pwsh: orbit",
                "{osc}"
            );
        }
        // Um título comum com .exe no meio continua valendo.
        assert_eq!(
            resolve_tab_title(Some("cargo run --bin x.exe"), shell, Some(&cwd), "Shell 1"),
            "cargo run --bin x.exe"
        );
    }

    #[test]
    fn exports_and_restores_nested_split_pane_layouts() {
        let s1 = Uuid::new_v4();
        let s2 = Uuid::new_v4();
        let s3 = Uuid::new_v4();

        let (mut mgr, _) = TabManager::with_initial_tab(s1, "Shell 1");
        let p2 = mgr
            .split_focused(pane_grid::Axis::Vertical, s2)
            .expect("vertical split");
        mgr.split_focused(pane_grid::Axis::Horizontal, s3)
            .expect("horizontal split");
        mgr.focus_pane(p2);

        let orig = mgr.active_tab().unwrap();
        let (ordered, active_idx, tree) = orig.export_layout().expect("terminal layout");
        assert_eq!(ordered.len(), 3);
        assert_eq!(ordered[active_idx], s2);

        let restored = TerminalTab::from_persisted(&ordered, Some(&tree), active_idx, "Restored")
            .expect("restore tab from layout");
        assert_eq!(restored.pane_count(), 3);
        assert_eq!(restored.focused_session(), Some(s2));

        // Fallback path when layout is None still restores all sessions and focused pane
        let fallback = TerminalTab::from_persisted(&ordered, None, active_idx, "Fallback")
            .expect("restore tab without layout tree");
        assert_eq!(fallback.pane_count(), 3);
        assert_eq!(fallback.focused_session(), Some(s2));
    }

    #[test]
    fn from_persisted_handles_empty_sessions_and_corrupted_layout_tree_gracefully() {
        assert!(TerminalTab::from_persisted(&[], None, 0, "Empty").is_none());

        let s1 = Uuid::new_v4();
        let s2 = Uuid::new_v4();
        // Corrupted layout references an out-of-range session index; should fall back cleanly
        let broken_layout = PersistedPaneNode::Split {
            axis: PersistedSplitAxis::Vertical,
            ratio_milli: 500,
            a: Box::new(PersistedPaneNode::Pane { session_index: 0 }),
            b: Box::new(PersistedPaneNode::Pane { session_index: 99 }),
        };
        let restored =
            TerminalTab::from_persisted(&[s1, s2], Some(&broken_layout), 99, "Recovered")
                .expect("fallback should still restore sessions");
        assert_eq!(restored.pane_count(), 2);
        assert!(restored.contains_session(s1).is_some());
        assert!(restored.contains_session(s2).is_some());
        // Out-of-range active_session_index clamps safely to an existing session
        assert!(restored.focused_session().is_some());
    }

    #[test]
    fn tab_manager_handles_empty_operations_and_out_of_bounds_selection() {
        let mut mgr = TabManager::new();
        assert!(mgr.is_empty());
        assert!(mgr.active_tab().is_none());
        assert_eq!(mgr.active_session(), None);
        assert_eq!(mgr.close_focused_pane(), None);
        assert_eq!(mgr.focus_next_pane(), None);
        assert_eq!(mgr.select_tab_index(0), None);
        assert_eq!(mgr.next_tab(), None);
        assert_eq!(mgr.prev_tab(), None);
        assert!(mgr.is_empty());

        let s1 = Uuid::new_v4();
        let _t1 = mgr.open_tab(s1, "Shell 1");
        assert_eq!(mgr.select_tab_index(5), None);
        assert_eq!(mgr.select_tab_index(0), Some(s1));
        assert_eq!(mgr.active_session(), Some(s1));
    }

    #[test]
    fn manages_mixed_terminal_and_file_tabs_seamlessly() {
        let s1 = Uuid::new_v4();
        let s2 = Uuid::new_v4();
        let f1 = Uuid::new_v4();
        let f2 = Uuid::new_v4();

        let (mut mgr, t_term) = TabManager::with_initial_tab(s1, "Shell 1");
        let t_file1 = mgr.open_file_tab(f1);
        let t_file2 = mgr.open_file_tab(f2);

        assert_eq!(mgr.len(), 3);
        assert_eq!(mgr.active_file(), Some(f2));
        assert_eq!(mgr.active_session(), None);
        assert!(mgr.active_tab().unwrap().is_file());
        assert!(!mgr.active_tab().unwrap().is_terminal());
        assert!(mgr.active_tab().unwrap().export_layout().is_none());

        // Splitting a file tab is a safe no-op
        assert!(mgr.split_focused(pane_grid::Axis::Vertical, s2).is_none());

        // Cycling tabs moves smoothly across File -> Terminal -> File
        mgr.next_tab();
        assert_eq!(mgr.active_tab().unwrap().id, t_term);
        assert_eq!(mgr.active_session(), Some(s1));
        assert_eq!(mgr.active_file(), None);

        // Focusing a file directly selects its tab
        assert!(mgr.focus_file(f1));
        assert_eq!(mgr.active_tab().unwrap().id, t_file1);
        assert_eq!(mgr.active_file(), Some(f1));
        assert_eq!(mgr.file_ids(), vec![f1, f2]);

        // Closing focused pane on a file tab closes the file tab cleanly
        let out = mgr.close_focused_pane().expect("close active file tab");
        assert!(out.closed_tab);
        assert!(out.closed_sessions.is_empty());
        assert_eq!(out.closed_files, vec![f1]);
        assert_eq!(mgr.active_tab().unwrap().id, t_file2);

        // Closing remaining file tab returns focus to terminal tab
        let out2 = mgr.close_tab(t_file2).expect("close second file tab");
        assert_eq!(out2.closed_files, vec![f2]);
        assert_eq!(out2.next_focused_session, Some(s1));
        assert_eq!(mgr.active_session(), Some(s1));
    }

    #[test]
    fn tool_tab_titles_have_english() {
        for kind in [
            ToolTabKind::Notes,
            ToolTabKind::Browser,
            ToolTabKind::AgentMap,
            ToolTabKind::Away,
        ] {
            assert!(crate::i18n::has_english(kind.title()), "{:?}", kind.title());
        }
        assert_eq!(ToolTabKind::Orchestrator.title(), "Flow");
        assert!(crate::i18n::has_english("Arquivo"));
    }
}
