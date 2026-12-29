//! Órbita: os agentes de todos os projetos numa tela. À esquerda, o mapa
//! ([`crate::agent_map`]); à direita, um cartão por agente, onde se responde aos pedidos, se vê
//! o que cada um está fazendo e se manda o próximo pedido a quem está livre.

use super::*;
use iced::widget::column;
use orbit_host::notices::NoticeKind;
use orbit_host::queue::Hold;

use crate::agent_inbox::InboxEntry;
use crate::agent_map::{MapCanvas, Moon, Planet};
use crate::density::DensityMetrics;

/// Releitura do que os agentes estão fazendo, só com a Órbita na tela.
pub(super) const TICK: StdDuration = StdDuration::from_secs(1);
/// Passos mostrados no cartão de quem trabalha.
const STEPS: usize = 3;
/// Letras da última resposta no cartão de quem terminou.
const ANSWER_CHARS: usize = 260;
/// Largura da lista de cartões; o mapa fica com o resto.
const LIST_MIN: f32 = 400.0;
const LIST_MAX: f32 = 760.0;
/// Com menos que isso de painel, o mapa vai para cima da lista.
const SIDE_BY_SIDE: f32 = 860.0;
const REPLY_INPUT: &str = "orbit-agent-map-reply";

#[derive(Debug, Clone)]
pub enum Msg {
    /// Agente sob o mouse, no mapa.
    Hover(Option<SessionId>),
    /// O mouse entrou no cartão, ou saiu dele.
    Card(SessionId, bool),
    /// Mostra só um projeto, ou volta a mostrar todos.
    Project(WorkspaceId),
    Jump(SessionId),
    /// Abre o campo do próximo pedido para este agente.
    Write(SessionId),
    Input(String),
    Send,
    CloseReply,
    /// Troca a lista de cartões pelo editor da aparência, e de volta.
    Customize,
    NewAgent,
    Tick,
    Read(Vec<(SessionId, ClaudeTraceReader)>),
}

#[derive(Default)]
pub(super) struct AgentMapState {
    hover: Option<SessionId>,
    only: Option<WorkspaceId>,
    /// Para quem é o pedido que está sendo escrito. Um campo só, fora da lista: os cartões mudam
    /// de lugar, e o que se digita não pode ir parar em outro agente.
    reply: Option<Reply>,
    work: HashMap<SessionId, Work>,
    reading: bool,
    /// O editor da aparência está no lugar da lista.
    customizing: bool,
}

struct Reply {
    to: SessionId,
    text: String,
    /// Por que o texto não saiu, na última tentativa.
    refused: Option<String>,
}

/// O que um agente está fazendo, lido da conversa dele.
#[derive(Default)]
struct Work {
    /// `None` enquanto a thread de leitura está com ele.
    reader: Option<ClaudeTraceReader>,
    since: Option<DateTime<Utc>>,
    steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq)]
struct Step {
    text: String,
    state: orbit_core::SubtaskState,
}

impl Work {
    fn new(reader: ClaudeTraceReader) -> Self {
        let turn = reader.turns().last().map_or(&[][..], |t| &t.steps);
        Self {
            since: turn.first().and_then(|s| s.started),
            steps: last_steps(turn),
            reader: Some(reader),
        }
    }
}

/// As últimas ferramentas do pedido, da mais antiga para a mais nova.
fn last_steps(turn: &[TraceStep]) -> Vec<Step> {
    let tools: Vec<&TraceStep> = turn
        .iter()
        .filter(|s| matches!(s.kind, StepKind::Tool | StepKind::Subagent))
        .collect();
    tools[tools.len().saturating_sub(STEPS)..]
        .iter()
        .map(|s| Step {
            text: format!(
                "{} {}",
                orbit_core::agent_hooks::tool_label(&s.tool),
                crate::agent_flow::step_title(s)
            )
            .trim_end()
            .to_string(),
            state: s.state,
        })
        .collect()
}

/// As seções da lista, na ordem da tela.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    NeedsYou,
    Finished,
    Working,
    Free,
}

impl Section {
    const ALL: [Self; 4] = [Self::NeedsYou, Self::Finished, Self::Working, Self::Free];

