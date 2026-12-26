//! Janela que manda a mesma tarefa a vários agentes e compara os resultados.
//!
//! Duas páginas: a nova tarefa, com a confirmação de quantos agentes vão gastar, e a
//! comparação. Nada muda no projeto até a pessoa trazer um resultado, e fechar os agentes é um
//! passo à parte, também confirmado. As regras ficam em [`orbit_core::agent_race`].

use std::collections::HashMap;
use std::path::PathBuf;

use iced::keyboard::key::Named;
use iced::keyboard::{self, Key};
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, row, scrollable, text,
    text_editor, vertical_rule, Column, Row,
};
use iced::{Alignment, Color, Element, Event, Font, Length, Task};
use orbit_core::agent_race::{Dropped, Race, Races, Runner, Standing, MAX_RUNNERS, MIN_RUNNERS};
use orbit_core::git::{self, FileDiff};
use orbit_core::request_undo::{carry_label, FileChange, Plan, Report, UndoError};
use orbit_core::AgentKind;
use uuid::Uuid;

use crate::git_panel::{commit_editor_style, run_blocking};
use crate::history_search::ago;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};
use crate::undo_panel::{count_files, view_file_diff};

/// Arquivos desenhados; os outros contam no total.
const MAX_FILE_ROWS: usize = 300;

/// O que a aba de um agente está fazendo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabState {
    /// Abriu e ainda não recebeu a tarefa.
    Starting,
    Working,
    /// Espera uma resposta da pessoa.
    Asking,
    Idle,
}

/// O que o app sabe das abas: estado e gasto, já em texto.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tabs {
    pub states: HashMap<Uuid, TabState>,
    pub costs: HashMap<Uuid, String>,
}

/// Com o que a janela abre.
#[derive(Debug, Clone, Default)]
pub struct Start {
    pub config_dir: PathBuf,
    pub cwd: PathBuf,
    /// CLIs instaladas, na ordem do iniciador.
    pub agents: Vec<AgentKind>,
    /// Arquivos locais levados e comando de preparo de cada worktree.
    pub copy: String,
    pub command: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Loaded(Uuid, Result<(PathBuf, Vec<Race>, usize), String>),
    Task(text_editor::Action),
    Count(AgentKind, isize),
    Continue,
    Back,
    Launch,
    Launched(Uuid, Result<(Race, usize), String>),
    New,
    Older(isize),
    Refresh,
    Refreshed(Uuid, Result<(Race, Vec<Standing>), UndoError>),
    Pick(Uuid),
    Focus(String),
    Diffed(Uuid, String, Result<FileDiff, UndoError>),
    Talk(Uuid),
    Plan,
    Planned(Uuid, Box<Result<Plan, UndoError>>),
    Bring,
    Brought(Uuid, Result<Report, UndoError>),
    AskDrop(Vec<Uuid>),
    Drop,
    Dropped(Uuid, Vec<(Uuid, Result<Dropped, UndoError>)>),
    Close,
    Noop,
}

/// O que o app faz depois de uma mensagem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    None,
    Closed,
    /// Abre uma aba por agente e manda a tarefa. O número é o de arquivos locais levados.
    Launch(Box<Race>, usize),
    Talk(Uuid),
    /// Fecha as abas destes agentes e as que estão nas pastas deles.
    CloseTabs(Vec<Uuid>, Vec<PathBuf>),
    FilesChanged,
}

#[derive(Default)]
pub struct RacePanel {
    open: bool,
    /// Muda a cada abertura: respostas de outra janela são ignoradas.
    ticket: Uuid,
    start: Start,
    tabs: Tabs,
    loading: bool,
    error: Option<String>,

    // Nova tarefa
    composing: bool,
    task: text_editor::Content,
    counts: Vec<(AgentKind, usize)>,
    /// Arquivos com mudanças fora do último commit.
    uncommitted: usize,
    confirming: bool,
    launching: bool,

    // Comparação
    races: Vec<Race>,
    race: Option<Race>,
    standings: Vec<Standing>,
    refreshing: bool,
    selected: Option<Uuid>,
    focused: Option<String>,
    diff: Option<FileDiff>,
    planning: bool,
    plan: Option<Plan>,
    bringing: bool,
    report: Option<Report>,
    asking_drop: Vec<Uuid>,
    dropping: bool,
    notes: Vec<String>,
}

