//! Painel Docker: lista de containers, logs do selecionado, iniciar/parar/reiniciar e um
//! terminal dentro do container (`docker exec`).
//!
//! Tudo passa pela CLI `docker` do sistema, numa thread propria por pedido; a UI so recebe o
//! resultado por mensagem. Cada leitura carrega uma geracao e respostas atrasadas de uma
//! geracao antiga sao descartadas, entao atualizar rapido nunca mostra dados velhos.

use std::io::Read;
use std::process::{Command as ProcessCommand, Stdio};
use std::time::{Duration, Instant};

use iced::widget::text::Wrapping;
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, row, scrollable, text,
    text_input, vertical_rule, Column,
};
use iced::{Alignment, Color, Element, Font, Length, Task};
use serde::Deserialize;

use crate::i18n::{fill, tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

/// Intervalo da atualizacao automatica enquanto o painel esta aberto.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(3);
/// Linhas finais de log pedidas ao `docker logs`.
pub const LOG_TAIL: usize = 300;
/// Id do campo de filtro, para dar foco ao abrir.
pub const FILTER_INPUT_ID: &str = "orbit-docker-filter";

/// Tempo maximo de uma leitura (`ps`, `logs`).
const READ_TIMEOUT: Duration = Duration::from_secs(20);
/// Tempo maximo de uma acao; `docker stop` espera ate 10 s pelo container.
const ACTION_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerState {
    Running,
    Paused,
    Restarting,
    Exited,
    Created,
    Other,
}

impl ContainerState {
    /// Usa o campo `State` quando existe (Docker 20+) e cai para o texto de `Status`.
    fn parse(state: &str, status: &str) -> Self {
        match state.trim().to_ascii_lowercase().as_str() {
            "running" => Self::Running,
            "paused" => Self::Paused,
            "restarting" => Self::Restarting,
            "exited" | "dead" => Self::Exited,
            "created" => Self::Created,
            "" => {
                let status = status.trim();
                if status.contains("(Paused)") {
                    Self::Paused
                } else if status.starts_with("Up") {
                    Self::Running
                } else if status.starts_with("Restarting") {
                    Self::Restarting
                } else if status.starts_with("Exited") {
                    Self::Exited
                } else if status.starts_with("Created") {
                    Self::Created
                } else {
                    Self::Other
                }
            }
            _ => Self::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Running => tr("Em execução"),
            Self::Paused => tr("Pausado"),
            Self::Restarting => tr("Reiniciando"),
            Self::Exited => tr("Parado"),
            Self::Created => tr("Criado"),
            Self::Other => tr("Desconhecido"),
        }
    }

    fn is_up(self) -> bool {
        matches!(self, Self::Running | Self::Paused | Self::Restarting)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerContainer {
    pub id: String,
    pub name: String,
    pub image: String,
    pub status: String,
    pub state: ContainerState,
    pub ports: String,
}

impl DockerContainer {
    /// Nome seguro para digitar num shell; cai para o id quando o nome foge do padrao do
    /// Docker (`[a-zA-Z0-9][a-zA-Z0-9_.-]*`).
    pub fn exec_target(&self) -> Option<&str> {
        [self.name.as_str(), self.id.as_str()]
            .into_iter()
            .find(|s| is_safe_name(s))
    }

    fn matches(&self, filter: &str) -> bool {
        let filter = filter.trim().to_lowercase();
        filter.is_empty()
            || self.name.to_lowercase().contains(&filter)
            || self.image.to_lowercase().contains(&filter)
            || self.id.to_lowercase().starts_with(&filter)
    }
}

fn is_safe_name(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PsLine {
    #[serde(rename = "ID", default)]
    id: String,
    #[serde(default)]
    names: String,
    #[serde(default)]
    image: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    ports: String,
}

/// Le a saida de `docker ps -a --format '{{json .}}'`: um objeto JSON por linha. Linhas
/// invalidas sao ignoradas. Containers em execucao vem primeiro, depois por nome.
pub fn parse_ps(output: &str) -> Vec<DockerContainer> {
    let mut list: Vec<DockerContainer> = output
        .lines()
        .filter_map(|line| serde_json::from_str::<PsLine>(line.trim()).ok())
        .filter(|ps| !ps.id.is_empty())
        .map(|ps| DockerContainer {
            name: ps
                .names
                .split(',')
                .next()
                .unwrap_or_default()
                .trim()
                .to_string(),
            state: ContainerState::parse(&ps.state, &ps.status),
            id: ps.id,
            image: ps.image,
            status: ps.status,
            ports: ps.ports,
        })
        .collect();
    list.sort_by(|a, b| {
        b.state
            .is_up()
            .cmp(&a.state.is_up())
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    list
}

/// Uma linha de log ja limpa, com a hora (HH:MM:SS) quando o Docker a informou.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    pub time: String,
    pub text: String,
    pub stderr: bool,
}

/// Junta stdout e stderr de `docker logs --timestamps` na ordem do tempo e guarda as
/// ultimas `limit` linhas. Sem carimbo de tempo, a linha fica onde estava.
pub fn merge_logs(stdout: &str, stderr: &str, limit: usize) -> Vec<LogLine> {
    let mut lines: Vec<(String, LogLine)> = Vec::new();
    for (raw, is_err) in [(stdout, false), (stderr, true)] {
        for line in raw.lines() {
            let (stamp, rest) = split_timestamp(line);
            lines.push((
                stamp.to_string(),
                LogLine {
                    time: short_time(stamp),
                    text: strip_ansi(rest),
                    stderr: is_err,
                },
            ));
        }
    }
    // Ordenacao estavel: carimbos RFC 3339 do mesmo daemon comparam como texto.
    lines.sort_by(|a, b| a.0.cmp(&b.0));
    let skip = lines.len().saturating_sub(limit);
    lines.into_iter().skip(skip).map(|(_, l)| l).collect()
}

fn split_timestamp(line: &str) -> (&str, &str) {
    match line.split_once(' ') {
        Some((stamp, rest))
            if stamp.len() >= 20
                && stamp.as_bytes()[4] == b'-'
                && stamp.as_bytes()[10] == b'T'
                && stamp.ends_with('Z') =>
        {
            (stamp, rest)
        }
        _ => ("", line),
    }
}

fn short_time(stamp: &str) -> String {
    stamp.get(11..19).unwrap_or_default().to_string()
}

/// Remove sequencias ANSI (CSI e OSC) e caracteres de controle, mantendo tabulacao.
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    for n in chars.by_ref() {
                        if ('@'..='~').contains(&n) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(n) = chars.next() {
                        if n == '\u{7}' {
                            break;
                        }
                        if n == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => {
                    chars.next();
                }
            }
        } else if c == '\t' || !c.is_control() {
            out.push(c);
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DockerError {
    NotInstalled,
    DaemonDown(String),
    Failed(String),
}

impl std::fmt::Display for DockerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotInstalled => f.write_str(tr("A CLI do Docker não foi encontrada.")),
            Self::DaemonDown(_) => f.write_str(tr("O Docker não está rodando.")),
            Self::Failed(msg) => write!(f, "{msg}"),
        }
    }
}

fn classify_error(stderr: &str) -> DockerError {
    let first = stderr
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or(tr("O comando docker falhou."));
    let lower = stderr.to_lowercase();
    if lower.contains("cannot connect to the docker daemon")
        || lower.contains("is the docker daemon running")
        || lower.contains("error during connect")
        || lower.contains("failed to connect to the docker api")
        || lower.contains("docker_engine")
    {
        DockerError::DaemonDown(first.to_string())
    } else {
        DockerError::Failed(first.chars().take(300).collect())
    }
}

/// Saida de um comando docker que terminou com sucesso.
#[derive(Debug, Clone, Default)]
struct Output {
    stdout: String,
    stderr: String,
}

/// Roda `docker <args>` sem shell, com stdin fechado e prazo. No Windows nao abre console.
fn run_docker(args: &[&str], timeout: Duration) -> Result<Output, DockerError> {
    let mut cmd = ProcessCommand::new("docker");
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => DockerError::NotInstalled,
        _ => DockerError::Failed(trf(
            "Não foi possível rodar o docker: {err}",
            &[("err", &err)],
        )),
    })?;
    let out_reader = child.stdout.take().map(spawn_reader);
    let err_reader = child.stderr.take().map(spawn_reader);
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(DockerError::Failed(
                    tr("O docker demorou demais para responder.").into(),
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(30)),
            Err(err) => return Err(DockerError::Failed(err.to_string())),
        }
    };
    let collect = |r: Option<std::thread::JoinHandle<Vec<u8>>>| {
        r.and_then(|h| h.join().ok())
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default()
    };
    let output = Output {
        stdout: collect(out_reader),
        stderr: collect(err_reader),
    };
    if status.success() {
        Ok(output)
    } else {
        Err(classify_error(&output.stderr))
    }
}