    fn of(look: AgentLook) -> Self {
        match look {
            AgentLook::NeedsYou => Self::NeedsYou,
            AgentLook::Finished { seen: false } => Self::Finished,
            AgentLook::Running => Self::Working,
            AgentLook::Finished { seen: true } | AgentLook::Idle | AgentLook::Exited => Self::Free,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::NeedsYou => "Precisam de você",
            Self::Finished => "Terminaram",
            Self::Working => "Trabalhando",
            Self::Free => "Parados",
        }
    }
}

/// A resposta do agente em texto corrido: sem as marcas do Markdown, que aqui seriam ruído.
pub(super) fn plain_answer(answer: &str, limit: usize) -> String {
    let mut out = String::new();
    let mut code = false;
    for line in answer.lines() {
        let line = line.trim();
        if line.starts_with("```") {
            code = !code;
            continue;
        }
        if code || line.is_empty() {
            continue;
        }
        let line = line
            .trim_start_matches(['#', '>', '-', '*', ' '])
            .replace("**", "")
            .replace('`', "");
        if line.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&line);
        if out.chars().count() > limit {
            break;
        }
    }
    if out.chars().count() > limit {
        let cut: String = out.chars().take(limit - 1).collect();
        return format!("{}…", cut.trim_end());
    }
    out
}

/// "38 s", "4 min 05 s", "1 h 12 min".
fn elapsed(secs: i64) -> String {
    match secs {
        0..=59 => format!("{secs} s"),
        60..=3_599 => format!("{} min {:02} s", secs / 60, secs % 60),
        _ => format!("{} h {:02} min", secs / 3_600, secs % 3_600 / 60),
    }
}

/// "5 agentes em 3 projetos".
fn count_label(agents: usize, projects: usize) -> String {
    let agents = match agents {
        1 => tr("1 agente").to_string(),
        n => trf("{count} agentes", &[("count", &n)]),
    };
    let projects = match projects {
        1 => tr("1 projeto").to_string(),
        n => trf("{count} projetos", &[("count", &n)]),
    };
    trf(
        "{agents} em {projects}",
        &[("agents", &agents), ("projects", &projects)],
    )
}

impl OrbitApp {
    /// A Órbita está na tela. Os cartões de aviso do canto não aparecem por cima dela: ela já
    /// mostra os mesmos pedidos ou, com o editor da aparência aberto, quantos são.
    pub(super) fn agent_map_shown(&self) -> bool {
        self.remote_tabs.active.is_none() && self.tool_tab_active(ToolTabKind::AgentMap)
    }

    /// Com as Configurações abertas por cima, o editor é o de lá.
    fn look_editor_in_map(&self) -> bool {
        self.agent_map.customizing && !self.settings_open
    }

    /// Abre uma aba que fala de todos os projetos. Ela é uma só: a que ficou aberta em outro sai
    /// de lá.
    pub(super) fn open_shared_tool_tab(&mut self, kind: ToolTabKind) {
        self.agent_inbox_open = false;
        self.remote_tabs.active = None;
        let active = self.active_workspace;
        for (_, tabs) in self
            .workspace_tabs
            .iter_mut()
            .filter(|(w, _)| **w != active)
        {
            let old = tabs
                .tabs()
                .iter()
                .find(|t| t.tool_kind() == Some(kind))
                .map(|t| t.id);
            if let Some(old) = old {
                tabs.close_tab(old);
            }
        }
        self.open_tool_tab(kind);
    }

    /// Abre a aba da Órbita, ou a traz para a frente.
    pub(super) fn open_agent_map(&mut self) -> Task<Message> {
        self.agent_map.customizing = false;
        self.open_shared_tool_tab(ToolTabKind::AgentMap);
        // Os botões de resposta acabaram de aparecer: um clique que já vinha não vale.
        self.approvals.pending.moved();
        self.sync_terminal_focus();
        self.poll_agent_map()
    }