impl RacePanel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Abre na comparação mais nova, ou na tarefa nova (`compose`, ou se não há nenhuma).
    pub fn open(&mut self, start: Start, tabs: Tabs, compose: bool) -> Task<Msg> {
        let counts = initial_counts(&start.agents);
        *self = Self {
            open: true,
            ticket: Uuid::new_v4(),
            loading: true,
            composing: compose,
            start,
            tabs,
            counts,
            ..Self::default()
        };
        let (ticket, config, cwd) = (
            self.ticket,
            self.start.config_dir.clone(),
            self.start.cwd.clone(),
        );
        Task::perform(
            run_blocking(move || {
                let root = orbit_core::worktree_setup::main_repo_root(&cwd)
                    .ok_or_else(|| tr("Esta pasta não é um repositório git").to_string())?;
                let changed = git::read_status(&root)
                    .map_err(|e| e.to_string())?
                    .entries
                    .len();
                Ok((root.clone(), Races::new(&config).list(&root), changed))
            }),
            move |result| Msg::Loaded(ticket, result.unwrap_or_else(|| Err(no_answer()))),
        )
    }

    pub fn close(&mut self) {
        *self = Self::default();
    }

    /// Abas dos agentes na tela, para o app mandar o gasto delas.
    pub fn sessions(&self) -> impl Iterator<Item = Uuid> + '_ {
        let runners = self.race.iter().flat_map(|r| &r.runners);
        runners.filter_map(|r| r.session)
    }

    fn api(&self) -> Races {
        Races::new(&self.start.config_dir)
    }

    fn busy(&self) -> bool {
        self.loading || self.launching || self.bringing || self.dropping
    }

    fn total(&self) -> usize {
        self.counts.iter().map(|(_, n)| n).sum()
    }

    fn ready(&self) -> bool {
        (MIN_RUNNERS..=MAX_RUNNERS).contains(&self.total())
            && !self.task.text().trim().is_empty()
            && self.error.is_none()
            && !self.busy()
    }

    fn state(&self, runner: &Runner) -> Option<TabState> {
        self.tabs.states.get(&runner.session?).copied()
    }

    /// Ainda vai mudar arquivos.
    fn is_working(&self, runner: &Runner) -> bool {
        !runner.removed
            && self
                .state(runner)
                .is_some_and(|state| state != TabState::Idle)
    }

    fn picked(&self) -> Option<&Runner> {
        self.race.as_ref()?.runner(self.selected?)
    }

    fn standing(&self, id: Uuid) -> Option<&Standing> {
        self.standings.iter().find(|s| s.runner == id)
    }

    /// Confere as abas; quando um agente para, lê de novo o que ele fez.
    pub fn tick(&mut self, tabs: Tabs) -> Task<Msg> {
        if !self.open || self.tabs == tabs {
            return Task::none();
        }
        let stopped = tabs
            .states
            .iter()
            .any(|(sid, now)| *now == TabState::Idle && self.tabs.states.get(sid) != Some(now));
        self.tabs = tabs;
        if stopped && !self.composing && self.plan.is_none() && !self.busy() {
            return self.refresh();
        }
        Task::none()
    }

    fn show(&mut self, race: Race) -> Task<Msg> {
        self.composing = false;
        self.standings.clear();
        self.selected = race.chosen.or(race.runners.first().map(|r| r.id));
        self.race = Some(race);
        self.reset_result();
        self.refresh()
    }

    fn reset_result(&mut self) {
        self.focused = None;
        self.diff = None;
        self.plan = None;
        self.planning = false;
        self.report = None;
        self.asking_drop.clear();
        self.notes.clear();
        self.error = None;
    }

    fn refresh(&mut self) -> Task<Msg> {
        let Some(id) = self.race.as_ref().map(|r| r.id) else {
            return Task::none();
        };
        if self.refreshing {
            return Task::none();
        }
        self.refreshing = true;
        let api = self.api();
        Task::perform(run_blocking(move || api.refresh(id)), move |result| {
            Msg::Refreshed(id, result.unwrap_or(Err(UndoError::NotFound)))
        })
    }

    fn focus(&mut self, path: String) -> Task<Msg> {
        self.focused = Some(path.clone());
        self.diff = None;
        let (Some(race), Some(id)) = (self.race.clone(), self.selected) else {
            return Task::none();
        };
        let api = self.api();
        let asked = path.clone();
        // Na prévia, a diferença é a do projeto; um arquivo que fica como está mostra a do agente.
        let mut planned = self.plan.iter().flat_map(|p| &p.files);
        let planned = planned.find(|f| f.path == path && f.can_undo()).cloned();
        Task::perform(
            run_blocking(move || match &planned {
                Some(file) => api.preview(&race, file),
                None => api.file_diff(&race, id, &asked),
            }),
            move |diff| Msg::Diffed(id, path.clone(), diff.unwrap_or(Err(UndoError::NotFound))),
        )
    }

    /// Mantém o arquivo em foco, ou vai para o primeiro.
    fn focus_first(&mut self) -> Task<Msg> {
        let files = self
            .selected
            .and_then(|id| self.standing(id))
            .map(|s| s.files.as_slice())
            .unwrap_or_default();
        let keep = self
            .focused
            .clone()
            .filter(|p| files.iter().any(|f| f.path == *p));
        match keep.or_else(|| files.first().map(|f| f.path.clone())) {
            Some(path) => self.focus(path),
            None => {
                self.focused = None;
                self.diff = None;
                Task::none()
            }
        }
    }

    pub fn update(&mut self, msg: Msg, tabs: Tabs) -> (Outcome, Task<Msg>) {
        if !self.open {
            return (Outcome::None, Task::none());
        }
        self.tabs = tabs;
        let task = match msg {
            Msg::Loaded(ticket, result) if ticket == self.ticket => {
                self.loading = false;
                match result {
                    Ok((_, races, uncommitted)) => {
                        self.uncommitted = uncommitted;
                        self.races = races;
                        match self.races.first().cloned() {
                            Some(race) if !self.composing => self.show(race),
                            _ => {
                                self.composing = true;
                                iced::widget::focus_next()
                            }
                        }
                    }
                    Err(err) => {
                        self.composing = true;
                        self.error = Some(err);
                        Task::none()
                    }
                }
            }
            Msg::Task(action) if !self.launching => {
                self.confirming &= !action.is_edit();
                self.task.perform(action);
                Task::none()
            }
            Msg::Count(kind, delta) if !self.launching => {
                let room = MAX_RUNNERS - self.total().min(MAX_RUNNERS);
                if let Some((_, n)) = self.counts.iter_mut().find(|(k, _)| *k == kind) {
                    *n = n.saturating_add_signed(delta).min(*n + room);
                }
                self.confirming = false;
                Task::none()
            }
            Msg::Continue if self.ready() => {
                self.confirming = true;
                Task::none()
            }
            Msg::Back if !self.busy() => {
                self.confirming = false;
                self.plan = None;
                self.asking_drop.clear();
                if self.composing {
                    Task::none()
                } else {
                    self.focus_first()
                }
            }
            Msg::Launch if self.confirming && self.ready() => self.launch(),
            Msg::Launched(ticket, result) if ticket == self.ticket => {
                self.launching = false;
                self.confirming = false;
                match result {
                    Ok((race, copied)) => {
                        self.close();
                        return (Outcome::Launch(Box::new(race), copied), Task::none());
                    }
                    Err(err) => {
                        self.notes = vec![err];
                        Task::none()
                    }
                }
            }
            Msg::New if !self.busy() => {
                self.reset_result();
                self.composing = true;
                iced::widget::focus_next()
            }
            Msg::Older(delta) if !self.busy() => {
                let at = self
                    .races
                    .iter()
                    .position(|r| self.race.as_ref().is_some_and(|race| race.id == r.id));
                let next = at.and_then(|at| at.checked_add_signed(delta));
                match next.and_then(|i| self.races.get(i)).cloned() {
                    Some(race) => self.show(race),
                    None => Task::none(),
                }
            }
            Msg::Refresh if !self.busy() => self.refresh(),
            Msg::Refreshed(id, result) => {
                if self.race.as_ref().map(|r| r.id) != Some(id) {
                    // A pessoa trocou de comparação enquanto esta era lida.
                    self.refreshing = false;
                    return (Outcome::None, self.refresh());
                }
                self.refreshing = false;
                match result {
                    Ok((race, standings)) => {
                        if let Some(known) = self.races.iter_mut().find(|r| r.id == id) {
                            *known = race.clone();
                        }
                        self.race = Some(race);
                        self.standings = standings;
                        self.focus_first()
                    }
                    Err(err) => {
                        self.error = Some(err.to_string());
                        Task::none()
                    }
                }
            }
            Msg::Pick(id) if !self.busy() => {
                self.selected = Some(id);
                self.reset_result();
                self.focus_first()
            }
            Msg::Focus(path) => self.focus(path),
            Msg::Diffed(id, path, diff) => {
                if self.selected == Some(id) && self.focused.as_deref() == Some(&path) {
                    self.diff = Some(diff.unwrap_or_default());
                }
                Task::none()
            }
            Msg::Talk(session) => {
                self.close();
                return (Outcome::Talk(session), Task::none());
            }
            Msg::Plan if !self.busy() => self.make_plan(),
            Msg::Planned(id, result) if self.selected == Some(id) && self.planning => {
                self.planning = false;
                match *result {
                    Ok(plan) => {
                        let first = plan.files.first().map(|f| f.path.clone());
                        self.plan = Some(plan);
                        first.map_or_else(Task::none, |path| self.focus(path))
                    }
                    Err(err) => {
                        self.error = Some(err.to_string());
                        Task::none()
                    }
                }
            }
            Msg::Bring if !self.busy() => self.bring(),
            Msg::Brought(ticket, result) if ticket == self.ticket => {
                self.bringing = false;
                self.plan = None;
                match result {
                    Ok(report) => {
                        if report.done > 0 {
                            if let Some(race) = &mut self.race {
                                race.chosen = self.selected;
                            }
                        }
                        self.report = Some(report);
                    }
                    Err(err) => self.error = Some(err.to_string()),
                }
                return (Outcome::FilesChanged, self.refresh());
            }
            Msg::AskDrop(ids) if !self.busy() => {
                self.asking_drop = ids;
                self.plan = None;
                Task::none()
            }
            Msg::Drop if !self.busy() && !self.asking_drop.is_empty() => {
                return self.drop_asked();
            }
            Msg::Dropped(ticket, results) if ticket == self.ticket => {
                self.dropping = false;
                self.notes = self.drop_notes(&results);
                self.refresh()
            }
            Msg::Close if !self.dropping && !self.bringing => {
                self.close();
                return (Outcome::Closed, Task::none());
            }
            _ => Task::none(),
        };
        (Outcome::None, task)
    }

    fn launch(&mut self) -> Task<Msg> {
        self.launching = true;
        self.notes.clear();
        let agents: Vec<AgentKind> = self
            .counts
            .iter()
            .flat_map(|(kind, n)| std::iter::repeat_n(*kind, *n))
            .collect();
        let (api, ticket) = (self.api(), self.ticket);
        let (cwd, copy, task) = (
            self.start.cwd.clone(),
            self.start.copy.clone(),
            self.task.text(),
        );
        Task::perform(
            run_blocking(move || {
                api.create(&cwd, &agents, &task, &copy)
                    .map_err(|e| e.to_string())
            }),
            move |result| Msg::Launched(ticket, result.unwrap_or_else(|| Err(no_answer()))),
        )
    }

    fn make_plan(&mut self) -> Task<Msg> {
        let (Some(race), Some(runner)) = (&self.race, self.picked()) else {
            return Task::none();
        };
        if self.is_working(runner) {
            return Task::none();
        }
        let (api, race, id) = (self.api(), race.id, runner.id);
        self.reset_result();
        self.planning = true;
        Task::perform(run_blocking(move || api.plan(race, id)), move |plan| {
            Msg::Planned(id, Box::new(plan.unwrap_or(Err(UndoError::NotFound))))
        })
    }

    fn bring(&mut self) -> Task<Msg> {
        let (Some(race), Some(id), Some(plan)) = (&self.race, self.selected, self.plan.clone())
        else {
            return Task::none();
        };
        let (api, race, ticket) = (self.api(), race.id, self.ticket);
        self.bringing = true;
        Task::perform(
            run_blocking(move || api.bring(race, id, &plan)),
            move |report| Msg::Brought(ticket, report.unwrap_or(Err(UndoError::NotFound))),
        )
    }

    fn drop_asked(&mut self) -> (Outcome, Task<Msg>) {
        let Some(race) = &self.race else {
            return (Outcome::None, Task::none());
        };
        let ids = std::mem::take(&mut self.asking_drop);
        let gone: Vec<&Runner> = ids.iter().filter_map(|id| race.runner(*id)).collect();
        let sessions = gone.iter().filter_map(|r| r.session).collect();
        let folders = gone.iter().map(|r| r.isolation.worktree.clone()).collect();
        let (api, race, ticket) = (self.api(), race.id, self.ticket);
        self.dropping = true;
        self.report = None;
        self.error = None;
        let task = Task::perform(
            run_blocking(move || {
                ids.into_iter()
                    .map(|id| (id, api.drop_runner(race, id)))
                    .collect::<Vec<_>>()
            }),
            move |results| Msg::Dropped(ticket, results.unwrap_or_default()),
        );
        (Outcome::CloseTabs(sessions, folders), task)
    }

    fn drop_notes(&self, results: &[(Uuid, Result<Dropped, UndoError>)]) -> Vec<String> {
        let name = |id: &Uuid| self.race.as_ref().map(|r| r.name(*id)).unwrap_or_default();
        let closed = results.iter().filter(|(_, r)| r.is_ok()).count();
        let mut notes = Vec::new();
        if closed > 0 {
            notes.push(tr("Pronto. O que eles fizeram continua aqui por 7 dias.").to_string());
        }
        for (id, result) in results {
            match result {
                Ok(Dropped {
                    kept_branch: Some(branch),
                }) => notes.push(trf(
                    "A branch {branch} ficou, porque {name} fez commits nela.",
                    &[("branch", branch), ("name", &name(id))],
                )),
                Ok(_) => {}
                Err(err) => notes.push(trf(
                    "{name} não saiu: {err}",
                    &[("name", &name(id)), ("err", err)],
                )),
            }
        }
        notes
    }

    pub fn view(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let title = if self.composing {
            tr("Mandar a mesma tarefa a vários agentes")
        } else {
            tr("Comparar os resultados dos agentes")
        };
        let mut head = row![
            icons::icon(Icon::GitFork, 15.0, tokens.accent),
            text(title)
                .size(15)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
            horizontal_space(),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        if !self.composing && !self.loading {
            head = head
                .push(
                    button(icons::icon(Icon::Refresh, 13.0, tokens.text_muted))
                        .padding([6, 6])
                        .style(theme::icon_ghost_button)
                        .on_press(Msg::Refresh),
                )
                .push(self.plain(tr("Nova tarefa"), Msg::New, tokens));
        }
        head = head.push(
            button(icons::icon(Icon::Close, 13.0, tokens.text_muted))
                .padding([6, 6])
                .style(theme::icon_ghost_button)
                .on_press(Msg::Close),
        );
        let (body, width) = if self.loading {
            (
                small(tr("Lendo o projeto...").into(), tokens.text_muted, tokens),
                620.0,
            )
        } else if self.composing {
            (self.view_compose(tokens), 620.0)
        } else {
            (self.view_compare(tokens, mono), 1000.0)
        };
        container(column![head, horizontal_rule(1).style(theme::subtle_rule), body].spacing(10))
            .padding(14)
            .width(Length::Fixed(width))
            .style(theme::palette_card)
            .into()
    }

    fn plain<'a>(&self, label: &'a str, msg: Msg, tokens: ThemeTokens) -> Element<'a, Msg> {
        button(text(label).size(12).font(tokens.font_regular()))
            .padding([6, 10])
            .style(theme::secondary_button)
            .on_press_maybe((!self.busy()).then_some(msg))
            .into()
    }

    fn view_compose(&self, tokens: ThemeTokens) -> Element<'_, Msg> {
        if let Some(error) = &self.error {
            return small(error.clone(), tokens.danger, tokens);
        }
        if self.counts.is_empty() {
            return small(
                tr("Nenhum agente encontrado no PATH").into(),
                tokens.warning,
                tokens,
            );
        }
        let mut agents = Column::new().spacing(6);
        for (kind, n) in &self.counts {
            let step = |icon, delta, on: bool| {
                button(icons::icon(icon, 12.0, tokens.text_primary))
                    .padding([5, 8])
                    .style(theme::settings_stepper_button)
                    .on_press_maybe((on && !self.launching).then_some(Msg::Count(*kind, delta)))
            };
            agents = agents.push(
                row![
                    icons::icon(icons::agent_icon(*kind), 15.0, tokens.text_secondary),
                    text(kind.tab_title())
                        .size(13)
                        .font(tokens.font_medium())
                        .color(tokens.text_primary)
                        .width(Length::Fixed(120.0)),
                    step(Icon::Minus, -1, *n > 0),
                    container(
                        text(n.to_string())
                            .size(13)
                            .font(tokens.font_medium())
                            .color(if *n > 0 {
                                tokens.text_primary
                            } else {
                                tokens.text_muted
                            })
                    )
                    .center_x(Length::Fixed(24.0)),
                    step(Icon::Plus, 1, self.total() < MAX_RUNNERS),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        let mut col = column![
            text_editor(&self.task)
                .placeholder(tr("Escreva a tarefa. Todos recebem o mesmo texto."))
                .font(tokens.font_regular())
                .size(13)
                .padding(10)
                .height(Length::Fixed(130.0))
                .on_action(Msg::Task)
                .style(commit_editor_style),
            agents,
            small(
                tr("Cada agente trabalha numa worktree só dele. O seu projeto não muda até você escolher um resultado.")
                    .into(),
                tokens.text_muted,
                tokens
            ),
        ]
        .spacing(12);
        if self.uncommitted > 0 {
            col = col.push(small(
                match self.uncommitted {
                    1 => tr("1 arquivo seu tem mudanças sem commit. Os agentes partem do último commit e não veem essas mudanças.").to_string(),
                    n => trf(
                        "{n} arquivos seus têm mudanças sem commit. Os agentes partem do último commit e não veem essas mudanças.",
                        &[("n", &n)],
                    ),
                },
                tokens.warning,
                tokens,
            ));
        }
        if let Some(command) = &self.start.command {
            col = col.push(small(
                trf(
                    "Em cada worktree roda antes: {command}",
                    &[("command", command)],
                ),
                tokens.text_muted,
                tokens,
            ));
        }
        for note in &self.notes {
            col = col.push(small(note.clone(), tokens.danger, tokens));
        }
        let total = self.total();
        if !self.confirming {
            let hint = if total < MIN_RUNNERS {
                tr("Escolha pelo menos 2 agentes. Pode ser o mesmo duas vezes.")
            } else {
                ""
            };
            return col
                .push(
                    row![
                        container(small(hint.into(), tokens.text_muted, tokens))
                            .width(Length::Fill),
                        primary(tr("Continuar").into(), self.ready(), Msg::Continue, tokens),
                    ]
                    .align_y(Alignment::Center),
                )
                .into();
        }
        let label = if self.launching {
            tr("Criando as worktrees...").to_string()
        } else {
            trf("Abrir {n} agentes", &[("n", &total)])
        };
        col.push(
            container(
                column![
                    text(trf(
                        "{n} agentes vão receber esta tarefa: {list}.",
                        &[("n", &total), ("list", &self.list_counts())],
                    ))
                    .size(13)
                    .font(tokens.font_medium())
                    .color(tokens.text_primary),
                    small(
                        trf(
                            "Cada um gasta por conta própria: conte com umas {n} vezes o uso de um agente só.",
                            &[("n", &total)],
                        ),
                        tokens.warning,
                        tokens
                    ),
                    row![
                        horizontal_space(),
                        self.plain(tr("Voltar"), Msg::Back, tokens),
                        primary(label, self.ready(), Msg::Launch, tokens),
                    ]
                    .spacing(8),
                ]
                .spacing(8),
            )
            .padding(12)
            .style(theme::settings_section_card),
        )
        .into()
    }

    /// "2 claude, 1 codex".
    fn list_counts(&self) -> String {
        let used = self.counts.iter().filter(|(_, n)| *n > 0);
        used.map(|(kind, n)| format!("{n} {}", kind.tab_title()))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn view_compare(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let Some(race) = &self.race else {
            return horizontal_space().into();
        };
        let mut about = row![container(
            text(race.task.split_whitespace().collect::<Vec<_>>().join(" "))
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.text_secondary)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .clip(true)]
        .spacing(8)
        .align_y(Alignment::Center)
        .push(small(
            ago(race.created, chrono::Utc::now()),
            tokens.text_muted,
            tokens,
        ));
        let at = self.races.iter().position(|r| r.id == race.id);
        if let Some(at) = at.filter(|_| self.races.len() > 1) {
            let step = |icon, delta, on: bool| {
                button(icons::icon(icon, 11.0, tokens.text_secondary))
                    .padding([4, 6])
                    .style(theme::icon_ghost_button)
                    .on_press_maybe((on && !self.busy()).then_some(Msg::Older(delta)))
            };
            about = about
                .push(step(Icon::ChevronLeft, -1, at > 0))
                .push(small(
                    trf(
                        "{n} de {total}",
                        &[("n", &(at + 1)), ("total", &self.races.len())],
                    ),
                    tokens.text_muted,
                    tokens,
                ))
                .push(step(Icon::ChevronRight, 1, at + 1 < self.races.len()));
        }
        let mut list = Column::new().spacing(2).padding([0, 8]);
        for runner in &race.runners {
            list = list.push(self.view_runner(race, runner, tokens));
        }
        column![
            about,
            row![
                container(
                    scrollable(list)
                        .height(Length::Fill)
                        .style(theme::subtle_scrollbar)
                )
                .width(Length::Fixed(270.0)),
                vertical_rule(1).style(theme::subtle_rule),
                self.view_result(race, tokens, mono),
            ]
            .spacing(12)
            .height(Length::Fixed(460.0)),
        ]
        .spacing(10)
        .into()
    }

    fn view_runner(&self, race: &Race, runner: &Runner, tokens: ThemeTokens) -> Element<'_, Msg> {
        let (state, color) = match (runner.removed, self.state(runner)) {
            (true, _) => (tr("fechado"), tokens.text_muted),
            (false, None) => (tr("aba fechada"), tokens.text_muted),
            (false, Some(TabState::Starting)) => (tr("abrindo"), tokens.text_muted),
            (false, Some(TabState::Working)) => (tr("trabalhando"), tokens.accent),
            (false, Some(TabState::Asking)) => (tr("espera você"), tokens.warning),
            (false, Some(TabState::Idle)) => (tr("parou"), tokens.success),
        };
        let mut name = row![
            text(race.name(runner.id))
                .size(13)
                .font(tokens.font_medium())
                .color(tokens.text_primary),
            horizontal_space(),
        ]
        .align_y(Alignment::Center);
        if race.chosen == Some(runner.id) {
            name = name.push(small(tr("trazido").into(), tokens.success, tokens));
        }
        let mut facts = Row::new()
            .spacing(8)
            .push(small(state.into(), color, tokens));
        if let Some(standing) = self.standing(runner.id) {
            if standing.files.is_empty() {
                facts = facts.push(small(
                    tr("nenhuma mudança").into(),
                    tokens.text_muted,
                    tokens,
                ));
            } else {
                facts = facts
                    .push(small(
                        count_files(standing.files.len()),
                        tokens.text_muted,
                        tokens,
                    ))
                    .push(small(
                        format!("+{}", standing.added()),
                        tokens.success,
                        tokens,
                    ))
                    .push(small(
                        format!("-{}", standing.removed()),
                        tokens.danger,
                        tokens,
                    ));
            }
        }
        let cost = runner.session.and_then(|sid| self.tabs.costs.get(&sid));
        button(
            column![name, facts]
                .push_maybe(cost.map(|cost| small(cost.clone(), tokens.text_muted, tokens)))
                .spacing(3)
                .clip(true),
        )
        .width(Length::Fill)
        .padding([8, 10])
        .style(theme::palette_item_button(self.selected == Some(runner.id)))
        .on_press(Msg::Pick(runner.id))
        .into()
    }

    fn view_result(&self, race: &Race, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let mut col = Column::new().spacing(8).width(Length::Fill);
        if let Some(report) = &self.report {
            for (line, color) in report_lines(report, tokens) {
                col = col.push(small(line, color, tokens));
            }
        }
        if let Some(error) = &self.error {
            col = col.push(small(error.clone(), tokens.danger, tokens));
        }
        for note in &self.notes {
            col = col.push(small(note.clone(), tokens.text_secondary, tokens));
        }
        let mut files = Column::new().spacing(1).padding([0, 8]);
        let more;
        if let Some(plan) = &self.plan {
            col = col.push(small(
                tr("Veja o que muda nos arquivos do projeto. Nada vai para commit.").into(),
                tokens.text_secondary,
                tokens,
            ));
            for file in plan.files.iter().take(MAX_FILE_ROWS) {
                let color = if file.can_undo() {
                    tokens.text_muted
                } else {
                    tokens.warning
                };
                let note = small(carry_label(&file.action), color, tokens);
                files = files.push(self.view_file(&file.path, note, tokens));
            }
            more = plan.files.len();
            if plan.files.is_empty() {
                files = files.push(small(
                    tr("O projeto já está igual a este resultado.").into(),
                    tokens.text_muted,
                    tokens,
                ));
            }
        } else {
            let standing = self.selected.and_then(|id| self.standing(id));
            let changes = standing.map(|s| s.files.as_slice()).unwrap_or_default();
            for change in changes.iter().take(MAX_FILE_ROWS) {
                let note = view_change(change, tokens);
                files = files.push(self.view_file(&change.path, note, tokens));
            }
            more = changes.len();
            if changes.is_empty() {
                let label = if standing.is_none() {
                    tr("Comparando com o começo...")
                } else {
                    tr("Este agente ainda não mudou arquivos.")
                };
                files = files.push(small(label.into(), tokens.text_muted, tokens));
            }
        }
        if more > MAX_FILE_ROWS {
            files = files.push(small(
                trf("e mais {n} arquivos", &[("n", &(more - MAX_FILE_ROWS))]),
                tokens.text_muted,
                tokens,
            ));
        }
        let diff: Element<'_, Msg> = match &self.diff {
            Some(diff) => view_file_diff(diff, tokens, mono),
            None => horizontal_space().into(),
        };
        col.push(
            scrollable(files)
                .height(Length::FillPortion(2))
                .style(theme::subtle_scrollbar),
        )
        .push(horizontal_rule(1).style(theme::subtle_rule))
        .push(
            container(diff)
                .height(Length::FillPortion(3))
                .width(Length::Fill),
        )
        .push(self.view_actions(race, tokens))
        .into()
    }

    fn view_file<'a>(
        &self,
        path: &'a str,
        note: Element<'a, Msg>,
        tokens: ThemeTokens,
    ) -> Element<'a, Msg> {
        button(
            row![
                container(
                    text(path)
                        .size(12)
                        .font(tokens.font_regular())
                        .color(tokens.text_primary)
                        .wrapping(text::Wrapping::None)
                )
                .width(Length::Fill)
                .clip(true),
                note,
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([4, 8])
        .style(theme::palette_item_button(
            self.focused.as_deref() == Some(path),
        ))
        .on_press(Msg::Focus(path.to_string()))
        .into()
    }

    fn view_actions(&self, race: &Race, tokens: ThemeTokens) -> Element<'_, Msg> {
        if !self.asking_drop.is_empty() {
            return self.view_drop(race, tokens);
        }
        if self.dropping {
            return small(
                tr("Guardando os arquivos e apagando as worktrees...").into(),
                tokens.text_muted,
                tokens,
            );
        }
        if let Some(plan) = &self.plan {
            let n = plan.files.iter().filter(|f| f.can_undo()).count();
            let label = if self.bringing {
                tr("Trazendo...").to_string()
            } else {
                trf("Trazer {files}", &[("files", &count_files(n))])
            };
            return row![
                horizontal_space(),
                self.plain(tr("Voltar"), Msg::Back, tokens),
                primary(label, n > 0 && !self.busy(), Msg::Bring, tokens),
            ]
            .spacing(8)
            .into();
        }
        let Some(runner) = self.picked() else {
            return horizontal_space().into();
        };
        let open: Vec<Uuid> = race
            .runners
            .iter()
            .filter(|r| !r.removed)
            .map(|r| r.id)
            .collect();
        let mut actions = Row::new().spacing(8).align_y(Alignment::Center);
        if let Some(sid) = runner.session.filter(|_| self.state(runner).is_some()) {
            actions = actions.push(self.plain(tr("Ver a conversa"), Msg::Talk(sid), tokens));
        }
        if !runner.removed {
            let only = Msg::AskDrop(vec![runner.id]);
            actions = actions.push(self.plain(tr("Fechar este"), only, tokens));
        }
        if open.len() > 1 {
            // Depois de trazer um resultado, os outros são os que sobraram.
            let others: Vec<Uuid> = open.iter().copied().filter(|id| *id != runner.id).collect();
            if race.chosen == Some(runner.id) && !runner.removed {
                actions =
                    actions.push(self.plain(tr("Fechar os outros"), Msg::AskDrop(others), tokens));
            }
            actions = actions.push(self.plain(tr("Fechar todos"), Msg::AskDrop(open), tokens));
        }
        actions = actions.push(horizontal_space());
        let working = self.is_working(runner);
        if working {
            actions = actions.push(small(
                tr("Espere ele terminar para trazer.").into(),
                tokens.text_muted,
                tokens,
            ));
        }
        let some = self
            .standing(runner.id)
            .is_some_and(|s| !s.files.is_empty());
        actions
            .push(primary(
                tr("Trazer para o projeto").into(),
                some && !working && !self.planning && !self.busy(),
                Msg::Plan,
                tokens,
            ))
            .into()
    }

    fn view_drop(&self, race: &Race, tokens: ThemeTokens) -> Element<'_, Msg> {
        let gone = &self.asking_drop;
        let names: Vec<String> = gone.iter().map(|id| race.name(*id)).collect();
        let mut col = column![
            text(trf(
                "Fechar estes agentes e apagar as worktrees deles? {names}",
                &[("names", &names.join(", "))],
            ))
            .size(13)
            .font(tokens.font_medium())
            .color(tokens.text_primary),
            small(
                tr("O que eles mudaram fica guardado aqui por 7 dias. Arquivos que o git ignora e os maiores que 10 MB não ficam. As abas nessas pastas fecham.").into(),
                tokens.text_secondary,
                tokens
            ),
        ]
        .spacing(6);
        let busy = gone
            .iter()
            .filter_map(|id| race.runner(*id))
            .any(|r| self.is_working(r));
        if busy {
            col = col.push(small(
                tr("Um deles ainda está trabalhando e vai parar no meio.").into(),
                tokens.warning,
                tokens,
            ));
        }
        let large: Vec<&str> = gone
            .iter()
            .filter_map(|id| self.standing(*id))
            .flat_map(|s| &s.files)
            .filter(|f| f.too_large)
            .map(|f| f.path.as_str())
            .collect();
        if !large.is_empty() {
            col = col.push(small(
                trf(
                    "Grandes demais para guardar, vão embora: {files}",
                    &[("files", &large.join(", "))],
                ),
                tokens.warning,
                tokens,
            ));
        }
        let label = match gone.len() {
            1 => tr("Fechar e apagar").to_string(),
            n => trf("Fechar os {n} e apagar", &[("n", &n)]),
        };
        col.push(
            row![
                horizontal_space(),
                self.plain(tr("Voltar"), Msg::Back, tokens),
                button(text(label).size(12).font(tokens.font_medium()))
                    .padding([7, 14])
                    .style(theme::danger_button)
                    .on_press(Msg::Drop),
            ]
            .spacing(8),
        )
        .into()
    }
}

