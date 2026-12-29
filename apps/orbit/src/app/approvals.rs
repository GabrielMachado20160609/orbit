//! Avisos dos agentes por hooks e pedidos do Claude Code respondidos daqui: permissões, perguntas e planos aparecem num
//! cartão no canto, na lista de agentes e no celular, com os botões para responder.
//!
//! Os avisos chegam pelos hooks do Claude ([`orbit_api::hooks`]) e entram na janela pela mesma
//! porta da saída dos terminais. O diálogo do terminal continua valendo: a primeira resposta,
//! de onde vier, resolve o pedido em todos os lugares.

use orbit_api::hooks::{Answered, HookEvent, HookServer};
use orbit_core::agent_hooks::{self, AskKind, Decision};
use orbit_core::{autonomy, copilot_hooks, opencode_hooks, WaitReason};
use orbit_host::approvals::{self, Approvals, AskId, AutoApprovedEntry, PendingAsk};
use orbit_host::notices::{Notice, NoticeKind};

use iced::widget::column;

use super::*;

/// Opções de uma pergunta que viram botões no cartão; com mais do que isso, abre a aba.
const MAX_CARD_OPTIONS: usize = 4;
/// Altura do pedido no cartão; o que passa disso aparece rolando.
const CARD_TEXT_HEIGHT: f32 = 150.0;
/// Linhas que cabem em [`CARD_TEXT_HEIGHT`] e letras de cada uma, por baixo: serve só para
/// avisar que há mais.
const CARD_LINES: usize = 8;
const CARD_LINE_CHARS: usize = 38;
/// O mesmo num cartão da Órbita, bem mais largo.
pub(super) const WIDE_LINE_CHARS: usize = 54;

#[derive(Default)]
pub(super) struct ApprovalState {
    /// Sobe quando a primeira aba de um agente com hooks abre.
    server: Option<HookServer>,
    /// Avisos ainda não vistos pela janela.
    events: Arc<Mutex<Vec<HookEvent>>>,
    pub(super) pending: Approvals,
    cards: OpenCard,
}

/// Qual cartão de pedido está aberto; os outros ficam numa linha.
#[derive(Debug, Default, PartialEq, Eq)]
struct OpenCard {
    /// O que a pessoa abriu, ou o que já estava aberto quando chegou outro pedido.
    open: Option<AskId>,
    /// O que ela recolheu: sozinho na tela, ele não volta a abrir.
    folded: Option<AskId>,
}

impl OpenCard {
    /// O cartão aberto entre os que estão na tela. Um pedido sozinho aparece aberto.
    fn among(&self, shown: &[AskId]) -> Option<AskId> {
        self.open.filter(|id| shown.contains(id)).or(match shown {
            [only] if self.folded != Some(*only) => Some(*only),
            _ => None,
        })
    }

    fn toggle(&mut self, id: AskId, shown: &[AskId]) {
        *self = if self.among(shown) == Some(id) {
            Self {
                open: None,
                folded: Some(id),
            }
        } else {
            Self {
                open: Some(id),
                folded: None,
            }
        };
    }

    /// Vai chegar outro pedido: o que a pessoa está lendo continua aberto.
    fn hold(&mut self, shown: &[AskId]) {
        self.open = self.among(shown);
    }
}

/// O pedido por extenso, como o cartão o mostra.
fn card_text(ask: &agent_hooks::Ask) -> &str {
    if ask.detail.is_empty() {
        &ask.summary
    } else {
        &ask.detail
    }
}

/// O texto passa da altura do cartão, e o fim dele só aparece rolando.
fn needs_scroll(text: &str, line_chars: usize) -> bool {
    text.lines()
        .map(|line| line.chars().count().div_ceil(line_chars).max(1))
        .sum::<usize>()
        > CARD_LINES
}

/// One click may only allow what the card shows whole. A question is answered, not allowed.
fn offers_approval(ask: &agent_hooks::Ask) -> bool {
    !ask.cut && ask.kind != AskKind::Question
}