fn spawn_reader<R: Read + Send + 'static>(mut r: R) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = r.read_to_end(&mut buf);
        buf
    })
}

fn load_containers() -> Result<Vec<DockerContainer>, DockerError> {
    run_docker(&["ps", "-a", "--format", "{{json .}}"], READ_TIMEOUT).map(|o| parse_ps(&o.stdout))
}

fn load_logs(id: &str) -> Result<Vec<LogLine>, DockerError> {
    let tail = LOG_TAIL.to_string();
    run_docker(
        &["logs", "--timestamps", "--tail", &tail, "--", id],
        READ_TIMEOUT,
    )
    .map(|o| merge_logs(&o.stdout, &o.stderr, LOG_TAIL))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Start,
    Stop,
    Restart,
}

impl Action {
    fn verb(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
        }
    }

    fn done(self) -> &'static str {
        match self {
            Self::Start => tr("{name} iniciado"),
            Self::Stop => tr("{name} parado"),
            Self::Restart => tr("{name} reiniciado"),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Msg {
    Close,
    Noop,
    Refresh,
    Tick,
    Filter(String),
    Loaded(u64, Result<Vec<DockerContainer>, DockerError>),
    Select(String),
    LogsLoaded(u64, String, Result<Vec<LogLine>, DockerError>),
    Run(Action, String),
    ActionDone(Action, String, Result<(), DockerError>),
    /// Abre um terminal dentro do container; tratado pelo app.
    OpenShell(String),
}

#[derive(Debug, Clone)]
struct Notice {
    text: String,
    is_error: bool,
}

#[derive(Debug, Default)]
pub struct DockerPanel {
    open: bool,
    containers: Option<Result<Vec<DockerContainer>, DockerError>>,
    loading: bool,
    generation: u64,
    filter: String,
    /// Id do container selecionado.
    selected: Option<String>,
    logs: Option<Result<Vec<LogLine>, DockerError>>,
    logs_loading: bool,
    logs_generation: u64,
    /// Acao em andamento (id do container).
    busy: Option<String>,
    notice: Option<Notice>,
}

impl DockerPanel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self) -> Task<Msg> {
        self.open = true;
        self.notice = None;
        Task::batch([self.load(), self.load_selected_logs()])
    }

    pub fn close(&mut self) {
        self.open = false;
        self.generation += 1;
        self.logs_generation += 1;
        self.loading = false;
        self.logs_loading = false;
    }

    fn load(&mut self) -> Task<Msg> {
        if self.loading {
            return Task::none();
        }
        self.loading = true;
        self.generation += 1;
        let generation = self.generation;
        Task::perform(run_blocking(load_containers), move |result| {
            Msg::Loaded(
                generation,
                result.unwrap_or_else(|| {
                    Err(DockerError::Failed(tr("Leitura interrompida.").into()))
                }),
            )
        })
    }

    fn load_selected_logs(&mut self) -> Task<Msg> {
        let Some(id) = self.selected.clone() else {
            return Task::none();
        };
        if self.logs_loading {
            return Task::none();
        }
        self.logs_loading = true;
        self.logs_generation += 1;
        let generation = self.logs_generation;
        let for_id = id.clone();
        Task::perform(run_blocking(move || load_logs(&id)), move |result| {
            Msg::LogsLoaded(
                generation,
                for_id.clone(),
                result.unwrap_or_else(|| {
                    Err(DockerError::Failed(tr("Leitura interrompida.").into()))
                }),
            )
        })
    }

    fn selected_container(&self) -> Option<&DockerContainer> {
        let id = self.selected.as_deref()?;
        match &self.containers {
            Some(Ok(list)) => list.iter().find(|c| c.id == id),
            _ => None,
        }
    }

    fn visible(&self) -> Vec<&DockerContainer> {
        match &self.containers {
            Some(Ok(list)) => list.iter().filter(|c| c.matches(&self.filter)).collect(),
            _ => Vec::new(),
        }
    }

    /// O container pedido, se existir na lista atual.
    pub fn container(&self, id: &str) -> Option<&DockerContainer> {
        match &self.containers {
            Some(Ok(list)) => list.iter().find(|c| c.id == id),
            _ => None,
        }
    }

    pub fn update(&mut self, msg: Msg) -> Task<Msg> {
        match msg {
            Msg::Close => {
                self.close();
                Task::none()
            }
            Msg::Noop | Msg::OpenShell(_) => Task::none(),
            Msg::Refresh => {
                self.notice = None;
                Task::batch([self.load(), self.load_selected_logs()])
            }
            Msg::Tick => {
                if !self.open {
                    return Task::none();
                }
                let logs = if self
                    .selected_container()
                    .is_some_and(|c| c.state == ContainerState::Running)
                {
                    self.load_selected_logs()
                } else {
                    Task::none()
                };
                Task::batch([self.load(), logs])
            }
            Msg::Filter(filter) => {
                self.filter = filter;
                let visible = self.visible();
                let hidden = self
                    .selected
                    .as_deref()
                    .is_some_and(|id| !visible.iter().any(|c| c.id == id));
                match visible.first().map(|c| c.id.clone()) {
                    Some(first) if hidden || self.selected.is_none() => {
                        self.update(Msg::Select(first))
                    }
                    _ => Task::none(),
                }
            }
            Msg::Loaded(generation, result) => {
                if generation != self.generation {
                    return Task::none();
                }
                self.loading = false;
                let first_load = !matches!(self.containers, Some(Ok(_)));
                self.containers = Some(result);
                let still_there = self
                    .selected
                    .as_deref()
                    .is_some_and(|id| self.container(id).is_some());
                if !still_there {
                    self.selected = None;
                    self.logs = None;
                    if let Some(first) = self.visible().first().map(|c| c.id.clone()) {
                        self.selected = Some(first);
                        return self.load_selected_logs();
                    }
                } else if first_load {
                    return self.load_selected_logs();
                }
                Task::none()
            }
            Msg::Select(id) => {
                if self.selected.as_deref() == Some(id.as_str()) {
                    return Task::none();
                }
                self.selected = Some(id);
                self.logs = None;
                // A leitura anterior era de outro container: libera para pedir a nova.
                self.logs_loading = false;
                self.load_selected_logs()
            }
            Msg::LogsLoaded(generation, id, result) => {
                if generation != self.logs_generation {
                    return Task::none();
                }
                self.logs_loading = false;
                if self.selected.as_deref() == Some(id.as_str()) {
                    self.logs = Some(result);
                }
                Task::none()
            }
            Msg::Run(action, id) => {
                if self.busy.is_some() {
                    return Task::none();
                }
                self.busy = Some(id.clone());
                self.notice = None;
                let for_id = id.clone();
                Task::perform(
                    run_blocking(move || {
                        run_docker(&[action.verb(), "--", &id], ACTION_TIMEOUT).map(|_| ())
                    }),
                    move |result| {
                        Msg::ActionDone(
                            action,
                            for_id.clone(),
                            result.unwrap_or_else(|| {
                                Err(DockerError::Failed(tr("Ação interrompida.").into()))
                            }),
                        )
                    },
                )
            }
            Msg::ActionDone(action, id, result) => {
                self.busy = None;
                let name = self
                    .container(&id)
                    .map(|c| c.name.clone())
                    .unwrap_or_else(|| short_id(&id).to_string());
                self.notice = Some(match result {
                    Ok(()) => Notice {
                        text: fill(action.done(), &[("name", &name)]),
                        is_error: false,
                    },
                    Err(err) => Notice {
                        text: match err {
                            DockerError::DaemonDown(_) | DockerError::NotInstalled => {
                                err.to_string()
                            }
                            DockerError::Failed(msg) => msg,
                        },
                        is_error: true,
                    },
                });
                if !self.open {
                    return Task::none();
                }
                self.logs_loading = false;
                Task::batch([self.load(), self.load_selected_logs()])
            }
        }
    }

    pub fn view(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let header = self.view_header(tokens, mono);
        let body: Element<'_, Msg> = match &self.containers {
            None => container(muted_line(tr("Lendo containers..."), tokens))
                .padding([24, 8])
                .height(Length::Fixed(520.0))
                .into(),
            Some(Err(err)) => self.view_error(err, tokens, mono),
            Some(Ok(_)) => row![
                container(self.view_list(tokens, mono))
                    .width(Length::Fixed(330.0))
                    .height(Length::Fill),
                vertical_rule(1).style(theme::hairline_rule),
                container(self.view_detail(tokens, mono))
                    .width(Length::Fill)
                    .height(Length::Fill),
            ]
            .height(Length::Fixed(520.0))
            .into(),
        };
        container(column![header, horizontal_rule(1).style(theme::hairline_rule), body].spacing(12))
            .padding(16)
            .width(Length::Fixed(1000.0))
            .style(theme::palette_card)
            .into()
    }

    fn view_header(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let mut title = row![
            icons::icon(Icon::Container, 16.0, tokens.text_secondary),
            text("Docker")
                .size(15)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if let Some(Ok(list)) = &self.containers {
            let running = list
                .iter()
                .filter(|c| c.state == ContainerState::Running)
                .count();
            title = title.push(
                text(trf(
                    "{running} em execução de {total}",
                    &[("running", &running), ("total", &list.len())],
                ))
                .font(mono)
                .size(12)
                .color(tokens.text_muted),
            );
        }
        let filter: Element<'_, Msg> = if matches!(&self.containers, Some(Ok(_))) {
            text_input(tr("Filtrar por nome ou imagem"), &self.filter)
                .id(text_input::Id::new(FILTER_INPUT_ID))
                .on_input(Msg::Filter)
                .font(tokens.font_regular())
                .size(12.5)
                .padding([5, 8])
                .width(Length::Fixed(240.0))
                .style(theme::command_input_style)
                .into()
        } else {
            horizontal_space().width(0).into()
        };
        let notice: Element<'_, Msg> = match &self.notice {
            Some(n) => text(n.text.clone())
                .font(tokens.font_regular())
                .size(12.5)
                .color(if n.is_error {
                    tokens.danger
                } else {
                    tokens.success
                })
                .into(),
            None => horizontal_space().width(0).into(),
        };
        let refresh_color = if self.loading || self.logs_loading || self.busy.is_some() {
            tokens.accent
        } else {
            tokens.text_muted
        };
        row![
            title,
            horizontal_space(),
            notice,
            filter,
            button(icons::icon(Icon::Refresh, 14.0, refresh_color))
                .padding([6, 6])
                .style(theme::icon_ghost_button)
                .on_press(Msg::Refresh),
            button(icons::icon(Icon::Close, 14.0, tokens.text_muted))
                .padding([6, 6])
                .style(theme::icon_ghost_button)
                .on_press(Msg::Close),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    }

    fn view_error(&self, err: &DockerError, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let mut col = column![text(err.to_string())
            .font(tokens.font_regular())
            .size(13)
            .color(tokens.text_secondary)]
        .spacing(6);
        match err {
            DockerError::NotInstalled => {
                col = col.push(muted_line(
                    tr("Instale o Docker e deixe o comando docker no PATH para usar este painel."),
                    tokens,
                ));
            }
            DockerError::DaemonDown(detail) => {
                col = col.push(muted_line(
                    tr("Abra o Docker Desktop ou inicie o serviço do Docker e atualize."),
                    tokens,
                ));
                col = col.push(
                    text(detail.clone())
                        .font(mono)
                        .size(11.5)
                        .color(tokens.text_muted),
                );
            }
            DockerError::Failed(_) => {}
        }
        container(col)
            .padding([24, 8])
            .height(Length::Fixed(520.0))
            .into()
    }

    fn view_list(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let visible = self.visible();
        let mut list = Column::new().spacing(2).padding([0, 8]);
        if visible.is_empty() {
            let msg = if self.filter.trim().is_empty() {
                tr("Nenhum container")
            } else {
                tr("Nenhum container com esse filtro")
            };
            list = list.push(container(muted_line(msg, tokens)).padding([12, 6]));
        }
        for c in visible {
            let selected = self.selected.as_deref() == Some(c.id.as_str());
            let label = row![
                state_dot(c.state, tokens),
                column![
                    text(c.name.clone())
                        .font(tokens.font_medium())
                        .size(13)
                        .color(tokens.text_primary)
                        .wrapping(Wrapping::None),
                    text(c.image.clone())
                        .font(mono)
                        .size(11.5)
                        .color(tokens.text_muted)
                        .wrapping(Wrapping::None),
                ]
                .spacing(1),
            ]
            .spacing(10)
            .align_y(Alignment::Center);
            list = list.push(
                button(label)
                    .width(Length::Fill)
                    .padding([5, 8])
                    .style(theme::palette_row_button(selected))
                    .on_press(Msg::Select(c.id.clone())),
            );
        }
        scrollable(list)
            .style(theme::subtle_scrollbar)
            .height(Length::Fill)
            .into()
    }

    fn view_detail(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let Some(c) = self.selected_container() else {
            return container(muted_line(tr("Selecione um container"), tokens))
                .padding([12, 16])
                .into();
        };
        let busy = self.busy.is_some();
        let small = |label: &'static str| text(label).font(tokens.font_regular()).size(12);
        let mut actions = row![].spacing(6).align_y(Alignment::Center);
        let toggle = if c.state.is_up() {
            (Action::Stop, tr("Parar"))
        } else {
            (Action::Start, tr("Iniciar"))
        };
        actions = actions.push(
            button(small(toggle.1))
                .padding([3, 10])
                .style(theme::secondary_button)
                .on_press_maybe((!busy).then(|| Msg::Run(toggle.0, c.id.clone()))),
        );
        if c.state.is_up() {
            actions = actions.push(
                button(small(tr("Reiniciar")))
                    .padding([3, 10])
                    .style(theme::secondary_button)
                    .on_press_maybe((!busy).then(|| Msg::Run(Action::Restart, c.id.clone()))),
            );
        }
        let can_exec = c.state == ContainerState::Running && c.exec_target().is_some();
        actions = actions.push(
            button(
                row![
                    icons::icon(Icon::Terminal, 12.0, tokens.text_secondary),
                    small("Terminal"),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([3, 10])
            .style(theme::secondary_button)
            .on_press_maybe(can_exec.then(|| Msg::OpenShell(c.id.clone()))),
        );

        let head = row![
            column![
                row![
                    text(c.name.clone())
                        .font(tokens.font_semibold())
                        .size(14)
                        .color(tokens.text_primary)
                        .wrapping(Wrapping::None),
                    text(c.state.label())
                        .font(tokens.font_regular())
                        .size(11.5)
                        .color(state_color(c.state, tokens)),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                text(format!("{}  {}", short_id(&c.id), c.image))
                    .font(mono)
                    .size(11.5)
                    .color(tokens.text_muted)
                    .wrapping(Wrapping::None),
            ]
            .spacing(2),
            horizontal_space(),
            actions,
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let mut facts = column![text(c.status.clone())
            .font(tokens.font_regular())
            .size(12)
            .color(tokens.text_secondary)]
        .spacing(2);
        if !c.ports.trim().is_empty() {
            facts = facts.push(
                text(c.ports.clone())
                    .font(mono)
                    .size(11.5)
                    .color(tokens.text_muted)
                    .wrapping(Wrapping::WordOrGlyph),
            );
        }

        let logs_title = row![
            text("Logs")
                .font(tokens.font_medium())
                .size(11.5)
                .color(tokens.text_muted),
            text(trf("últimas {count} linhas", &[("count", &LOG_TAIL)]))
                .font(tokens.font_regular())
                .size(11.5)
                .color(tokens.text_muted),
        ]
        .spacing(8);

        let logs: Element<'_, Msg> = match &self.logs {
            None => muted_line(tr("Carregando logs..."), tokens).into(),
            Some(Err(err)) => muted_line(err.to_string(), tokens).into(),
            Some(Ok(lines)) if lines.is_empty() => muted_line(tr("Sem logs"), tokens).into(),
            Some(Ok(lines)) => view_log_lines(lines, tokens, mono),
        };

        column![
            container(head).padding([0, 16]),
            container(facts).padding([0, 16]),
            container(horizontal_rule(1).style(theme::hairline_rule)).padding([0, 16]),
            container(logs_title).padding([0, 16]),
            container(logs)
                .padding(iced::Padding {
                    top: 0.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 8.0,
                })
                .height(Length::Fill),
        ]
        .spacing(10)
        .into()
    }
}

fn view_log_lines<'a>(lines: &'a [LogLine], tokens: ThemeTokens, mono: Font) -> Element<'a, Msg> {
    let mut col = Column::new().spacing(1).padding(iced::Padding {
        top: 0.0,
        right: 12.0,
        bottom: 4.0,
        left: 8.0,
    });
    for line in lines {
        let mut r = row![].spacing(10);
        if !line.time.is_empty() {
            r = r.push(
                text(line.time.clone())
                    .font(mono)
                    .size(11.5)
                    .color(tokens.text_muted),
            );
        }
        r = r.push(
            text(line.text.clone())
                .font(mono)
                .size(12)
                .color(if line.stderr {
                    tokens.warning
                } else {
                    tokens.text_primary
                })
                .wrapping(Wrapping::WordOrGlyph),
        );
        col = col.push(r);
    }
    scrollable(col)
        .anchor_bottom()
        .style(theme::subtle_scrollbar)
        .height(Length::Fill)
        .into()
}