fn no_answer() -> String {
    tr("o git não respondeu").to_string()
}

/// Uma aba de cada uma das duas primeiras CLIs; com uma só instalada, ela duas vezes.
fn initial_counts(agents: &[AgentKind]) -> Vec<(AgentKind, usize)> {
    agents
        .iter()
        .enumerate()
        .map(|(i, kind)| {
            let n = if agents.len() == 1 { MIN_RUNNERS } else { 1 };
            (*kind, if i < MIN_RUNNERS { n } else { 0 })
        })
        .collect()
}

fn small<'a>(value: String, color: Color, tokens: ThemeTokens) -> Element<'a, Msg> {
    text(value)
        .size(11)
        .font(tokens.font_regular())
        .color(color)
        .into()
}

fn primary<'a>(label: String, on: bool, msg: Msg, tokens: ThemeTokens) -> Element<'a, Msg> {
    button(text(label).size(12).font(tokens.font_medium()))
        .padding([7, 14])
        .style(theme::primary_button)
        .on_press_maybe(on.then_some(msg))
        .into()
}

fn view_change<'a>(change: &FileChange, tokens: ThemeTokens) -> Element<'a, Msg> {
    if change.too_large {
        return small(
            tr("grande demais para trazer").into(),
            tokens.warning,
            tokens,
        );
    }
    if change.binary {
        return small(tr("binário").into(), tokens.text_muted, tokens);
    }
    row![
        small(format!("+{}", change.added), tokens.success, tokens),
        small(format!("-{}", change.removed), tokens.danger, tokens),
    ]
    .spacing(6)
    .into()
}