/// O arquivo de uma edição ou o endereço de uma página: o trecho mostra o que muda, e esta linha, onde.
fn card_subject(ask: &agent_hooks::Ask) -> Option<&str> {
    let repeated = ask.detail.is_empty() || ask.detail.starts_with(&ask.summary);
    (ask.kind == AskKind::Tool && !repeated).then_some(ask.summary.as_str())
}

/// O pedido em poucas palavras, para a linha do cartão recolhido.
fn line_text(ask: &agent_hooks::Ask) -> String {
    let first = ask.summary.lines().find(|line| !line.trim().is_empty());
    match first {
        Some(line) if ask.kind != AskKind::Plan => truncate_single_line(line, 60),
        _ => agent_hooks::wants(ask),
    }
}

/// Opções que o cartão mostra como botões: só quando uma escolha responde ao pedido inteiro.
pub(super) fn card_options(ask: &agent_hooks::Ask) -> Option<&[agent_hooks::AskOption]> {
    match ask.questions.as_slice() {
        [one]
            if !one.multi_select
                && !one.options.is_empty()
                && one.options.len() <= MAX_CARD_OPTIONS =>
        {
            Some(&one.options)
        }
        _ => None,
    }
}

/// Tempo para o diálogo seguinte aparecer depois de uma tecla.
const AFTER_KEY: chrono::Duration = chrono::Duration::seconds(1);

/// A pessoa teclou no agente depois do pedido e a pergunta não está mais na tela dele.
fn answered_on_screen(
    since: DateTime<Utc>,
    input: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    asks_choice: bool,
) -> bool {
    !asks_choice && input.is_some_and(|at| at > since && now.signed_duration_since(at) >= AFTER_KEY)
}

impl OrbitApp {
    /// Acrescenta os hooks aos argumentos de uma aba do Claude e diz que variável ela precisa
    /// no ambiente. Sem hooks (opção desligada, Claude antigo), tudo fica como estava.
    pub(super) fn claude_hook_launch(
        &mut self,
        session_id: SessionId,
        binary: &Path,
        args: Vec<String>,
    ) -> (Vec<String>, Vec<(String, String)>) {
        if !self.config.usage.follow_agent
            || !agent_hooks::claude_supports_hooks(self.storage.config_dir(), binary)
        {
            return (args, Vec::new());
        }
        match self.hook_server() {
            Some(server) => (
                agent_hooks::with_hooks(args, server.port(), session_id),
                vec![(
                    agent_hooks::TOKEN_ENV.to_string(),
                    server.token().to_string(),
                )],
            ),
            None => (args, Vec::new()),
        }
    }

    /// Argumentos e ambiente que fazem uma aba do Copilot avisar o que está fazendo. Vazios
    /// quando não dá; aí o estado continua lido pela tela.
    pub(super) fn copilot_hook_launch(
        &mut self,
        session_id: SessionId,
        binary: &Path,
    ) -> (Vec<String>, Vec<(String, String)>) {
        let config_dir = self.storage.config_dir().to_path_buf();
        if !self.config.usage.follow_agent || !copilot_hooks::supported(&config_dir, binary) {
            return Default::default();
        }
        let Some(server) = self.hook_server() else {
            return Default::default();
        };
        match copilot_hooks::launch_args(&config_dir, server.port(), session_id) {
            Ok(args) => (args, copilot_hooks::launch_env(server.token())),
            Err(err) => {
                eprintln!("orbit: copilot hooks: {err}");
                Default::default()
            }
        }
    }