    pub(super) fn handle_agent_map(&mut self, msg: Msg) -> Task<Message> {
        match msg {
            Msg::Hover(agent) => self.agent_map.hover = agent,
            Msg::Card(sid, true) => self.agent_map.hover = Some(sid),
            Msg::Card(sid, false) => {
                if self.agent_map.hover == Some(sid) {
                    self.agent_map.hover = None;
                }
            }
            // Com o editor aberto, um clique no mapa escolhe o que editar.
            Msg::Project(id) if self.agent_map.customizing => {
                self.look.edit(look::Subject::Project(id));
            }
            Msg::Jump(sid) if self.agent_map.customizing => {
                if let Some(kind) = self.session_ref(sid).and_then(|s| s.agent_kind) {
                    self.look.edit(look::Subject::Agent(kind));
                }
            }
            Msg::Customize => {
                self.agent_map.customizing = !self.agent_map.customizing;
                self.agent_map.only = None;
                // Ao voltar, os botões de resposta acabam de aparecer: um clique que já vinha não
                // vale.
                self.approvals.pending.moved();
            }
            Msg::Project(id) => {
                self.agent_map.only = (self.agent_map.only != Some(id)).then_some(id);
                self.approvals.pending.moved();
            }
            Msg::Jump(sid) => {
                self.agent_map.hover = None;
                self.focus_session_anywhere(sid);
            }
            Msg::Write(sid) => {
                // Trocar de agente no meio do texto leva o texto junto.
                self.agent_map.reply = Some(Reply {
                    to: sid,
                    text: self
                        .agent_map
                        .reply
                        .take()
                        .map_or(String::new(), |r| r.text),
                    refused: None,
                });
                return text_input::focus(text_input::Id::new(REPLY_INPUT));
            }
            Msg::Input(value) => {
                if let Some(reply) = self.agent_map.reply.as_mut() {
                    reply.text = value;
                    reply.refused = None;
                }
            }
            Msg::Send => return self.send_from_map(),
            Msg::CloseReply => self.agent_map.reply = None,
            Msg::NewAgent => self.open_agent_picker(),
            Msg::Tick => return self.poll_agent_map(),
            Msg::Read(readers) => {
                self.agent_map.reading = false;
                for (sid, reader) in readers {
                    self.agent_map.work.insert(sid, Work::new(reader));
                }
            }
        }
        Task::none()
    }

    /// Manda o texto ao agente escolhido. Se ele não pode receber agora, o texto fica no campo e
    /// a linha de cima diz por quê.
    fn send_from_map(&mut self) -> Task<Message> {
        let Some(reply) = self.agent_map.reply.take() else {
            return Task::none();
        };
        let text = reply.text.trim();
        if text.is_empty() {
            self.agent_map.reply = Some(reply);
            return Task::none();
        }
        self.check_draft(reply.to);
        match self.map_refusal(reply.to) {
            Some(why) => {
                self.agent_map.reply = Some(Reply {
                    refused: Some(why),
                    ..reply
                });
                Task::none()
            }
            None => self.submit_to_agent(reply.to, text),
        }
    }

    /// O que impede o agente de receber um pedido agora, por extenso.
    pub(super) fn map_refusal(&self, sid: SessionId) -> Option<String> {
        let name = self.session_tab_title(sid);
        let name: [(&str, &dyn std::fmt::Display); 1] = [("name", &name)];
        let gone = self
            .agent_trackers
            .get(&sid)
            .is_none_or(|t| t.status().is_exited());
        if gone {
            return Some(trf("{name} já encerrou.", &name));
        }
        Some(match self.agent_hold(sid)? {
            Hold::Asking => trf("{name} espera uma resposta sua.", &name),
            Hold::Draft => trf(
                "{name} tem um texto digitado e não enviado na aba. Envie ou apague antes.",
                &name,
            ),
            Hold::UsageLimit(_) => trf("{name} está parado no limite de uso.", &name),
            Hold::Working => trf(
                "{name} ainda está ocupado. Espere um instante e mande de novo.",
                &name,
            ),
        })
    }

