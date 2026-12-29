//! Enquanto você estava fora: na volta, uma aba com quem espera você, o que terminou e o gasto do
//! período.
//!
//! Estar fora é passar [`AWAY_AFTER`] sem tecla, clique, rolagem nem mouse no Orbit, com a janela
//! em foco ou não. A aba só abre se algo aconteceu nesse tempo; pela paleta, o último resumo volta.

use super::*;
use iced::widget::{column, Row};
use orbit_core::agent_hooks::{Ask, AskKind, Decision};
use orbit_core::request_undo::{self as store, UndoRepo};

/// Ausência que merece um resumo. Trocar de janela por menos que isso não mostra nada.
const AWAY_AFTER: chrono::Duration = chrono::Duration::seconds(15 * 60);
/// O gasto é lido de tempos em tempos: a leitura que chega logo depois da volta ainda é de antes.
const COST_LAG: chrono::Duration = chrono::Duration::seconds(10);
/// Distância entre o aviso de que o agente terminou e a foto dos arquivos daquele pedido.
const SNAPSHOT_LAG: chrono::Duration = chrono::Duration::seconds(120);
/// Pedidos terminados na tela.
const DONE_ROWS: usize = 30;
/// Guardados na memória, de todas as abas.
const LOG_LIMIT: usize = 200;
const PAGE_WIDTH: f32 = 860.0;
/// Com menos que isso, os números vão em duas linhas.
const FOUR_ACROSS: f32 = 640.0;
/// Pedido curto o bastante para caber na linha, com os botões ao lado.
const INLINE_CHARS: usize = 64;
const INLINE_LABELS: usize = 30;
const ANSWER_CHARS: usize = 150;

#[derive(Debug, Clone)]
pub enum Msg {
    Returned(Back),
    Changes(u64, Vec<Change>),
    Jump(SessionId),
    /// Abre a área de Git na pasta do agente.
    Review(SessionId),
    Close,
    Set(bool),
}

/// A pessoa voltou.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Back {
    /// Último sinal dela antes de sair.
    left: DateTime<Utc>,
    /// A janela não perdeu o foco: a aba ativa pode ter ficado à vista.
    stayed: bool,
}

/// Sinais de que há alguém usando o Orbit.
struct Presence {
    last: Option<DateTime<Utc>>,
    focused: bool,
    /// O foco não saiu desde o último sinal.
    stayed: bool,
    pointer: Option<iced::Point>,
}

/// Fora do estado do app porque quem ouve os eventos é uma função solta: assim o mouse não manda
/// uma mensagem a cada movimento.
static PRESENCE: Mutex<Presence> = Mutex::new(Presence::new());

impl Presence {
    const fn new() -> Self {
        Self {
            last: None,
            focused: true,
            stayed: true,
            pointer: None,
        }
    }

    /// Anota o evento. Devolve a ausência quando ele é o primeiro sinal depois de uma.
    fn see(&mut self, event: &Event, now: DateTime<Utc>) -> Option<Back> {
        let here = match event {
            Event::Keyboard(keyboard::Event::KeyPressed { .. })
            | Event::Mouse(
                iced::mouse::Event::ButtonPressed(_) | iced::mouse::Event::WheelScrolled { .. },
            ) => true,
            // Passar o mouse por cima com outro programa em foco não é voltar, e o sistema repete
            // a posição de um mouse parado.
            Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
                self.pointer.replace(*position) != Some(*position) && self.focused
            }
            Event::Window(window::Event::Focused) => {
                self.focused = true;
                true
            }
            // A tela que se bloqueia sozinha também tira o foco: não é sinal de ninguém.
            Event::Window(window::Event::Unfocused) => {
                self.focused = false;
                self.stayed = false;
                false
            }
            _ => false,
        };
        if !here {
            return None;
        }
        let stayed = std::mem::replace(&mut self.stayed, self.focused);
        let left = self.last.replace(now)?;
        (now - left >= AWAY_AFTER).then_some(Back { left, stayed })
    }
}

fn last_seen() -> Option<DateTime<Utc>> {
    PRESENCE.lock().ok()?.last
}

pub(super) fn listen_presence(
    event: Event,
    _status: event::Status,
    _window: window::Id,
) -> Option<Message> {
    let back = PRESENCE.lock().ok()?.see(&event, Utc::now())?;
    Some(Message::Away(Msg::Returned(back)))
}

/// Esc fecha o resumo, quando ele é o que está na tela.
pub(super) fn listen_escape(
    event: Event,
    _status: event::Status,
    _window: window::Id,
) -> Option<Message> {
    match event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Escape),
            ..
        }) => Some(Message::Away(Msg::Close)),
        _ => None,
    }
}