    /// O mesmo para o OpenCode, por um plugin. `env` é o ambiente que a aba já vai receber.
    pub(super) fn opencode_hook_launch(
        &mut self,
        session_id: SessionId,
        binary: &Path,
        env: &[(String, String)],
    ) -> (Vec<String>, Vec<(String, String)>) {
        if !self.config.usage.follow_agent {
            return Default::default();
        }
        let config_dir = self.storage.config_dir().to_path_buf();
        let Some(line) = opencode_hooks::supported(&config_dir, binary) else {
            return Default::default();
        };
        let Some(server) = self.hook_server() else {
            return Default::default();
        };
        let user = env
            .iter()
            .rev()
            .find(|(name, _)| name == opencode_hooks::CONFIG_ENV)
            .map(|(_, value)| value.clone())
            .or_else(|| std::env::var(opencode_hooks::CONFIG_ENV).ok());
        let (port, token) = (server.port(), server.token());
        match opencode_hooks::launch(&config_dir, line, port, token, session_id, user.as_deref()) {
            Ok(launch) => launch,
            Err(err) => {
                eprintln!("orbit: opencode plugin: {err}");
                Default::default()
            }
        }
    }

    fn hook_server(&mut self) -> Option<&HookServer> {
        if self.approvals.server.is_none() {
            let events = Arc::clone(&self.approvals.events);
            let wake = self.make_pty_waker();
            let requests = self.request_undo.link();
            self.approvals.server = HookServer::start(Arc::new(move |event| {
                // O agente só segue depois da resposta: dá tempo de guardar os arquivos.
                if let HookEvent::Prompt { session, text } = &event {
                    requests.begin_and_wait(*session, text);
                }
                if let Ok(mut events) = events.lock() {
                    events.push(event);
                }
                wake();
            }))
            .map_err(|err| eprintln!("orbit: agent hooks: {err}"))
            .ok();
        }
        self.approvals.server.as_ref()
    }

    /// Trata os avisos que chegaram e repassa os pedidos aos aparelhos conectados.
    pub(super) fn drain_agent_hooks(&mut self) -> Task<Message> {
        let events = match self.approvals.events.lock() {
            Ok(mut events) => std::mem::take(&mut *events),
            Err(_) => return Task::none(),
        };
        let mut messages = Vec::new();
        for event in events {
            messages.extend(self.apply_hook_event(event));
        }
        let devices = self.approval_devices();
        Task::batch(messages.iter().flat_map(|message| {
            devices.iter().map(|device| {
                self.remote
                    .send_task(device.clone(), message.clone())
                    .map(Message::Remote)
            })
        }))
    }

    /// Tira os pedidos já respondidos no terminal. O Claude Code nem sempre fecha a conexão do
    /// pedido nessa hora, e sem isso o cartão continua oferecendo Permitir depois do comando.
    pub(super) fn settle_answered_asks(&mut self) {
        let now = Utc::now();
        self.settle_terminal_asks(now);
        let Some(server) = &self.approvals.server else {
            return;
        };
        for pending in self.approvals.pending.iter() {
            let input = self
                .agent_trackers
                .get(&pending.session)
                .and_then(|t| t.last_input_at());
            if answered_on_screen(
                pending.since,
                input,
                now,
                self.agent_asks_choice(pending.session),
            ) {
                server.skip(pending.id);
            }
        }
    }

    /// O mesmo para os diálogos que só o terminal responde: ninguém avisa que foram respondidos.
    fn settle_terminal_asks(&mut self, now: DateTime<Utc>) {
        let answered: Vec<SessionId> = self
            .agent_trackers
            .iter()
            .filter(|(sid, tracker)| {
                tracker.typed_after_ask(now)
                    && self.approvals.pending.first_of(**sid).is_none()
                    && !self.agent_asks_choice(**sid)
            })
            .map(|(sid, _)| *sid)
            .collect();
        for session in answered {
            if let Some(tracker) = self.agent_trackers.get_mut(&session) {
                tracker.on_ask_resolved(now);
            }
            self.agent_status_changed(session);
        }
    }

    /// Aparelhos conectados que podem ver e responder pedidos: convidados não podem, nem um app
    /// do celular antigo, que não mostra o pedido inteiro.
    fn approval_devices(&self) -> Vec<String> {
        self.remote
            .proto
            .approval_devices()
            .filter(|device| self.remote.guest_grant(device).is_none())
            .cloned()
            .collect()
    }