    /// Lê, numa thread, o que os agentes do Claude que estão trabalhando fizeram desde a última
    /// vez.
    fn poll_agent_map(&mut self) -> Task<Message> {
        let open: HashSet<SessionId> = self.agent_trackers.keys().copied().collect();
        self.agent_map.work.retain(|sid, _| open.contains(sid));
        if self
            .agent_map
            .reply
            .as_ref()
            .is_some_and(|reply| !open.contains(&reply.to))
        {
            self.agent_map.reply = None;
        }
        let only = self.agent_map.only;
        if only.is_some_and(|id| !self.workspaces.iter().any(|w| w.id == id)) {
            self.agent_map.only = None;
        }
        if self.agent_map.reading {
            return Task::none();
        }
        let working: Vec<_> = self
            .agent_trackers
            .iter()
            .filter(|(_, tracker)| AgentLook::from(*tracker) == AgentLook::Running)
            .map(|(sid, _)| *sid)
            .filter(|sid| {
                self.session_ref(*sid).and_then(|s| s.agent_kind) == Some(AgentKind::Claude)
            })
            // Cada aba pode usar uma pasta do Claude, a do perfil de ambiente dela.
            .filter_map(|sid| {
                let dir = self.claude_dir_for(sid)?;
                Some((sid, dir, self.claude_conversation_id(sid)))
            })
            .collect();
        let jobs: Vec<(SessionId, PathBuf, uuid::Uuid, ClaudeTraceReader)> = working
            .into_iter()
            .map(|(sid, dir, conversation)| {
                let work = self.agent_map.work.entry(sid).or_default();
                (
                    sid,
                    dir,
                    conversation,
                    work.reader.take().unwrap_or_default(),
                )
            })
            .collect();
        if jobs.is_empty() {
            return Task::none();
        }
        self.agent_map.reading = true;
        Task::perform(
            async move {
                let (tx, rx) = iced::futures::channel::oneshot::channel();
                std::thread::spawn(move || {
                    let read = jobs
                        .into_iter()
                        .map(|(sid, dir, conversation, mut reader)| {
                            reader.poll(&dir, conversation);
                            (sid, reader)
                        })
                        .collect();
                    let _ = tx.send(read);
                });
                rx.await.unwrap_or_default()
            },
            |readers| Message::AgentMap(Msg::Read(readers)),
        )
    }

    /// Quem precisa de você, para a marca no ícone da Órbita.
    pub(super) fn agent_map_badge(&self) -> Option<Color> {
        let counts = self.agent_counts();
        if counts.waiting > 0 {
            Some(self.active_tokens.warning)
        } else if counts.finished > 0 {
            Some(self.active_tokens.success)
        } else {
            None
        }
    }

    /// Abre o editor da aparência: ao lado do mapa ou, sem agentes para mostrar, nas
    /// Configurações.
    pub(super) fn open_look_editor(&mut self) -> Task<Message> {
        if self.agent_inbox_entries().is_empty() {
            let open = self.open_settings();
            let go = self.go_to_settings(SettingsSection::Appearance, Some("Agentes na Órbita"));
            return Task::batch([open, go]);
        }
        self.active_activity = ActivityItem::AgentMap;
        let open = self.open_agent_map();
        self.agent_map.customizing = true;
        self.agent_map.only = None;
        open
    }