/// Um pedido que acabou.
#[derive(Debug, Clone, PartialEq)]
struct Done {
    at: DateTime<Utc>,
    sid: SessionId,
    /// O nome da aba e o do projeto naquela hora: a aba pode fechar depois.
    name: String,
    project: String,
    /// A resposta, ou o erro.
    text: String,
    failed: bool,
}

/// O que um pedido mudou nos arquivos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    sid: SessionId,
    at: DateTime<Utc>,
    root: PathBuf,
    /// Caminho, linhas a mais e linhas a menos.
    files: Vec<(String, usize, usize)>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Lines {
    files: usize,
    added: usize,
    removed: usize,
}

impl Lines {
    /// "6 arquivos, +180 −41".
    fn label(self) -> String {
        let files = match self.files {
            1 => tr("1 arquivo").to_string(),
            n => trf("{count} arquivos", &[("count", &n)]),
        };
        format!("{files}, {}", self.signed())
    }

    fn signed(self) -> String {
        format!("+{} −{}", self.added, self.removed)
    }
}

/// Soma sem contar duas vezes o arquivo que dois agentes viram mudar na mesma pasta: cada um
/// guarda a própria foto, com o que o outro fez.
fn total_lines(changes: &[Change]) -> Lines {
    let mut by_agent: HashMap<(&Path, &str, SessionId), (usize, usize)> = HashMap::new();
    for change in changes {
        for (path, added, removed) in &change.files {
            let sum = by_agent
                .entry((change.root.as_path(), path.as_str(), change.sid))
                .or_default();
            sum.0 += added;
            sum.1 += removed;
        }
    }
    let mut by_file: HashMap<(&Path, &str), (usize, usize)> = HashMap::new();
    for ((root, path, _), lines) in by_agent {
        let most = by_file.entry((root, path)).or_default();
        *most = (*most).max(lines);
    }
    by_file
        .values()
        .fold(Lines::default(), |sum, (a, r)| Lines {
            files: sum.files + 1,
            added: sum.added + a,
            removed: sum.removed + r,
        })
}

/// A qual dos pedidos terminados pertence cada mudança: o mais próximo da mesma aba.
fn lines_by_done(done: &[Done], changes: &[Change]) -> HashMap<usize, Lines> {
    let mut lines: HashMap<usize, Lines> = HashMap::new();
    for change in changes {
        let nearest = done
            .iter()
            .enumerate()
            .filter(|(_, d)| d.sid == change.sid)
            .map(|(i, d)| ((d.at - change.at).abs(), i))
            .min()
            .filter(|(gap, _)| *gap <= SNAPSHOT_LAG);
        if let Some((_, i)) = nearest {
            let sum = lines.entry(i).or_default();
            for (_, added, removed) in &change.files {
                sum.files += 1;
                sum.added += added;
                sum.removed += removed;
            }
        }
    }
    lines
}

/// Quanto o valor de uma aba subiu desde `from`.
fn spent_since(samples: &[(DateTime<Utc>, f64)], from: DateTime<Utc>) -> f64 {
    let before = samples
        .iter()
        .rev()
        .find(|(at, _)| *at <= from)
        .map_or(0.0, |(_, cost)| *cost);
    let now = samples.last().map_or(0.0, |(_, cost)| *cost);
    (now - before).max(0.0)
}

struct Summary {
    from: DateTime<Utc>,
    until: DateTime<Utc>,
    /// Do mais novo ao mais antigo.
    done: Vec<Done>,
    changes: Vec<Change>,
    spent: f64,
    /// Para onde voltar ao fechar.
    back: Place,
}

/// A aba que estava na tela; a de um Orbit Server fica por cima da local.
#[derive(Debug, Clone, Copy, Default)]
struct Place {
    tab: Option<TabId>,
    remote: Option<SessionId>,
}

#[derive(Default)]
pub(super) struct AwayState {
    log: Vec<Done>,
    costs: HashMap<SessionId, Vec<(DateTime<Utc>, f64)>>,
    summary: Option<Summary>,
    /// Descarta a leitura de arquivos de um resumo anterior.
    ticket: u64,
}

impl AwayState {
    /// Parte do gasto salvo: o que já estava lá ao abrir o Orbit não é da ausência.
    pub(super) fn restored(history: &UsageHistory) -> Self {
        let now = Utc::now();
        let tabs: HashSet<SessionId> = history.records.iter().map(|r| r.tab).collect();
        Self {
            costs: tabs
                .into_iter()
                .filter_map(|tab| Some((tab, vec![(now, history.tab_cost(tab)?.0)])))
                .collect(),
            ..Self::default()
        }
    }

    /// Esquece o que é de antes de `floor`; do gasto fica o último valor de antes.
    fn prune(&mut self, floor: DateTime<Utc>) {
        self.log.retain(|d| d.at >= floor);
        let extra = self.log.len().saturating_sub(LOG_LIMIT);
        self.log.drain(..extra);
        for samples in self.costs.values_mut() {
            let old = samples.iter().filter(|(at, _)| *at <= floor).count();
            samples.drain(..old.saturating_sub(1));
        }
    }
}