    fn apply_hook_event(&mut self, event: HookEvent) -> Option<RemoteMessage> {
        let now = Utc::now();
        match event {
            HookEvent::Conversation { session, id } => {
                self.note_conversation(session, Some(id), None);
                None
            }
            HookEvent::Prompt { session, text } => {
                self.note_agent_topic(session, &text);
                self.agent_trackers.get_mut(&session)?.on_prompt(now);
                self.queue.stops.resumed(session);
                self.turns.prompt(session);
                self.remote.expect_notice(session);
                self.agent_status_changed(session);
                None
            }
            HookEvent::Finished { session, message } => {
                self.agent_trackers.get_mut(&session)?.on_finished(now);
                self.request_finished(session, true);
                self.queue_finished(session);
                self.agent_status_changed(session);
                self.notify_agent_wait(session, WaitReason::Finished, message.as_deref());
                self.note_done(session, message.as_deref(), false);
                self.approvals.pending.finished(session, message);
                None
            }
            HookEvent::Failed { session, message } => {
                self.agent_trackers.get_mut(&session)?.on_failed(now);
                self.request_finished(session, true);
                self.queue_failed(session, message.as_deref());
                self.agent_status_changed(session);
                self.notify_agent_wait(session, WaitReason::Quiet, message.as_deref());
                self.note_done(session, message.as_deref(), true);
                None
            }
            HookEvent::Waiting {
                session,
                reason,
                message,
            } => {
                self.agent_trackers.get_mut(&session)?.on_ask(reason, now);
                self.remote.expect_notice(session);
                self.agent_status_changed(session);
                self.notify_agent_wait(session, reason, message.as_deref());
                None
            }
            HookEvent::Answered { session } => {
                self.agent_trackers.get_mut(&session)?.on_ask_resolved(now);
                self.agent_status_changed(session);
                None
            }
            HookEvent::Asked { id, session, ask } => {
                if !self.agent_trackers.contains_key(&session) {
                    if let Some(server) = &self.approvals.server {
                        server.skip(id);
                    }
                    return None;
                }
                if let Some(decision) = autonomy::evaluate(&ask, &self.config.autonomy) {
                    if self.decide_ask(id, &decision) {
                        let tab = self.session_tab_title(session);
                        self.approvals
                            .pending
                            .record_auto_approved(AutoApprovedEntry {
                                session,
                                tab,
                                tool: ask.tool.clone(),
                                summary: ask.summary.clone(),
                                at: now,
                            });
                        return None;
                    }
                }
                let Some(tracker) = self.agent_trackers.get_mut(&session) else {
                    if let Some(server) = &self.approvals.server {
                        server.skip(id);
                    }
                    return None;
                };
                let reason = approvals::wait_reason(&ask);
                tracker.on_ask(reason, now);
                self.remote.expect_notice(session);
                self.agent_status_changed(session);
                self.notify_agent_wait(session, reason, Some(&ask.summary));
                let pending = PendingAsk {
                    id,
                    session,
                    ask,
                    since: now,
                };
                let message =
                    approvals::request_message(&pending, &self.session_tab_title(session));
                let shown = self.shown_asks();
                self.approvals.cards.hold(&shown);
                self.approvals.pending.add(pending);
                Some(message)
            }
            HookEvent::Settled { id } => {
                let session = self.approvals.pending.remove(id)?.session;
                if self.approvals.pending.first_of(session).is_none() {
                    if let Some(tracker) = self.agent_trackers.get_mut(&session) {
                        tracker.on_ask_resolved(now);
                    }
                    self.agent_status_changed(session);
                }
                Some(RemoteMessage::ApprovalResolved { id: id.to_string() })
            }
        }
    }

    fn agent_status_changed(&mut self, session: SessionId) {
        let status = self.agent_status(session);
        self.session_status
            .insert(session, status.description().to_string());
        self.api_publish_agent(session);
    }