    pub(super) fn view_agent_map(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let now = Utc::now();
        let entries = self.agent_inbox_entries();
        if entries.is_empty() {
            return self.view_agent_map_empty();
        }
        let projects: HashMap<SessionId, &Workspace> = self
            .workspaces
            .iter()
            .flat_map(|w| w.sessions.iter().map(move |s| (s.id, w)))
            .collect();
        let planets = self.map_planets(&entries);
        let only = self
            .agent_map
            .only
            .filter(|id| planets.iter().any(|p| p.id == *id));

        let total: f64 = entries
            .iter()
            .filter_map(|e| self.map_cost(e.session_id))
            .sum();
        let mut subtitle = count_label(entries.len(), planets.len());
        if total > 0.0 {
            subtitle = format!("{subtitle} · {}", costs_panel::usd(total));
        }
        let title = column![
            ui_text(tr("Órbita"), tokens)
                .size(type_scale::SCREEN_TITLE)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
            ui_text(subtitle, tokens)
                .size(type_scale::META)
                .color(tokens.text_muted),
        ]
        .spacing(3)
        .width(Length::Fill);
        let customizing = self.look_editor_in_map();
        let customize = map_button(
            if customizing {
                tr("Voltar aos agentes")
            } else {
                tr("Personalizar")
            },
            Msg::Customize,
            tokens,
        );

        let map = column![
            container(row![title, customize].align_y(Alignment::Center)).padding(Padding {
                top: 20.0,
                right: 24.0,
                bottom: 4.0,
                left: 24.0,
            }),
            iced::widget::Canvas::new(MapCanvas {
                planets,
                hover: self.agent_map.hover,
                only,
                pulse: self.pulse_phase,
                agents_as: self.config.look.agents,
                projects_as: self.config.look.projects,
                stars: self.config.look.stars,
                tokens,
                font: tokens.font_regular(),
                strong_font: tokens.font_semibold(),
                on_hover: |agent| Message::AgentMap(Msg::Hover(agent)),
                on_agent: |sid| Message::AgentMap(Msg::Jump(sid)),
                on_project: |id| Message::AgentMap(Msg::Project(id)),
            })
            .width(Length::Fill)
            .height(Length::Fill),
        ]
        .width(Length::Fill);

        let width = self.side_layout().main;
        let side_by_side = width >= SIDE_BY_SIDE;
        let list_width = (width * 0.48).clamp(LIST_MIN, LIST_MAX);
        let side: Element<'_, Message> = if customizing {
            let room = if side_by_side { list_width } else { width };
            let density = DensityMetrics::for_density(self.config.block_density);
            // 40 das margens e 32 dos cartões.
            let editor = self.view_look_editor(room - 72.0 < settings_ui::STACK_BELOW, density);
            column![]
                .push_maybe(self.view_waiting_while_customizing())
                .push(
                    scrollable(container(editor).padding([18, 20]))
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .style(theme::subtle_scrollbar),
                )
                .into()
        } else {
            self.view_map_list(entries, only, &projects, now)
        };
        if !side_by_side {
            column![
                container(map).height(Length::FillPortion(2)),
                horizontal_rule(1).style(theme::hairline_rule),
                container(side).height(Length::FillPortion(3)),
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
        } else {
            row![
                map,
                vertical_rule(1).style(theme::hairline_rule),
                container(side).width(Length::Fixed(list_width)),
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
        }
    }

    /// Com o editor no lugar da lista, uma linha diz quantos agentes esperam e volta a eles.
    fn view_waiting_while_customizing(&self) -> Option<Element<'_, Message>> {
        let tokens = self.active_tokens;
        let line = match self.agent_counts().waiting {
            0 => return None,
            1 => tr("1 agente precisa de você").to_string(),
            n => trf("{count} agentes precisam de você", &[("count", &n)]),
        };
        let content = row![
            status_dot(tokens.warning, 7.0),
            ui_text(line, tokens)
                .size(type_scale::META)
                .font(tokens.font_medium())
                .color(tokens.text_primary)
                .width(Length::Fill),
            map_button(tr("Responder"), Msg::Customize, tokens),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        let border = theme::with_alpha(tokens.warning, 0.55);
        let card = container(content)
            .padding([8, 14])
            .width(Length::Fill)
            .style(theme::agent_map_card(border));
        Some(
            container(card)
                .padding(Padding {
                    top: 18.0,
                    right: 20.0,
                    bottom: 0.0,
                    left: 20.0,
                })
                .into(),
        )
    }

    /// Os cartões dos agentes, por seção, com o campo do próximo pedido embaixo.
    fn view_map_list(
        &self,
        entries: Vec<InboxEntry>,
        only: Option<WorkspaceId>,
        projects: &HashMap<SessionId, &Workspace>,
        now: DateTime<Utc>,
    ) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let mut list = Column::new().spacing(8).padding([18, 20]);
        if let Some(name) = only.and_then(|id| self.workspaces.iter().find(|w| w.id == id)) {
            list = list.push(
                row![
                    ui_text(trf("Só {project}", &[("project", &name.name)]), tokens)
                        .size(type_scale::META)
                        .color(tokens.text_secondary),
                    map_button(tr("Mostrar todos"), Msg::Project(name.id), tokens),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            );
        }
        let mut entries: Vec<InboxEntry> = entries
            .into_iter()
            .filter(|e| only.is_none() || projects.get(&e.session_id).map(|w| w.id) == only)
            .collect();
        for section in Section::ALL {
            let (here, rest): (Vec<_>, Vec<_>) = entries
                .into_iter()
                .partition(|e| Section::of(e.look) == section);
            entries = rest;
            if here.is_empty() {
                continue;
            }
            list = list.push(
                container(
                    ui_text(tr(section.title()), tokens)
                        .size(type_scale::META)
                        .font(tokens.font_medium())
                        .color(tokens.text_muted),
                )
                .padding(Padding {
                    top: 6.0,
                    ..Padding::ZERO
                }),
            );
            for entry in here {
                let project = projects.get(&entry.session_id).map(|w| w.name.as_str());
                list = list.push(self.view_map_card(entry, project.unwrap_or_default(), now));
            }
        }
        column![scrollable(list)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::subtle_scrollbar)]
        .push_maybe(self.view_map_reply())
        .height(Length::Fill)
        .into()
    }