/// "47 minutos", "2 h 10 min".
fn length_label(length: chrono::Duration) -> String {
    match length.num_minutes().max(0) {
        1 => tr("1 minuto").to_string(),
        n @ 0..=59 => trf("{count} minutos", &[("count", &n)]),
        n => format!("{} h {:02} min", n / 60, n % 60),
    }
}

/// "14:05", com a data quando não é do mesmo dia da volta.
fn clock(at: DateTime<Utc>, until: DateTime<Utc>) -> String {
    let (at, until) = (
        at.with_timezone(&chrono::Local),
        until.with_timezone(&chrono::Local),
    );
    let format = match at.date_naive() == until.date_naive() {
        true => "%H:%M",
        false => tr("%d/%m %H:%M"),
    };
    at.format(format).to_string()
}

/// As respostas que cabem ao lado do pedido, quando ele está inteiro na linha.
fn inline_answers(ask: &Ask) -> Option<Vec<(String, Decision)>> {
    if ask.cut {
        return None;
    }
    match ask.kind {
        AskKind::Tool => {
            let short = ask.summary_is_all()
                && !ask.summary.contains('\n')
                && ask.summary.chars().count() <= INLINE_CHARS;
            short.then(|| {
                vec![
                    (tr("Negar").to_string(), Decision::Deny(None)),
                    (tr("Permitir").to_string(), Decision::Allow),
                ]
            })
        }
        AskKind::Question => {
            let options = approvals::card_options(ask)?;
            let letters: usize = options.iter().map(|o| o.label.chars().count()).sum();
            (letters <= INLINE_LABELS).then(|| {
                options
                    .iter()
                    .map(|o| (o.label.clone(), Decision::Answer(vec![o.label.clone()])))
                    .collect()
            })
        }
        AskKind::Plan => None,
    }
}

/// O que os pedidos do período mudaram, lido das fotos do Desfazer pedido.
fn read_changes(
    base: &Path,
    tabs: Vec<(SessionId, PathBuf)>,
    from: DateTime<Utc>,
    until: DateTime<Utc>,
) -> Vec<Change> {
    let sids: HashSet<SessionId> = tabs.iter().map(|(sid, _)| *sid).collect();
    let folders: HashSet<PathBuf> = tabs.into_iter().map(|(_, cwd)| cwd).collect();
    let mut seen = HashSet::new();
    let mut changes = Vec::new();
    for cwd in folders {
        let Ok(repo) = UndoRepo::open(base, &cwd) else {
            continue;
        };
        // Duas abas em pastas do mesmo repositório.
        if !seen.insert(repo.root().to_path_buf()) {
            continue;
        }
        for entry in repo.list().unwrap_or_default() {
            let record = entry.record;
            let Some(after) = record.after.as_ref() else {
                continue;
            };
            let in_period = after.at >= from && after.at <= until + SNAPSHOT_LAG;
            if !in_period
                || entry.undone
                || record.undo_of.is_some()
                || !sids.contains(&record.session)
            {
                continue;
            }
            changes.push(Change {
                sid: record.session,
                at: after.at,
                root: repo.root().to_path_buf(),
                files: repo
                    .compare(&record.before, after)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|f| (f.path, f.added, f.removed))
                    .collect(),
            });
        }
    }
    changes
}

impl OrbitApp {
    pub(super) fn away_shown(&self) -> bool {
        self.remote_tabs.active.is_none() && self.tool_tab_active(ToolTabKind::Away)
    }

    /// O agente terminou o pedido, ou parou com um erro.
    pub(super) fn note_done(&mut self, sid: SessionId, text: Option<&str>, failed: bool) {
        let now = Utc::now();
        let project = self
            .workspaces
            .iter()
            .find(|w| w.session(sid).is_some())
            .map(|w| w.name.clone())
            .unwrap_or_default();
        self.away.log.push(Done {
            at: now,
            sid,
            name: self.session_tab_title(sid),
            project,
            text: text
                .map(|t| agent_map::plain_answer(t, ANSWER_CHARS))
                .unwrap_or_default(),
            failed,
        });
        self.away.prune(self.away_floor(now));
    }

    /// Nada de antes disto entra num resumo.
    fn away_floor(&self, now: DateTime<Utc>) -> DateTime<Utc> {
        let seen = last_seen().unwrap_or(now);
        match &self.away.summary {
            Some(summary) if self.away_shown() => seen.min(summary.from),
            _ => seen,
        }
    }