    fn notify_agent_wait(&mut self, session: SessionId, reason: WaitReason, detail: Option<&str>) {
        let enabled = self.config.notify_agent_events && !self.session_in_view(session);
        let title = self.session_tab_title(session);
        let body = match detail {
            Some(detail) => format!("{title} · {}", truncate_single_line(detail, 120)),
            None => title,
        };
        if let Some(notification) =
            self.notifier
                .agent_wait(enabled, session, reason, body, Instant::now())
        {
            crate::notify::deliver(notification);
        }
    }

    /// O que dizer ao celular quando o agente passa a precisar da pessoa.
    pub(super) fn phone_notice(
        &self,
        session: SessionId,
        status: RemoteAgentStatus,
    ) -> Option<Notice> {
        let reason = self.agent_trackers.get(&session)?.wait_reason();
        let kind = NoticeKind::of(status, reason)?;
        let project = self
            .workspaces
            .iter()
            .find(|w| w.sessions.iter().any(|s| s.id == session))
            .map(|w| w.name.as_str())
            .unwrap_or_default();
        let host = self.remote.settings.identity.as_ref()?.id();
        Some(Notice::new(
            kind,
            host,
            session,
            &self.session_tab_title(session),
            project,
            self.approvals.pending.detail_of(session, kind),
        ))
    }

    /// Clique num botão de resposta. Logo depois de a lista mudar, o botão pode ser o de outro
    /// pedido: esse clique não conta.
    pub(super) fn click_decision(&mut self, id: AskId, decision: &Decision) {
        if self.approvals.pending.settled(Instant::now()) {
            self.decide_ask(id, decision);
        }
    }

    /// Entrega a resposta ao agente. O pedido some da tela quando o ouvinte confirma.
    pub(super) fn decide_ask(&mut self, id: AskId, decision: &Decision) -> bool {
        self.approvals
            .server
            .as_ref()
            .is_some_and(|server| server.answer(id, decision) == Answered::Sent)
    }

    /// Pedidos em aberto, para um aparelho que acabou de conectar.
    pub(super) fn pending_ask_messages(&self) -> Vec<RemoteMessage> {
        self.approvals
            .pending
            .iter()
            .map(|p| approvals::request_message(p, &self.session_tab_title(p.session)))
            .collect()
    }

    /// Pedidos com cartão no canto agora, na ordem da tela.
    fn shown_asks(&self) -> Vec<AskId> {
        self.notice_sessions()
            .into_iter()
            .take(NOTICE_CARD_LIMIT)
            .filter_map(|(session, _)| self.approvals.pending.first_of(session))
            .map(|ask| ask.id)
            .collect()
    }

    pub(super) fn open_ask_card(&self) -> Option<AskId> {
        self.approvals.cards.among(&self.shown_asks())
    }

    /// Abre um cartão e recolhe o que estava aberto, ou recolhe o próprio.
    pub(super) fn toggle_ask_card(&mut self, id: AskId) {
        // O segundo clique de um duplo clique já caiu no que mudou de lugar.
        if !self.approvals.pending.settled(Instant::now()) {
            return;
        }
        let shown = self.shown_asks();
        self.approvals.cards.toggle(id, &shown);
        self.approvals.pending.moved();
    }