    fn view_agent_map_empty(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        container(
            column![
                icons::icon(Icon::Orbit, 40.0, tokens.text_muted),
                ui_text(tr("Nenhum agente aberto"), tokens)
                    .size(type_scale::FIELD)
                    .font(tokens.font_semibold())
                    .color(tokens.text_primary),
                ui_text(
                    tr("Os agentes de todos os seus projetos aparecem aqui, e você responde a eles sem trocar de aba."),
                    tokens
                )
                .size(type_scale::META)
                .color(tokens.text_muted),
                button(
                    text(tr("Abrir agente"))
                        .size(type_scale::META)
                        .font(tokens.font_medium())
                )
                .padding([6, 14])
                .style(theme::primary_button)
                .on_press(Message::AgentMap(Msg::NewAgent)),
            ]
            .spacing(12)
            .align_x(Alignment::Center),
        )
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into()
    }

    /// Os projetos com agente, na ordem da barra lateral, e os agentes na ordem das abas.
    fn map_planets(&self, entries: &[InboxEntry]) -> Vec<Planet> {
        self.workspaces
            .iter()
            .enumerate()
            .filter_map(|(hue, w)| {
                let moons: Vec<Moon> = w
                    .sessions
                    .iter()
                    .filter_map(|s| entries.iter().find(|e| e.session_id == s.id))
                    .map(|e| Moon {
                        id: e.session_id,
                        name: self.session_tab_title(e.session_id),
                        look: e.look,
                        agent: e.agent,
                        skin: self.agent_skin(e.agent),
                    })
                    .collect();
                (!moons.is_empty()).then(|| Planet {
                    id: w.id,
                    name: w.name.clone(),
                    skin: self.project_skin(w.id, hue),
                    moons,
                })
            })
            .collect()
    }

    /// Gasto da aba, só para quem paga por uso: na assinatura o valor não é cobrado.
    pub(super) fn map_cost(&self, sid: SessionId) -> Option<f64> {
        let agent = self.session_ref(sid)?.agent_kind?;
        let billing = self
            .session_billing
            .get(&sid)
            .copied()
            .unwrap_or(Billing::Unknown);
        let limits = costs_panel::account_has_limits(&self.usage_history, agent);
        let mode = agent_costs::display_mode(self.config.usage.billing, billing, limits);
        (mode == agent_costs::DisplayMode::Cost)
            .then(|| self.usage_history.tab_cost(sid))
            .flatten()
            .map(|(cost, _)| cost)
            .filter(|cost| *cost > 0.0)
    }

    /// "há 3 min · US$ 0,41"; quem trabalha mostra há quanto tempo trabalha.
    fn map_meta(&self, entry: &InboxEntry, now: DateTime<Utc>) -> String {
        let time = match Section::of(entry.look) {
            Section::NeedsYou | Section::Finished => {
                crate::agent_inbox::waited_label(entry.waiting_since, now)
                    .trim()
                    .to_string()
            }
            Section::Working => self
                .agent_map
                .work
                .get(&entry.session_id)
                .and_then(|w| w.since)
                .map(|since| now.signed_duration_since(since).num_seconds().max(0))
                .map(elapsed)
                .unwrap_or_default(),
            Section::Free => entry.look.label().to_lowercase(),
        };
        let cost = self
            .map_cost(entry.session_id)
            .map(costs_panel::usd)
            .unwrap_or_default();
        [time, cost]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    }