    /// Guarda quanto cada aba já gastou, depois de uma leitura de uso.
    pub(super) fn note_costs(&mut self) {
        let now = Utc::now();
        let tabs: HashSet<SessionId> = self.agent_trackers.keys().copied().collect();
        self.away.costs.retain(|sid, _| tabs.contains(sid));
        for sid in tabs {
            let Some((cost, _)) = self.usage_history.tab_cost(sid) else {
                continue;
            };
            let samples = self.away.costs.entry(sid).or_default();
            if samples.last().is_none_or(|(_, last)| *last != cost) {
                samples.push((now, cost));
            }
        }
        let recent = self
            .away
            .summary
            .as_ref()
            .filter(|s| now - s.until <= COST_LAG)
            .map(|s| s.from);
        if let Some(from) = recent {
            let spent = self.spent_away(from);
            if let Some(summary) = self.away.summary.as_mut() {
                summary.spent = spent;
            }
        } else {
            self.away.prune(self.away_floor(now));
        }
    }

    /// Só de quem paga por uso: na assinatura o valor não é cobrado.
    fn spent_away(&self, from: DateTime<Utc>) -> f64 {
        self.away
            .costs
            .iter()
            .filter(|(sid, _)| self.map_cost(**sid).is_some())
            .map(|(_, samples)| spent_since(samples, from))
            .sum()
    }

    pub(super) fn handle_away(&mut self, msg: Msg) -> Task<Message> {
        match msg {
            Msg::Returned(back) => return self.back_from_away(back),
            Msg::Changes(ticket, changes) => {
                if let Some(summary) = self.away.summary.as_mut() {
                    if ticket == self.away.ticket {
                        summary.changes = changes;
                    }
                }
            }
            Msg::Jump(sid) => self.focus_session_anywhere(sid),
            Msg::Review(sid) => {
                self.focus_session_anywhere(sid);
                return self.execute_command(Command::OpenGitArea);
            }
            Msg::Close => self.close_away(),
            Msg::Set(on) => {
                if self.config.away_summary != on {
                    self.config.away_summary = on;
                    self.persist_config();
                }
            }
        }
        Task::none()
    }

    fn back_from_away(&mut self, back: Back) -> Task<Message> {
        if !self.config.away_summary {
            return Task::none();
        }
        let shown = self.away_shown();
        // Saiu de novo com o resumo na tela: ele cresce, em vez de perder o começo.
        let from = match &self.away.summary {
            Some(summary) if shown => summary.from,
            _ => back.left,
        };
        let watched = back.stayed.then(|| self.active_session_id()).flatten();
        let news = |sid: SessionId, at: DateTime<Utc>| at >= from && Some(sid) != watched;
        let happened = self.away.log.iter().any(|d| news(d.sid, d.at))
            || self.agent_inbox_entries().iter().any(|e| {
                e.look.needs_you() && e.waiting_since.is_some_and(|at| news(e.session_id, at))
            });
        if !happened {
            return Task::none();
        }
        let until = Utc::now();
        let mut done: Vec<Done> = self
            .away
            .log
            .iter()
            .filter(|d| d.at >= from)
            .cloned()
            .collect();
        done.reverse();
        let current = self.away_place();
        let previous = self.away.summary.take();
        self.away.summary = Some(Summary {
            from,
            until,
            done,
            spent: self.spent_away(from),
            back: match &previous {
                Some(summary) if shown => summary.back,
                _ => current,
            },
            changes: previous
                .filter(|_| shown)
                .map(|s| s.changes)
                .unwrap_or_default(),
        });
        // Com uma janela aberta por cima, a aba espera atrás: nada some da frente de quem estava
        // no meio de alguma coisa.
        let busy = self.input_overlay_active() && !self.composer_active();
        self.block_notice = None;
        self.open_shared_tool_tab(ToolTabKind::Away);
        if busy && !shown {
            self.go_back_to(current);
        }
        self.approvals.pending.moved();
        self.sync_terminal_focus();
        self.load_away_changes(from, until)
    }

    fn load_away_changes(&mut self, from: DateTime<Utc>, until: DateTime<Utc>) -> Task<Message> {
        let tabs: Vec<(SessionId, PathBuf)> = self
            .workspaces
            .iter()
            .flat_map(|w| &w.sessions)
            .filter(|s| s.agent_kind.is_some())
            .map(|s| (s.id, s.cwd.clone()))
            .collect();
        if !self.config.request_undo || tabs.is_empty() {
            return Task::none();
        }
        self.away.ticket += 1;
        let ticket = self.away.ticket;
        let base = store::undo_dir(self.storage.config_dir());
        Task::perform(
            git_panel::run_blocking(move || read_changes(&base, tabs, from, until)),
            move |read| Message::Away(Msg::Changes(ticket, read.unwrap_or_default())),
        )
    }

    /// Pela paleta: o último resumo, com a janela ainda aberta.
    pub(super) fn open_away_summary(&mut self) {
        if self.away.summary.is_none() {
            self.block_notice = Some(
                tr("Ainda não há resumo: ele aparece quando você volta depois de 15 minutos.")
                    .to_string(),
            );
            return;
        }
        if !self.away_shown() {
            let current = self.away_place();
            if let Some(summary) = self.away.summary.as_mut() {
                summary.back = current;
            }
        }
        self.block_notice = None;
        self.open_shared_tool_tab(ToolTabKind::Away);
        self.approvals.pending.moved();
        self.sync_terminal_focus();
    }