    /// Pedido recolhido: uma linha que diz de quem é e o quê, sem botão de resposta, porque
    /// ninguém permite o que não viu inteiro.
    pub(super) fn view_ask_line<'a>(
        &'a self,
        pending: &'a PendingAsk,
        title: String,
    ) -> Element<'a, Message> {
        let tokens = self.active_tokens;
        let icon = self
            .session_active_agent(pending.session)
            .map_or(Icon::Agent, icons::agent_icon);
        let what = line_text(&pending.ask);
        let line = row![
            status_dot(tokens.warning, 6.0),
            icons::icon(icon, 14.0, tokens.text_secondary),
            text(truncate_single_line(&title, 22))
                .size(theme::type_scale::META)
                .font(tokens.font_medium())
                .color(tokens.text_primary)
                .wrapping(Wrapping::None),
            container(
                text(what)
                    .size(theme::type_scale::META)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted)
                    .wrapping(Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true),
            icons::icon(Icon::ChevronDown, 12.0, tokens.text_muted),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        button(line)
            .padding([9, 12])
            .width(Length::Fill)
            .style(theme::notice_card_line)
            .on_press(Message::ToggleAskCard(pending.id))
            .into()
    }

    /// Cartão de um pedido: o que o agente quer fazer e os botões para responder.
    pub(super) fn view_ask_card<'a>(
        &'a self,
        pending: &'a PendingAsk,
        title: String,
        workspace: Option<String>,
    ) -> Element<'a, Message> {
        let tokens = self.active_tokens;
        let ask = &pending.ask;
        let wants = agent_hooks::wants(ask);
        let subtitle = match workspace {
            Some(name) => format!("{wants} · {name}"),
            None => wants,
        };
        let icon = self
            .session_active_agent(pending.session)
            .map_or(Icon::Agent, icons::agent_icon);
        let header = row![
            container(icons::icon(icon, 16.0, tokens.warning))
                .center_x(Length::Fixed(32.0))
                .center_y(Length::Fixed(32.0))
                .style(theme::notice_card_badge),
            column![
                text(truncate_single_line(&title, 34))
                    .size(theme::type_scale::BODY)
                    .font(tokens.font_medium())
                    .color(tokens.text_primary)
                    .wrapping(Wrapping::None),
                text(truncate_single_line(&subtitle, 48))
                    .size(theme::type_scale::META)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted)
                    .wrapping(Wrapping::None),
            ]
            .spacing(2)
            .width(Length::Fill),
            button(icons::icon(Icon::ChevronUp, 12.0, tokens.text_muted))
                .padding([5, 5])
                .style(theme::icon_ghost_button)
                .on_press(Message::ToggleAskCard(pending.id)),
            button(icons::icon(Icon::Close, 12.0, tokens.text_muted))
                .padding([5, 5])
                .style(theme::icon_ghost_button)
                .on_press(Message::DismissAgentNotification(pending.session)),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        container(column![header, self.ask_body(pending, CARD_LINE_CHARS)].spacing(10))
            .padding([10, 12])
            .width(Length::Fill)
            .style(theme::notice_card)
            .into()
    }

    /// O pedido por extenso e os botões para responder, sem o cabeçalho: o cartão do canto e o da
    /// Órbita mostram o mesmo. `line_chars`: letras por linha na largura do cartão.
    pub(super) fn ask_body<'a>(
        &'a self,
        pending: &'a PendingAsk,
        line_chars: usize,
    ) -> Element<'a, Message> {
        let tokens = self.active_tokens;
        let ask = &pending.ask;
        let label = |value: String| {
            text(value)
                .size(theme::type_scale::META)
                .font(tokens.font_medium())
        };
        let shown = card_text(ask);
        let excerpt = text(shown)
            .size(theme::type_scale::META)
            .color(tokens.text_primary)
            .wrapping(Wrapping::WordOrGlyph)
            .width(Length::Fill);
        let scroll = |text| {
            scrollable(container(text).padding([8, 10]))
                .width(Length::Fill)
                .style(theme::subtle_scrollbar)
        };
        let excerpt: Element<'a, Message> = if ask.kind == AskKind::Tool {
            container(scroll(excerpt.font(crate::terminal::FONT_REGULAR)))
                .width(Length::Fill)
                .max_height(CARD_TEXT_HEIGHT)
                .style(theme::settings_section_card)
                .into()
        } else {
            container(scroll(excerpt.font(tokens.font_regular())))
                .max_height(CARD_TEXT_HEIGHT)
                .into()
        };

        let open = |name: &str| {
            button(label(name.to_string()))
                .padding([5, 12])
                .style(theme::secondary_button)
                .on_press(Message::FocusAgentNotification(pending.session))
        };
        let decide = |decision| Message::DecideAsk(pending.id, decision);
        let mut body = column![].spacing(10);
        if let Some(subject) = card_subject(ask) {
            body = body.push(
                text(subject)
                    .size(theme::type_scale::META)
                    .font(crate::terminal::FONT_REGULAR)
                    .color(tokens.text_secondary)
                    .wrapping(Wrapping::WordOrGlyph),
            );
        }
        body = body.push(excerpt);
        let hint = if ask.cut {
            Some(tr(
                "O pedido é maior do que cabe aqui. Veja inteiro na aba.",
            ))
        } else {
            needs_scroll(shown, line_chars).then(|| tr("Role para ver o pedido inteiro."))
        };
        body = body.push_maybe(hint.map(|hint| label(hint.to_string()).color(tokens.warning)));
        if ask.cut && ask.kind != AskKind::Question {
            // Ninguém permite o que não viu.
            body = body.push(
                row![
                    button(label(tr("Negar").to_string()))
                        .padding([5, 12])
                        .style(theme::secondary_button)
                        .on_press(decide(Decision::Deny(None))),
                    horizontal_space(),
                    open(tr("Responder na aba")),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        } else if offers_approval(ask) {
            let allow = if ask.kind == AskKind::Plan {
                tr("Aprovar")
            } else {
                tr("Permitir")
            };
            body = body.push(
                row![
                    open(tr("Abrir")),
                    horizontal_space(),
                    button(label(tr("Negar").to_string()))
                        .padding([5, 12])
                        .style(theme::secondary_button)
                        .on_press(decide(Decision::Deny(None))),
                    button(label(allow.to_string()))
                        .padding([5, 12])
                        .style(theme::primary_button)
                        .on_press(decide(Decision::Allow)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        } else if let Some(options) = card_options(ask) {
            // Num cartão largo, duas por linha.
            let columns = if line_chars > CARD_LINE_CHARS { 2 } else { 1 };
            for options in options.chunks(columns) {
                let mut line = row![].spacing(8);
                for option in options {
                    line = line.push(
                        button(label(option.label.clone()))
                            .padding([6, 12])
                            .width(Length::Fill)
                            .style(theme::secondary_button)
                            .on_press(decide(Decision::Answer(vec![option.label.clone()]))),
                    );
                }
                body = body.push(line);
            }
        } else {
            body = body.push(row![horizontal_space(), open(tr("Responder na aba"))]);
        }
        body.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn ask(tool: &str, input: Value) -> agent_hooks::Ask {
        let body = json!({"hook_event_name": "PermissionRequest", "tool_name": tool,
                          "tool_input": input});
        match agent_hooks::parse(&body) {
            Some(agent_hooks::Signal::Ask(ask)) => *ask,
            other => panic!("esperava um pedido, veio {other:?}"),
        }
    }

    #[test]
    fn a_request_answered_in_the_terminal_leaves_the_cards() {
        let since = Utc::now();
        let at = |s: i64| since + chrono::Duration::seconds(s);
        assert!(!answered_on_screen(since, None, at(60), false), "sem tecla");
        assert!(
            !answered_on_screen(since, Some(at(-1)), at(60), false),
            "a tecla é a do pedido que a pessoa mandou antes"
        );
        assert!(!answered_on_screen(since, Some(at(5)), at(60), true));
        assert!(!answered_on_screen(since, Some(at(5)), at(5), false));
        assert!(answered_on_screen(since, Some(at(5)), at(6), false));
    }

    #[test]
    fn one_card_is_open_at_a_time_and_a_lone_request_opens_by_itself() {
        let [a, b, c] = [1, 2, 3].map(AskId::from_u128);
        let mut cards = OpenCard::default();
        assert_eq!(cards.among(&[a]), Some(a));
        // Chega outro: o que estava sendo lido continua aberto, e o novo fica numa linha.
        cards.hold(&[a]);
        assert_eq!(cards.among(&[a, b, c]), Some(a));
        cards.toggle(b, &[a, b, c]);
        assert_eq!(cards.among(&[a, b, c]), Some(b));
        // Respondido o aberto, os outros esperam a escolha; o último abre sozinho.
        assert_eq!(cards.among(&[a, c]), None);
        assert_eq!(cards.among(&[c]), Some(c));
        // Recolhido pela pessoa, não volta a abrir.
        cards.toggle(c, &[c]);
        assert_eq!(cards.among(&[c]), None);
        cards.toggle(c, &[c]);
        assert_eq!(cards.among(&[c]), Some(c));
    }

    #[test]
    fn a_folded_card_says_what_is_asked_in_one_line() {
        let bash = ask("Bash", json!({"command": "\nnpm test\nnpm run build"}));
        assert_eq!(line_text(&bash), "npm test");
        let edit = ask("Write", json!({"file_path": "/tmp/a.txt", "content": "oi"}));
        assert_eq!(line_text(&edit), "/tmp/a.txt");
        let plan = ask("ExitPlanMode", json!({"plan": "# Plano\n1. Criar"}));
        assert_eq!(line_text(&plan), agent_hooks::wants(&plan));
    }

    #[test]
    fn the_card_has_the_whole_request_and_says_when_it_scrolls() {
        let short = ask("Bash", json!({"command": "npm test"}));
        assert_eq!(card_text(&short), "npm test");
        assert!(!needs_scroll(card_text(&short), CARD_LINE_CHARS));
        // A última linha é a que importa, e ela está lá.
        let lines = (1..=20).map(|n| n.to_string()).collect::<Vec<_>>();
        let long = ask("Bash", json!({"command": lines.join("\n")}));
        assert!(card_text(&long).ends_with("\n20") && !long.cut);
        assert!(needs_scroll(card_text(&long), CARD_LINE_CHARS));
        assert!(needs_scroll(&"x".repeat(1_000), CARD_LINE_CHARS));
    }

    #[test]
    fn a_multi_line_command_is_shown_whole_before_it_can_be_allowed() {
        let command = "cargo build\ncargo test\nrm -rf target/release";
        let bash = ask("Bash", json!({ "command": command }));
        assert_eq!(card_text(&bash), command, "every line is on the card");
        assert!(offers_approval(&bash));
    }

    #[test]
    fn a_cut_request_cannot_be_allowed() {
        let bash = ask("Bash", json!({"command": "echo safe\n".repeat(20_000)}));
        assert!(bash.cut, "the request is larger than the card holds");
        assert!(!offers_approval(&bash));
    }

    #[test]
    fn an_edit_says_which_file_and_a_command_is_not_repeated() {
        let edit = ask("Write", json!({"file_path": "/tmp/a.txt", "content": "oi"}));
        assert_eq!(card_subject(&edit), Some("/tmp/a.txt"));
        assert_eq!(card_text(&edit), "+ oi");
        assert_eq!(
            card_subject(&ask("Bash", json!({"command": "ls\npwd"}))),
            None
        );
        assert_eq!(card_subject(&ask("WebSearch", json!({"query": "x"}))), None);
    }

    #[test]
    fn only_a_single_choice_becomes_buttons() {
        let options = |n: usize| -> Vec<Value> {
            (0..n).map(|i| json!({"label": format!("o{i}")})).collect()
        };
        let question = |n: usize, multi: bool| json!({"question": "Qual?", "multiSelect": multi, "options": options(n)});
        let one = ask(
            "AskUserQuestion",
            json!({"questions": [question(3, false)]}),
        );
        assert_eq!(card_options(&one).map(<[_]>::len), Some(3));
        for other in [
            json!([question(3, true)]),
            json!([question(MAX_CARD_OPTIONS + 1, false)]),
            json!([question(0, false)]),
            json!([question(2, false), question(2, false)]),
        ] {
            assert!(card_options(&ask("AskUserQuestion", json!({ "questions": other }))).is_none());
        }
    }
}