fn state_color(state: ContainerState, tokens: ThemeTokens) -> Color {
    match state {
        ContainerState::Running => tokens.success,
        ContainerState::Paused | ContainerState::Restarting => tokens.warning,
        _ => tokens.text_muted,
    }
}

fn state_dot<'a>(state: ContainerState, tokens: ThemeTokens) -> Element<'a, Msg> {
    let color = state_color(state, tokens);
    container(horizontal_space().width(0))
        .width(Length::Fixed(7.0))
        .height(Length::Fixed(7.0))
        .style(move |_| container::Style {
            background: Some(color.into()),
            border: iced::Border {
                radius: 4.0.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into()
}

fn short_id(id: &str) -> &str {
    id.get(..12).unwrap_or(id)
}

fn muted_line<'a>(content: impl text::IntoFragment<'a>, tokens: ThemeTokens) -> text::Text<'a> {
    text(content)
        .font(tokens.font_regular())
        .size(12.5)
        .color(tokens.text_muted)
}

/// Linha digitada no shell da nova aba para entrar no container. So aceita nomes no padrao
/// do Docker, entao serve igual em bash, PowerShell e cmd.
pub fn exec_line(target: &str) -> Option<String> {
    is_safe_name(target).then(|| format!("docker exec -it {target} sh"))
}

/// Roda `f` numa thread dedicada e devolve o resultado sem bloquear o executor da UI.
async fn run_blocking<T, F>(f: F) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (tx, rx) = iced::futures::channel::oneshot::channel();
    std::thread::Builder::new()
        .name("orbit-docker".into())
        .spawn(move || {
            let _ = tx.send(f());
        })
        .ok()?;
    rx.await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PS: &str = r#"{"Command":"\"nginx\"","CreatedAt":"2024","ID":"aaa111bbb222","Image":"nginx:1.27","Labels":"","LocalVolumes":"0","Mounts":"","Names":"web","Networks":"bridge","Ports":"0.0.0.0:8080->80/tcp","RunningFor":"2 hours ago","Size":"0B","State":"running","Status":"Up 2 hours"}
{"ID":"ccc333","Image":"postgres:16","Names":"db","Ports":"","State":"exited","Status":"Exited (0) 3 days ago"}
not json
{"ID":"ddd444","Image":"redis","Names":"cache","Ports":"","Status":"Up 5 minutes (Paused)"}
{"ID":"eee555","Image":"alpine","Names":"Zeta","Ports":"","State":"running","Status":"Up 1 second"}"#;

    #[test]
    fn parses_ps_lines_and_orders_running_first() {
        let list = parse_ps(PS);
        let names: Vec<_> = list.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["cache", "web", "Zeta", "db"]);
        assert_eq!(list[1].state, ContainerState::Running);
        assert_eq!(list[1].ports, "0.0.0.0:8080->80/tcp");
        assert_eq!(list[0].state, ContainerState::Paused);
        assert_eq!(list[3].state, ContainerState::Exited);
    }

    #[test]
    fn state_falls_back_to_status_text() {
        assert_eq!(
            ContainerState::parse("", "Up 3 minutes"),
            ContainerState::Running
        );
        assert_eq!(
            ContainerState::parse("", "Exited (1) 2 hours ago"),
            ContainerState::Exited
        );
        assert_eq!(
            ContainerState::parse("", "Created"),
            ContainerState::Created
        );
        assert_eq!(
            ContainerState::parse("Restarting", ""),
            ContainerState::Restarting
        );
    }

    #[test]
    fn merges_streams_by_timestamp_and_keeps_the_tail() {
        let out = "2024-05-01T10:00:00.100000000Z started\n2024-05-01T10:00:02.000000000Z \u{1b}[32mready\u{1b}[0m\n";
        let err = "2024-05-01T10:00:01.000000000Z warning: slow\n";
        let lines = merge_logs(out, err, 10);
        let texts: Vec<_> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["started", "warning: slow", "ready"]);
        assert!(lines[1].stderr);
        assert_eq!(lines[2].time, "10:00:02");

        let tail = merge_logs(out, err, 2);
        assert_eq!(tail.len(), 2);
        assert_eq!(tail[1].text, "ready");
    }

    #[test]
    fn lines_without_timestamp_are_kept() {
        let lines = merge_logs("plain line\n", "", 10);
        assert_eq!(lines[0].time, "");
        assert_eq!(lines[0].text, "plain line");
    }

    #[test]
    fn strips_ansi_and_control_characters() {
        assert_eq!(strip_ansi("\u{1b}[1;31merro\u{1b}[0m\tok\u{7}"), "erro\tok");
        assert_eq!(strip_ansi("\u{1b}]0;title\u{7}texto"), "texto");
    }

    #[test]
    fn classifies_daemon_errors() {
        let err = classify_error(
            "Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?\n",
        );
        assert!(matches!(err, DockerError::DaemonDown(_)));
        // Texto das CLIs mais novas (28+).
        let err = classify_error(
            "failed to connect to the docker API at unix:///var/run/docker.sock; check if the path is correct and if the daemon is running: dial unix /var/run/docker.sock: connect: no such file or directory\n",
        );
        assert!(matches!(err, DockerError::DaemonDown(_)));
        let err = classify_error("Error response from daemon: No such container: x\n");
        assert_eq!(
            err,
            DockerError::Failed("Error response from daemon: No such container: x".into())
        );
    }

    #[test]
    fn exec_line_only_accepts_docker_names() {
        assert_eq!(
            exec_line("web-1").as_deref(),
            Some("docker exec -it web-1 sh")
        );
        assert_eq!(exec_line("x; rm -rf /"), None);
        assert_eq!(exec_line("-it"), None);
        let c = DockerContainer {
            id: "abc123".into(),
            name: "bad name".into(),
            image: String::new(),
            status: String::new(),
            state: ContainerState::Running,
            ports: String::new(),
        };
        assert_eq!(c.exec_target(), Some("abc123"));
    }

    #[test]
    fn filter_matches_name_image_and_id_prefix() {
        let list = parse_ps(PS);
        let web = list.iter().find(|c| c.name == "web").unwrap();
        assert!(web.matches("WEB"));
        assert!(web.matches("nginx"));
        assert!(web.matches("aaa1"));
        assert!(!web.matches("postgres"));
    }

    #[test]
    fn filtering_out_the_selection_selects_the_first_visible() {
        let mut panel = DockerPanel {
            open: true,
            containers: Some(Ok(parse_ps(PS))),
            selected: Some("aaa111bbb222".into()),
            ..Default::default()
        };
        let _ = panel.update(Msg::Filter("postgres".into()));
        assert_eq!(panel.selected.as_deref(), Some("ccc333"));
        let _ = panel.update(Msg::Filter("nada".into()));
        assert_eq!(panel.selected.as_deref(), Some("ccc333"));
    }

    #[test]
    fn stale_results_are_dropped() {
        let mut panel = DockerPanel {
            open: true,
            generation: 2,
            loading: true,
            ..Default::default()
        };
        let _ = panel.update(Msg::Loaded(1, Ok(parse_ps(PS))));
        assert!(panel.containers.is_none());
        let _ = panel.update(Msg::Loaded(2, Ok(parse_ps(PS))));
        assert_eq!(
            panel.containers.as_ref().unwrap().as_ref().unwrap().len(),
            4
        );
        // O primeiro da lista fica selecionado.
        assert_eq!(panel.selected.as_deref(), Some("ddd444"));
    }
}