    fn away_place(&self) -> Place {
        Place {
            tab: self.active_tab().map(|t| t.id),
            remote: self.remote_tabs.active,
        }
    }

    fn go_back_to(&mut self, place: Place) {
        if let (Some(tab), Some(tabs)) = (place.tab, self.active_tabs_mut()) {
            tabs.select_tab(tab);
        }
        self.remote_tabs.active = place.remote.filter(|id| self.remote_tabs.owns_tab(*id));
    }

    /// Fecha a aba e volta para a de antes.
    fn close_away(&mut self) {
        if !self.away_shown() {
            return;
        }
        let back = self.away.summary.as_ref().map(|s| s.back);
        if let Some(tabs) = self.active_tabs_mut() {
            if let Some(id) = tabs.active_tab().map(|t| t.id) {
                tabs.close_tab(id);
            }
        }
        self.go_back_to(back.unwrap_or_default());
        self.acknowledge_focused_agent();
        self.sync_terminal_focus();
    }

    pub(super) fn view_away(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let now = Utc::now();
        let muted = |value: String| {
            ui_text(value, tokens)
                .size(type_scale::META)
                .color(tokens.text_muted)
        };
        let Some(summary) = &self.away.summary else {
            return container(muted(
                tr("O resumo aparece aqui quando você volta depois de 15 minutos.").to_string(),
            ))
            .center(Length::Fill)
            .into();
        };
        let waiting: Vec<_> = self
            .agent_inbox_entries()
            .into_iter()
            .filter(|e| e.look.needs_you())
            .collect();

        let header = row![
            column![
                ui_text(tr("Enquanto você estava fora"), tokens)
                    .size(type_scale::CODE)
                    .font(tokens.font_semibold())
                    .color(tokens.text_primary),
                muted(trf(
                    "{length}, das {from} às {until}",
                    &[
                        ("length", &length_label(summary.until - summary.from)),
                        ("from", &clock(summary.from, summary.until)),
                        ("until", &clock(summary.until, summary.until)),
                    ]
                )),
            ]
            .spacing(4)
            .width(Length::Fill),
            button(
                row![
                    text(tr("Fechar"))
                        .size(type_scale::META)
                        .font(tokens.font_medium()),
                    muted("Esc".to_string()),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([6, 12])
            .style(theme::secondary_button)
            .on_press(Message::Away(Msg::Close)),
        ]
        .align_y(Alignment::Center);

        let finished = summary.done.iter().filter(|d| !d.failed).count();
        let mut stats = vec![
            self.away_stat(
                waiting.len().to_string(),
                match waiting.len() {
                    0 => tokens.text_primary,
                    _ => tokens.warning,
                },
                match waiting.len() {
                    1 => tr("espera você").to_string(),
                    _ => tr("esperam você").to_string(),
                },
            ),
            self.away_stat(
                finished.to_string(),
                match finished {
                    0 => tokens.text_primary,
                    _ => tokens.success,
                },
                match finished {
                    1 => tr("pedido pronto").to_string(),
                    _ => tr("pedidos prontos").to_string(),
                },
            ),
        ];
        let total = total_lines(&summary.changes);
        if total.files > 0 {
            stats.push(self.away_stat(
                total.signed(),
                tokens.text_primary,
                match total.files {
                    1 => tr("linhas em 1 arquivo").to_string(),
                    n => trf("linhas em {count} arquivos", &[("count", &n)]),
                },
            ));
        }
        // Menos que isso apareceria como zero.
        if summary.spent >= 0.005 {
            stats.push(self.away_stat(
                costs_panel::usd(summary.spent),
                tokens.text_primary,
                tr("gastos").to_string(),
            ));
        }
        let across = match self.side_layout().main < FOUR_ACROSS {
            true => 2,
            false => stats.len(),
        };
        let mut numbers = Column::new().spacing(10);
        let mut stats = stats.into_iter().peekable();
        while stats.peek().is_some() {
            numbers = numbers.push(Row::with_children(stats.by_ref().take(across)).spacing(10));
        }

        let mut rows: Vec<Element<'_, Message>> = Vec::new();
        for entry in &waiting {
            rows.push(self.view_away_waiting(entry, summary, now));
        }
        let lines = lines_by_done(&summary.done, &summary.changes);
        let still_stopped = |d: &Done| d.failed && waiting.iter().any(|e| e.session_id == d.sid);
        let shown: Vec<_> = summary
            .done
            .iter()
            .enumerate()
            .filter(|(_, d)| !still_stopped(d))
            .collect();
        let hidden = shown.len().saturating_sub(DONE_ROWS);
        for (i, done) in shown.into_iter().take(DONE_ROWS) {
            rows.push(self.view_away_done(done, lines.get(&i).copied(), summary.until));
        }
        if rows.is_empty() {
            rows.push(muted(tr("Nada mais espera você.").to_string()).into());
        }
        let mut list = Column::new();
        for (i, line) in rows.into_iter().enumerate() {
            if i > 0 {
                list = list.push(horizontal_rule(1).style(theme::hairline_rule));
            }
            list = list.push(container(line).padding([13, 0]));
        }
        if hidden > 0 {
            list = list.push(horizontal_rule(1).style(theme::hairline_rule));
            list = list.push(
                container(muted(trf(
                    "E mais {count} pedidos prontos",
                    &[("count", &hidden)],
                )))
                .padding([13, 0]),
            );
        }
        let page = column![
            header,
            numbers,
            container(list)
                .padding([4, 20])
                .width(Length::Fill)
                .style(theme::agent_map_card(tokens.border_subtle)),
            muted(
                tr("Aparece depois de 15 minutos longe do Orbit, só se algo aconteceu. Desligue em Configurações > Notificações.")
                    .to_string()
            ),
        ]
        .spacing(18)
        .max_width(PAGE_WIDTH);
        scrollable(container(page).center_x(Length::Fill).padding([36, 24]))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::subtle_scrollbar)
            .into()
    }

    fn away_stat<'a>(&self, value: String, color: Color, label: String) -> Element<'a, Message> {
        let tokens = self.active_tokens;
        container(
            column![
                ui_text(value, tokens)
                    .size(type_scale::CODE)
                    .font(tokens.font_semibold())
                    .color(color)
                    .wrapping(Wrapping::None),
                ui_text(label, tokens)
                    .size(type_scale::META)
                    .color(tokens.text_muted),
            ]
            .spacing(4),
        )
        .padding([12, 16])
        .width(Length::Fill)
        .style(theme::agent_map_card(tokens.border_subtle))
        .into()
    }

    fn view_away_waiting(
        &self,
        entry: &agent_inbox::InboxEntry,
        summary: &Summary,
        now: DateTime<Utc>,
    ) -> Element<'_, Message> {
        let sid = entry.session_id;
        let name = truncate_single_line(&self.session_tab_title(sid), 60);
        let project = self
            .workspaces
            .iter()
            .find(|w| w.session(sid).is_some())
            .map_or("", |w| w.name.as_str());
        let detail = format!(
            "{project} · {}",
            match agent_inbox::waited_label(entry.waiting_since, now) {
                waited if waited.is_empty() => tr("parou agora").to_string(),
                waited => trf("parado{waited}", &[("waited", &waited)]),
            }
        );
        let time = entry.waiting_since.map(|at| clock(at, summary.until));
        let time = time.unwrap_or_default();
        let color = self.active_tokens.warning;
        let ask = self
            .approvals
            .pending
            .first_of(sid)
            .filter(|_| entry.prompt.is_none());
        let Some(pending) = ask else {
            // Senha, erro, ou um agente que não manda o pedido ao Orbit: só na aba dele.
            let error = summary.done.iter().find(|d| d.failed && d.sid == sid);
            let (title, color, text) = match error {
                Some(done) => (
                    trf("{name} parou com um erro", &[("name", &name)]),
                    self.active_tokens.danger,
                    done.text.clone(),
                ),
                None => (
                    trf("{name} espera você", &[("name", &name)]),
                    color,
                    entry
                        .prompt
                        .map(|p| trf("Pedido de {kind}", &[("kind", &tr(p.label()))]))
                        .unwrap_or_default(),
                ),
            };
            let open = away_button(
                tr("Responder na aba"),
                Message::Away(Msg::Jump(sid)),
                false,
                self.active_tokens,
            );
            return self.away_row(time, color, title, detail, text, vec![open], None);
        };
        let ask = &pending.ask;
        let answers = inline_answers(ask);
        let (title, code) = match (ask.kind, answers.is_some()) {
            (AskKind::Question, true) => (
                trf(
                    "{name} perguntou: {question}",
                    &[("name", &name), ("question", &ask.questions[0].question)],
                ),
                None,
            ),
            (_, whole) => (
                format!("{name} {}", orbit_core::agent_hooks::wants(ask)),
                whole.then(|| ask.summary.as_str()),
            ),
        };
        let below = match (&answers, code) {
            (Some(_), Some(code)) => Some(
                text(code)
                    .size(type_scale::META)
                    .font(crate::terminal::FONT_REGULAR)
                    .color(self.active_tokens.text_primary)
                    .wrapping(Wrapping::WordOrGlyph)
                    .into(),
            ),
            (Some(_), None) => None,
            (None, _) => Some(self.ask_body(pending, approvals::WIDE_LINE_CHARS)),
        };
        let actions = answers
            .unwrap_or_default()
            .into_iter()
            .map(|(label, decision)| {
                let primary = decision == Decision::Allow;
                away_button(
                    &label,
                    Message::DecideAsk(pending.id, decision),
                    primary,
                    self.active_tokens,
                )
            })
            .collect();
        self.away_row(time, color, title, detail, String::new(), actions, below)
    }