    fn view_map_card(
        &self,
        entry: InboxEntry,
        project: &str,
        now: DateTime<Utc>,
    ) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let sid = entry.session_id;
        let look = entry.look;
        let icon = entry.agent.map_or(Icon::Terminal, icons::agent_icon);
        let mut header = row![
            status_dot(look.color(&tokens), 7.0),
            icons::icon(icon, 14.0, tokens.text_secondary),
            ui_text(
                truncate_single_line(&self.session_tab_title(sid), 34),
                tokens
            )
            .size(type_scale::BODY)
            .font(tokens.font_semibold())
            .color(tokens.text_primary)
            .wrapping(Wrapping::None),
            container(
                ui_text(truncate_single_line(project, 24), tokens)
                    .size(type_scale::META)
                    .color(tokens.text_muted)
                    .wrapping(Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true),
            ui_text(self.map_meta(&entry, now), tokens)
                .size(type_scale::META)
                .color(tokens.text_muted)
                .wrapping(Wrapping::None),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if Section::of(look) == Section::Finished {
            header = header.push(flow_icon_button(
                Icon::Close,
                tr("Marcar como visto"),
                Message::DismissAgentNotification(sid),
                tokens,
            ));
        }
        // Parado, o cartão é uma linha só.
        if Section::of(look) == Section::Free && look != AgentLook::Exited {
            header = header.push(map_button(tr("Novo pedido"), Msg::Write(sid), tokens));
        }
        header = header.push(flow_icon_button(
            Icon::ExternalLink,
            tr("Abrir a aba"),
            Message::AgentMap(Msg::Jump(sid)),
            tokens,
        ));

        let line = |value: String| {
            ui_text(value, tokens)
                .size(type_scale::META)
                .color(tokens.text_secondary)
        };
        let mut body = column![header].spacing(9);
        let ask = self.approvals.pending.first_of(sid);
        match Section::of(look) {
            Section::NeedsYou => match ask.filter(|_| entry.prompt.is_none()) {
                Some(ask) => {
                    let wants = orbit_core::agent_hooks::wants(&ask.ask);
                    body = body
                        .push(line(wants))
                        .push(self.ask_body(ask, approvals::WIDE_LINE_CHARS));
                }
                // Senha, ou um agente que não manda o pedido ao Orbit: só na aba dele.
                None => {
                    body = body.push(
                        row![
                            line(crate::agent_inbox::status_label(&entry, now)).width(Length::Fill),
                            map_button(tr("Responder na aba"), Msg::Jump(sid), tokens),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    );
                }
            },
            Section::Finished => {
                let answer = self
                    .approvals
                    .pending
                    .detail_of(sid, NoticeKind::Finished)
                    .map(|answer| plain_answer(answer, ANSWER_CHARS))
                    .filter(|a| !a.is_empty());
                body = body.push(
                    row![
                        line(answer.unwrap_or_default()).width(Length::Fill),
                        map_button(tr("Novo pedido"), Msg::Write(sid), tokens),
                    ]
                    .spacing(12)
                    .align_y(Alignment::End),
                );
            }
            Section::Working => {
                let steps = self.agent_map.work.get(&sid).map_or(&[][..], |w| &w.steps);
                let mut lines = Column::new().spacing(4);
                for step in steps {
                    lines = lines.push(view_step(step, tokens));
                }
                if !steps.is_empty() {
                    body = body.push(lines);
                }
            }
            Section::Free => {}
        }

        let border = if look.needs_you() {
            theme::with_alpha(tokens.warning, 0.55)
        } else if self.agent_map.hover == Some(sid) {
            tokens.border_strong
        } else {
            tokens.border_subtle
        };
        mouse_area(
            container(body)
                .padding([11, 14])
                .width(Length::Fill)
                .style(theme::agent_map_card(border)),
        )
        .on_enter(Message::AgentMap(Msg::Card(sid, true)))
        .on_exit(Message::AgentMap(Msg::Card(sid, false)))
        .into()
    }

    /// O campo do próximo pedido, preso embaixo da lista, com o nome de quem vai receber.
    fn view_map_reply(&self) -> Option<Element<'_, Message>> {
        let tokens = self.active_tokens;
        let reply = self.agent_map.reply.as_ref()?;
        let value = reply.text.as_str();
        let name = truncate_single_line(&self.session_tab_title(reply.to), 48);
        let (line, color) = match &reply.refused {
            Some(why) => (why.clone(), tokens.warning),
            None => (
                trf("Para {name}", &[("name", &name)]),
                tokens.text_secondary,
            ),
        };
        Some(
            column![
                horizontal_rule(1).style(theme::hairline_rule),
                container(
                    column![
                        row![
                            ui_text(line, tokens)
                                .size(type_scale::META)
                                .font(tokens.font_medium())
                                .color(color)
                                .width(Length::Fill),
                            flow_icon_button(
                                Icon::Close,
                                tr("Fechar"),
                                Message::AgentMap(Msg::CloseReply),
                                tokens,
                            ),
                        ]
                        .align_y(Alignment::Center),
                        row![
                            text_input(tr("O que ele faz agora?"), value)
                                .id(text_input::Id::new(REPLY_INPUT))
                                .on_input(|v| Message::AgentMap(Msg::Input(v)))
                                .on_submit(Message::AgentMap(Msg::Send))
                                .size(type_scale::BODY)
                                .font(tokens.font_regular())
                                .padding([8, 10])
                                .style(theme::command_input_style),
                            button(
                                text(tr("Mandar"))
                                    .size(type_scale::META)
                                    .font(tokens.font_medium())
                            )
                            .padding([8, 14])
                            .style(theme::primary_button)
                            .on_press_maybe(
                                (!value.trim().is_empty()).then_some(Message::AgentMap(Msg::Send))
                            ),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    ]
                    .spacing(6)
                )
                .padding([10, 20]),
            ]
            .into(),
        )
    }
}

fn map_button<'a>(label: &str, msg: Msg, tokens: ThemeTokens) -> Element<'a, Message> {
    button(
        text(label.to_string())
            .size(type_scale::META)
            .font(tokens.font_medium()),
    )
    .padding([4, 12])
    .style(theme::secondary_button)
    .on_press(Message::AgentMap(msg))
    .into()
}

fn view_step<'a>(step: &Step, tokens: ThemeTokens) -> Element<'a, Message> {
    use orbit_core::SubtaskState;
    let (color, text_color) = match step.state {
        SubtaskState::Running | SubtaskState::Pending => (tokens.accent, tokens.text_primary),
        SubtaskState::Failed => (tokens.danger, tokens.text_secondary),
        _ => (tokens.success, tokens.text_secondary),
    };
    row![
        status_dot(color, 5.0),
        container(
            text(truncate_single_line(&step.text, 110))
                .size(type_scale::META)
                .font(crate::terminal::FONT_REGULAR)
                .color(text_color)
                .wrapping(Wrapping::None),
        )
        .width(Length::Fill)
        .clip(true),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_core::SubtaskState;

    fn step(kind: StepKind, tool: &str, title: &str) -> TraceStep {
        TraceStep {
            id: title.to_string(),
            kind,
            tool: tool.to_string(),
            title: title.to_string(),
            input: String::new(),
            output: String::new(),
            state: SubtaskState::Done,
            started: None,
            ended: None,
            level: 0,
            inner: Vec::new(),
        }
    }

    #[test]
    fn a_working_card_shows_only_the_last_tools() {
        let turn = [
            step(StepKind::Prompt, "", "Refaz a página"),
            step(StepKind::Tool, "Read", "a.rs"),
            step(StepKind::Tool, "Edit", "b.rs"),
            step(StepKind::Subagent, "Explore", "ler o projeto"),
            step(StepKind::Tool, "Bash", "npm run build"),
            step(StepKind::Reply, "", "Pronto"),
        ];
        let texts: Vec<_> = last_steps(&turn).into_iter().map(|s| s.text).collect();
        assert_eq!(
            texts,
            ["Edit b.rs", "Explore ler o projeto", "Bash npm run build"]
        );
        assert!(last_steps(&turn[..1]).is_empty());
    }

    #[test]
    fn an_answer_loses_its_markdown_and_its_code() {
        let answer = "## Pronto\n\n- **O total** soma por `cliente`.\n\n```rust\nfn x() {}\n```\nFalta o CI.";
        assert_eq!(
            plain_answer(answer, ANSWER_CHARS),
            "Pronto O total soma por cliente. Falta o CI."
        );
        assert_eq!(plain_answer("", ANSWER_CHARS), "");
        let long = plain_answer(&"palavra ".repeat(200), ANSWER_CHARS);
        assert!(long.chars().count() <= ANSWER_CHARS && long.ends_with('…'));
    }

    #[test]
    fn every_state_has_a_section_with_english() {
        assert_eq!(Section::of(AgentLook::NeedsYou), Section::NeedsYou);
        assert_eq!(
            Section::of(AgentLook::Finished { seen: false }),
            Section::Finished
        );
        assert_eq!(Section::of(AgentLook::Running), Section::Working);
        assert_eq!(Section::of(AgentLook::Exited), Section::Free);
        for section in Section::ALL {
            assert!(crate::i18n::has_english(section.title()));
        }
    }

    #[test]
    fn the_time_at_work_is_short() {
        assert_eq!(elapsed(38), "38 s");
        assert_eq!(elapsed(245), "4 min 05 s");
        assert_eq!(elapsed(4_330), "1 h 12 min");
    }

    #[test]
    fn the_title_counts_agents_and_projects() {
        assert_eq!(count_label(1, 1), "1 agente em 1 projeto");
        assert_eq!(count_label(5, 3), "5 agentes em 3 projetos");
    }
}