fn report_lines(report: &Report, tokens: ThemeTokens) -> Vec<(String, Color)> {
    let mut lines = vec![(
        match report.done {
            0 => tr("Nenhum arquivo mudou.").to_string(),
            1 => {
                tr("Pronto: 1 arquivo mudou no projeto. Para voltar atrás, use Desfazer um pedido.")
                    .to_string()
            }
            n => trf(
                "Pronto: {n} arquivos mudaram no projeto. Para voltar atrás, use Desfazer um pedido.",
                &[("n", &n)],
            ),
        },
        tokens.success,
    )];
    for (path, why) in report.skipped.iter().take(4) {
        lines.push((
            trf(
                "{path} ficou como estava: {why}",
                &[("path", path), ("why", why)],
            ),
            tokens.warning,
        ));
    }
    lines
}

/// Teclas com a janela aberta. Nada começa, muda ou é apagado pelo teclado.
pub fn key_msg(event: &Event) -> Option<Msg> {
    match event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Escape),
            ..
        }) => Some(Msg::Close),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::process::Command;

    struct Lab(PathBuf);

    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn git_in(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }

    fn lab() -> (Lab, Start) {
        let dir = std::env::temp_dir().join(format!("orbit-race-tela-{}", Uuid::new_v4()));
        let root = dir.join("projeto");
        std::fs::create_dir_all(&root).unwrap();
        git_in(&root, &["init", "-q"]);
        std::fs::write(root.join("a.txt"), "a\n").unwrap();
        git_in(&root, &["add", "."]);
        git_in(&root, &["commit", "-qm", "um"]);
        let start = Start {
            config_dir: dir.join("config"),
            cwd: root,
            agents: vec![AgentKind::Claude, AgentKind::Codex, AgentKind::Agy],
            ..Start::default()
        };
        (Lab(dir), start)
    }

    fn send(panel: &mut RacePanel, msg: Msg) -> Outcome {
        let tabs = panel.tabs.clone();
        panel.update(msg, tabs).0
    }

    fn type_task(panel: &mut RacePanel, value: &str) {
        let paste = text_editor::Edit::Paste(value.to_string().into());
        send(panel, Msg::Task(text_editor::Action::Edit(paste)));
    }

    #[test]
    fn nothing_starts_without_saying_how_many_agents_will_run() {
        let mut panel = RacePanel::default();
        let _ = panel.open(lab().1, Tabs::default(), true);
        let loaded = Ok((PathBuf::new(), Vec::new(), 0));
        let loaded = Msg::Loaded(panel.ticket, loaded);
        send(&mut panel, loaded);
        assert_eq!(panel.list_counts(), "1 claude, 1 codex");
        // Sem tarefa não continua, e o último passo não vale sem a confirmação na tela.
        send(&mut panel, Msg::Continue);
        assert!(!panel.confirming);
        type_task(&mut panel, "arrume o frete");
        send(&mut panel, Msg::Launch);
        assert!(!panel.launching);
        send(&mut panel, Msg::Continue);
        assert!(panel.confirming);
        // Mudar a conta ou a tarefa pede a confirmação de novo.
        send(&mut panel, Msg::Count(AgentKind::Claude, 1));
        assert!(!panel.confirming);
        send(&mut panel, Msg::Continue);
        type_task(&mut panel, " e o imposto");
        assert!(!panel.confirming);
        for _ in 0..9 {
            send(&mut panel, Msg::Count(AgentKind::Agy, 1));
        }
        assert_eq!(panel.total(), MAX_RUNNERS);
        assert_eq!(panel.list_counts(), "2 claude, 1 codex, 2 agy");
        send(&mut panel, Msg::Continue);
        send(&mut panel, Msg::Launch);
        assert!(panel.launching);
    }

    #[test]
    fn a_single_cli_runs_twice_by_default() {
        assert_eq!(
            initial_counts(&[AgentKind::Claude]),
            [(AgentKind::Claude, 2)]
        );
    }

    #[test]
    fn a_result_waits_for_its_agent_and_dropping_is_asked_first() {
        let (_lab, start) = lab();
        let api = Races::new(&start.config_dir);
        let agents = [AgentKind::Claude, AgentKind::Codex];
        let (race, _) = api.create(&start.cwd, &agents, "t", "").unwrap();
        let ids: Vec<Uuid> = race.runners.iter().map(|r| r.id).collect();
        let sids: Vec<Uuid> = ids.iter().map(|_| Uuid::new_v4()).collect();
        for (id, sid) in ids.iter().zip(&sids) {
            api.opened(race.id, *id, *sid).unwrap();
        }
        std::fs::write(race.runners[0].start_dir.join("a.txt"), "b\n").unwrap();
        let races = api.list(&race.root);
        let mut tabs = Tabs::default();
        tabs.states.insert(sids[0], TabState::Working);
        tabs.states.insert(sids[1], TabState::Idle);
        let mut panel = RacePanel::default();
        let _ = panel.open(start, tabs.clone(), false);
        let loaded = Ok((race.root.clone(), races, 0));
        let loaded = Msg::Loaded(panel.ticket, loaded);
        send(&mut panel, loaded);
        send(&mut panel, Msg::Refreshed(race.id, api.refresh(race.id)));
        assert_eq!(panel.focused.as_deref(), Some("a.txt"));

        send(&mut panel, Msg::Plan);
        assert!(!panel.planning);
        tabs.states.insert(sids[0], TabState::Idle);
        let _ = panel.tick(tabs);
        assert!(panel.refreshing);
        send(&mut panel, Msg::Plan);
        assert!(panel.planning);
        let plan = Box::new(api.plan(race.id, ids[0]));
        send(&mut panel, Msg::Planned(ids[0], plan));
        assert_eq!(panel.plan.as_ref().unwrap().files.len(), 1);

        // Fechar: sem a pergunta na tela, nada acontece; Voltar tira a pergunta.
        assert_eq!(send(&mut panel, Msg::Drop), Outcome::None);
        send(&mut panel, Msg::AskDrop(vec![ids[1]]));
        send(&mut panel, Msg::Back);
        assert_eq!(send(&mut panel, Msg::Drop), Outcome::None);
        send(&mut panel, Msg::AskDrop(vec![ids[1]]));
        let folder = race.runners[1].isolation.worktree.clone();
        assert_eq!(
            send(&mut panel, Msg::Drop),
            Outcome::CloseTabs(vec![sids[1]], vec![folder])
        );
        assert!(panel.dropping);
        // Enquanto apaga, a janela não fecha nem começa outra coisa.
        assert_eq!(send(&mut panel, Msg::Close), Outcome::None);
        assert!(panel.is_open());
    }
}