    fn view_away_done<'a>(
        &'a self,
        done: &'a Done,
        lines: Option<Lines>,
        until: DateTime<Utc>,
    ) -> Element<'a, Message> {
        let tokens = self.active_tokens;
        let name = truncate_single_line(&done.name, 60);
        let (title, color) = match done.failed {
            true => (
                trf("{name} parou com um erro", &[("name", &name)]),
                tokens.danger,
            ),
            false => (trf("{name} terminou", &[("name", &name)]), tokens.success),
        };
        let detail = match lines {
            Some(lines) => format!("{} · {}", done.project, lines.label()),
            None => done.project.clone(),
        };
        let mut actions = Vec::new();
        if self.session_ref(done.sid).is_some() {
            if lines.is_some() {
                actions.push(away_button(
                    tr("Ver mudanças"),
                    Message::Away(Msg::Review(done.sid)),
                    false,
                    tokens,
                ));
            }
            actions.push(away_button(
                tr("Abrir"),
                Message::Away(Msg::Jump(done.sid)),
                false,
                tokens,
            ));
        }
        self.away_row(
            clock(done.at, until),
            color,
            title,
            detail,
            done.text.clone(),
            actions,
            None,
        )
    }

    /// Hora, ponto, o que houve e os botões à direita; `below` ocupa a largura do texto.
    #[allow(clippy::too_many_arguments)]
    fn away_row<'a>(
        &self,
        time: String,
        color: Color,
        title: String,
        detail: String,
        note: String,
        actions: Vec<Element<'a, Message>>,
        below: Option<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        let tokens = self.active_tokens;
        let small =
            |value: String, color| ui_text(value, tokens).size(type_scale::META).color(color);
        let words = column![
            ui_text(title, tokens)
                .size(type_scale::BODY)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
            small(detail, tokens.text_muted),
        ]
        .push_maybe((!note.is_empty()).then(|| small(note, tokens.text_secondary)))
        .push_maybe(below)
        .spacing(5)
        .width(Length::Fill);
        let dot = container(status_dot(color, 8.0)).padding(Padding {
            top: 5.0,
            ..Padding::ZERO
        });
        row![
            container(small(time, tokens.text_muted).wrapping(Wrapping::None)).padding(Padding {
                top: 2.0,
                ..Padding::ZERO
            }),
            dot,
            words,
        ]
        .push_maybe((!actions.is_empty()).then(|| Row::with_children(actions).spacing(8)))
        .spacing(14)
        .into()
    }
}

fn away_button<'a>(
    label: &str,
    msg: Message,
    primary: bool,
    tokens: ThemeTokens,
) -> Element<'a, Message> {
    let style = if primary {
        theme::primary_button
    } else {
        theme::secondary_button
    };
    button(
        text(label.to_string())
            .size(type_scale::META)
            .font(tokens.font_medium()),
    )
    .padding([5, 12])
    .style(style)
    .on_press(msg)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn at(minutes: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_766_000_000, 0).unwrap() + chrono::Duration::minutes(minutes)
    }

    fn click() -> Event {
        Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left))
    }

    fn moved(x: f32) -> Event {
        Event::Mouse(iced::mouse::Event::CursorMoved {
            position: iced::Point::new(x, 0.0),
        })
    }

    const FOCUS: Event = Event::Window(window::Event::Focused);
    const BLUR: Event = Event::Window(window::Event::Unfocused);

    #[test]
    fn a_short_absence_is_not_one() {
        let mut p = Presence::new();
        assert_eq!(p.see(&click(), at(0)), None, "o primeiro sinal");
        assert_eq!(p.see(&BLUR, at(1)), None);
        assert_eq!(p.see(&FOCUS, at(14)), None);
        // Conta desde o último sinal, não desde a primeira saída.
        assert_eq!(p.see(&click(), at(28)), None);
        assert_eq!(p.see(&click(), at(42)), None);
    }

    #[test]
    fn being_away_counts_from_the_last_sign_of_you() {
        let mut p = Presence::new();
        p.see(&click(), at(0));
        // A tela se bloqueou sozinha: não é sinal de ninguém.
        assert_eq!(p.see(&BLUR, at(10)), None);
        let back = Back {
            left: at(0),
            stayed: false,
        };
        assert_eq!(p.see(&FOCUS, at(20)), Some(back));
        assert_eq!(p.see(&click(), at(20)), None, "só uma vez");
        // Sem sair do Orbit: a aba ativa ficou à vista.
        let back = Back {
            left: at(20),
            stayed: true,
        };
        assert_eq!(p.see(&click(), at(40)), Some(back));
    }

    #[test]
    fn the_mouse_only_counts_when_it_moves_over_a_focused_orbit() {
        let mut p = Presence::new();
        p.see(&moved(1.0), at(0));
        assert_eq!(p.see(&moved(1.0), at(20)), None, "mouse parado");
        p.see(&BLUR, at(20));
        assert_eq!(p.see(&moved(2.0), at(21)), None, "outro programa em foco");
        assert!(p.see(&FOCUS, at(22)).is_some_and(|b| b.left == at(0)));
    }

    #[test]
    fn only_what_was_spent_while_away_counts() {
        let samples = [(at(0), 1.0), (at(5), 1.5), (at(20), 2.25)];
        assert_eq!(spent_since(&samples, at(10)), 0.75);
        assert_eq!(spent_since(&samples, at(30)), 0.0);
        assert_eq!(spent_since(&samples[2..], at(10)), 2.25, "aba nova");
        assert_eq!(spent_since(&[], at(10)), 0.0);

        let mut state = AwayState::default();
        let sid = SessionId::new_v4();
        state.costs.insert(sid, samples.to_vec());
        state.log = vec![done(sid, 1), done(sid, 12)];
        state.prune(at(10));
        assert_eq!(state.costs[&sid], samples[1..], "fica o valor de antes");
        assert_eq!(state.log.len(), 1);
    }

    fn done(sid: SessionId, minutes: i64) -> Done {
        Done {
            at: at(minutes),
            sid,
            name: "aba".into(),
            project: "Loja".into(),
            text: String::new(),
            failed: false,
        }
    }

    fn change(sid: SessionId, minutes: i64, files: &[(&str, usize, usize)]) -> Change {
        Change {
            sid,
            at: at(minutes),
            root: "/loja".into(),
            files: files.iter().map(|f| (f.0.to_string(), f.1, f.2)).collect(),
        }
    }

    #[test]
    fn a_file_two_agents_saw_change_counts_once() {
        let (a, b) = (SessionId::new_v4(), SessionId::new_v4());
        let changes = [
            change(a, 1, &[("x.rs", 10, 2), ("y.rs", 1, 0)]),
            change(a, 5, &[("x.rs", 3, 3)]),
            change(b, 6, &[("x.rs", 13, 5)]),
        ];
        let total = total_lines(&changes);
        assert_eq!((total.files, total.added, total.removed), (2, 14, 5));
        assert_eq!(total.label(), "2 arquivos, +14 −5");

        // Cada mudança vai para o pedido mais próximo da mesma aba.
        let done = [done(b, 30), done(a, 5), done(a, 1)];
        let lines = lines_by_done(&done, &changes);
        assert_eq!(lines.get(&0), None, "longe demais para ser dele");
        assert_eq!((lines[&1].files, lines[&2].files), (1, 2));
    }

    #[test]
    fn a_request_is_answered_on_the_line_only_when_it_is_all_there() {
        let ask = |tool: &str, input: serde_json::Value| {
            let body = json!({"hook_event_name": "PermissionRequest", "tool_name": tool,
                              "tool_input": input});
            match orbit_core::agent_hooks::parse(&body) {
                Some(orbit_core::agent_hooks::Signal::Ask(ask)) => *ask,
                other => panic!("esperava um pedido, veio {other:?}"),
            }
        };
        let answers = |tool, input| inline_answers(&ask(tool, input)).map(|a| a.len());
        assert_eq!(answers("Bash", json!({"command": "npm test"})), Some(2));
        assert_eq!(
            answers("Bash", json!({"command": "npm test\nrm -rf x"})),
            None
        );
        assert_eq!(answers("Bash", json!({"command": "x".repeat(65)})), None);
        assert_eq!(
            answers("Write", json!({"file_path": "/a", "content": "oi"})),
            None
        );
        let question = |labels: &[&str]| {
            let options: Vec<_> = labels.iter().map(|l| json!({"label": l})).collect();
            json!({"questions": [{"question": "Qual?", "multiSelect": false, "options": options}]})
        };
        assert_eq!(
            answers("AskUserQuestion", question(&["SQLite", "Postgres"])),
            Some(2)
        );
        assert_eq!(
            answers(
                "AskUserQuestion",
                question(&["um nome bem comprido", "outro também"])
            ),
            None
        );
    }

    #[test]
    fn the_period_is_written_out() {
        assert_eq!(length_label(chrono::Duration::minutes(47)), "47 minutos");
        assert_eq!(length_label(chrono::Duration::minutes(130)), "2 h 10 min");
        assert_eq!(clock(at(0), at(0)).len(), 5);
        assert_eq!(clock(at(-3_000), at(0)).len(), 11, "outro dia leva a data");
    }
}
