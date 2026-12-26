//! Tela "Skills e agentes": o que os agentes leem do projeto aberto e da pasta do usuário, com
//! criar, abrir no editor e mandar para a lixeira. Servidores MCP e hooks só aparecem na lista.

use std::path::{Path, PathBuf};

use iced::widget::text::Wrapping;
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, row, scrollable, text,
    text_input, Column, Row,
};
use iced::{Alignment, Element, Length, Task};
use orbit_core::agent_library::{
    self as library, Homes, Item, Kind, Library, Place, Problem, Scope,
};
use orbit_core::AgentKind;

use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

/// Letras de uma descrição na lista; o texto inteiro está no arquivo.
const MAX_DESCRIPTION: usize = 160;

#[derive(Debug, Clone)]
pub enum Msg {
    Tick,
    Refresh,
    Loaded(u64, Box<Library>),
    Show(Kind),
    Query(String),
    New,
    FormScope(Scope),
    FormPlace(PathBuf),
    Name(String),
    Description(String),
    Create,
    Created(Result<PathBuf, String>),
    Edit(PathBuf),
    /// Mostra ou esconde os outros arquivos de uma skill.
    Files(PathBuf),
    /// Pergunta antes de abrir um arquivo que pode ter senhas.
    AskConfig(usize),
    AskDelete(PathBuf),
    Delete,
    Deleted(Result<String, String>),
    Cancel,
    /// Esc: fecha a pergunta, depois o formulário, depois a busca, depois a tela.
    Back,
    Close,
    Noop,
}

/// O que a tela pede ao app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    None,
    Closed,
    /// Abrir no editor e fechar a tela.
    Open(PathBuf),
    /// Conferir se algo aqui dentro está aberto sem salvar e chamar [`LibraryPanel::delete`].
    Delete(PathBuf),
}

struct Form {
    scope: Scope,
    place: Option<PathBuf>,
    name: String,
    description: String,
}

/// Uma pergunta aberta num item da lista.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Asking {
    Delete(PathBuf),
    /// Posição do item na lista: vários servidores dividem o mesmo arquivo.
    Config(usize),
}

pub struct LibraryPanel {
    open: bool,
    cwd: Option<PathBuf>,
    homes: Homes,
    generation: u64,
    library: Option<Library>,
    kind: Kind,
    query: String,
    form: Option<Form>,
    asking: Option<Asking>,
    files_of: Option<PathBuf>,
    busy: bool,
    notice: Option<(String, bool)>,
}

impl Default for LibraryPanel {
    fn default() -> Self {
        Self {
            open: false,
            cwd: None,
            homes: Homes::default(),
            generation: 0,
            library: None,
            kind: Kind::Skill,
            query: String::new(),
            form: None,
            asking: None,
            files_of: None,
            busy: false,
            notice: None,
        }
    }
}

fn perform<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
    done: impl Fn(T) -> Msg + Send + 'static,
) -> Task<Msg> {
    Task::perform(crate::git_panel::run_blocking(f), move |out| {
        out.map_or(Msg::Noop, &done)
    })
}

pub fn agent_name(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Claude => "Claude Code",
        AgentKind::Codex => "Codex",
        AgentKind::Agy => "Antigravity",
        AgentKind::Copilot => "GitHub Copilot",
        AgentKind::OpenCode => "OpenCode",
        AgentKind::Qwen => "Qwen Code",
    }
}

/// "Claude Code, Codex e Antigravity".
fn agent_names(agents: &[AgentKind]) -> String {
    let names: Vec<&str> = agents.iter().map(|a| agent_name(*a)).collect();
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => trf(
            "{names} e {last}",
            &[("names", &rest.join(", ")), ("last", last)],
        ),
        _ => names.concat(),
    }
}

fn kind_title(kind: Kind) -> &'static str {
    match kind {
        Kind::Skill => "Skills",
        Kind::Agent => tr("Agentes"),
        Kind::Command => tr("Comandos"),
        Kind::Instructions => tr("Instruções"),
        Kind::Mcp => "MCP",
        Kind::Hook => "Hooks",
    }
}

fn kind_help(kind: Kind) -> &'static str {
    match kind {
        Kind::Skill => tr("Passo a passo que o agente carrega sozinho quando a tarefa pede."),
        Kind::Agent => tr("Ajudantes com um papel próprio, que o agente principal chama."),
        Kind::Command => tr("Pedidos prontos, que você chama com / no agente."),
        Kind::Instructions => tr("O que os agentes leem no começo de cada conversa."),
        Kind::Mcp => {
            tr("Ferramentas externas dos agentes. Aqui só dá para ver; as senhas ficam escondidas.")
        }
        Kind::Hook => tr("Programas que o agente roda sozinho em certos momentos. Aqui só dá para ver; as senhas ficam escondidas."),
    }
}

fn new_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Agent => tr("Novo agente"),
        Kind::Command => tr("Novo comando"),
        Kind::Instructions => tr("Novas instruções"),
        _ => tr("Nova skill"),
    }
}

fn problem_text(problem: Problem) -> &'static str {
    match problem {
        Problem::BrokenLink => tr("O atalho aponta para algo que não existe mais."),
        Problem::NetworkLink => {
            tr("É um atalho para outro computador, e o Orbit não abre por segurança.")
        }
        Problem::Unreadable => tr("Não deu para ler este arquivo."),
        Problem::Invalid => tr("O agente não entende este arquivo: há um erro no TOML."),
        Problem::NoName => tr("Falta o nome (name) no começo do arquivo, então o agente o ignora."),
        Problem::NoDescription => {
            tr("Falta a descrição, e é por ela que o agente sabe quando usar.")
        }
    }
}

fn shorten(value: &str) -> String {
    if value.chars().count() <= MAX_DESCRIPTION {
        return value.to_string();
    }
    let cut: String = value.chars().take(MAX_DESCRIPTION).collect();
    format!("{}…", cut.trim_end())
}

impl LibraryPanel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, cwd: Option<PathBuf>, homes: Homes) -> Task<Msg> {
        if self.cwd != cwd || self.homes != homes {
            self.library = None;
        }
        self.open = true;
        self.cwd = cwd;
        self.homes = homes;
        self.query.clear();
        self.notice = None;
        self.settle();
        Task::batch([self.load(), text_input::focus(search_id())])
    }

    pub fn close(&mut self) {
        self.open = false;
        self.generation += 1;
        self.settle();
    }

    /// Fecha formulário, pergunta e lista de arquivos.
    fn settle(&mut self) {
        self.form = None;
        self.asking = None;
        self.files_of = None;
    }

    fn load(&mut self) -> Task<Msg> {
        self.generation += 1;
        let generation = self.generation;
        let (cwd, homes) = (self.cwd.clone(), self.homes.clone());
        perform(
            move || library::scan(cwd.as_deref(), &homes),
            move |found| Msg::Loaded(generation, Box::new(found)),
        )
    }

    fn items(&self) -> &[Item] {
        self.library.as_ref().map_or(&[], |l| &l.items)
    }

    fn project(&self) -> Option<&Path> {
        self.library.as_ref()?.project.as_deref()
    }

    fn short(&self, path: &Path) -> String {
        self.homes.short(path, self.project())
    }

    /// Lugares em que dá para criar um item deste tipo.
    fn new_places(&self, scope: Scope) -> Vec<&Place> {
        let places = self.library.as_ref().map_or(&[] as &[Place], |l| &l.places);
        places
            .iter()
            .filter(|p| p.kind == self.kind && p.scope == scope && p.can_create)
            .filter(|p| !p.is_single() || p.path.symlink_metadata().is_err())
            .collect()
    }

    fn form_place(&self) -> Option<&Place> {
        let form = self.form.as_ref()?;
        let places = self.new_places(form.scope);
        let chosen = places
            .iter()
            .find(|p| Some(&p.path) == form.place.as_ref())
            .copied();
        chosen.or_else(|| places.first().copied())
    }

    /// O que falta para criar, com o lugar, o nome e a descrição já conferidos.
    fn ready(&self) -> Option<(Place, String, String)> {
        let form = self.form.as_ref()?;
        let place = self.form_place()?;
        let name = if place.is_single() {
            String::new()
        } else {
            library::clean_name(&form.name)?
        };
        let description = form.description.trim().to_string();
        let needed = matches!(self.kind, Kind::Skill | Kind::Agent);
        (!needed || !description.is_empty()).then(|| (place.clone(), name, description))
    }

    fn matches(&self, item: &Item) -> bool {
        let query = crate::settings_ui::fold(&self.query);
        let all = crate::settings_ui::fold(&format!(
            "{} {} {} {}",
            item.name,
            item.description,
            self.short(&item.file),
            agent_names(&item.agents)
        ));
        query.split_whitespace().all(|word| all.contains(word))
    }

    pub fn update(&mut self, msg: Msg) -> (Outcome, Task<Msg>) {
        let nothing = (Outcome::None, Task::none());
        match msg {
            Msg::Noop => {}
            Msg::Close => {
                self.close();
                return (Outcome::Closed, Task::none());
            }
            Msg::Back => {
                if self.asking.take().is_some() || self.form.take().is_some() {
                    return (Outcome::None, self.load());
                }
                if !self.query.is_empty() {
                    self.query.clear();
                    return nothing;
                }
                self.close();
                return (Outcome::Closed, Task::none());
            }
            // Uma lista nova embaixo de uma pergunta trocaria o item perguntado.
            Msg::Tick if self.busy || self.form.is_some() || self.asking.is_some() => {}
            Msg::Tick | Msg::Refresh => return (Outcome::None, self.load()),
            Msg::Loaded(generation, found) => {
                if generation == self.generation {
                    self.asking = None;
                    self.library = Some(*found);
                }
            }
            Msg::Show(kind) => {
                self.kind = kind;
                self.settle();
                self.notice = None;
            }
            Msg::Query(query) => {
                self.query = query;
                self.asking = None;
            }
            Msg::New => {
                let scope = if self.project().is_some() {
                    Scope::Project
                } else {
                    Scope::User
                };
                self.settle();
                self.notice = None;
                self.form = Some(Form {
                    scope,
                    place: None,
                    name: String::new(),
                    description: String::new(),
                });
                return (Outcome::None, text_input::focus(name_id()));
            }
            Msg::FormScope(scope) => {
                // Continua no mesmo agente quando ele tem um lugar nos dois níveis.
                let agents = self.form_place().map(|p| p.agents);
                let place = self
                    .new_places(scope)
                    .into_iter()
                    .find(|p| Some(p.agents) == agents)
                    .map(|p| p.path.clone());
                if let Some(form) = &mut self.form {
                    form.scope = scope;
                    form.place = place;
                }
            }
            Msg::FormPlace(path) => {
                if let Some(form) = &mut self.form {
                    form.place = Some(path);
                }
            }
            Msg::Name(name) => {
                if let Some(form) = &mut self.form {
                    form.name = name;
                }
            }
            Msg::Description(description) => {
                if let Some(form) = &mut self.form {
                    form.description = description;
                }
            }
            Msg::Create => {
                let (Some((place, name, description)), false) = (self.ready(), self.busy) else {
                    // Enter no nome leva à descrição, que é o que falta.
                    return (Outcome::None, text_input::focus(description_id()));
                };
                self.busy = true;
                self.notice = None;
                let task = perform(
                    move || library::create(&place, &name, &description),
                    Msg::Created,
                );
                return (Outcome::None, task);
            }
            Msg::Created(result) => {
                self.busy = false;
                match result {
                    Ok(path) => return (Outcome::Open(path), Task::none()),
                    Err(err) => self.notice = Some((err, true)),
                }
            }
            Msg::Edit(path) => return (Outcome::Open(path), Task::none()),
            Msg::Files(root) => {
                self.files_of = (self.files_of.as_ref() != Some(&root)).then_some(root);
            }
            Msg::AskConfig(index) => self.ask(Asking::Config(index)),
            Msg::AskDelete(root) => {
                self.ask(Asking::Delete(root));
                self.notice = None;
            }
            Msg::Cancel => {
                self.asking = None;
                self.form = None;
                return (Outcome::None, self.load());
            }
            Msg::Delete => {
                if let (Some(Asking::Delete(root)), false) = (&self.asking, self.busy) {
                    return (Outcome::Delete(root.clone()), Task::none());
                }
            }
            Msg::Deleted(result) => {
                self.busy = false;
                self.asking = None;
                self.notice = Some(match result {
                    Ok(text) => (text, false),
                    Err(err) => (err, true),
                });
                return (Outcome::None, self.load());
            }
        }
        nothing
    }

    /// Abre uma pergunta. Uma leitura que já estava em andamento é descartada, porque a chegada dela
    /// fecharia a pergunta.
    fn ask(&mut self, asking: Asking) {
        self.generation += 1;
        self.asking = Some(asking);
    }

    /// O item da pergunta aberta é só um atalho: o arquivo de verdade fica.
    pub fn deletes_only_a_link(&self) -> bool {
        self.asked().is_some_and(|item| item.link.is_some())
    }

    fn asked(&self) -> Option<&Item> {
        let Some(Asking::Delete(root)) = &self.asking else {
            return None;
        };
        self.items().iter().find(|i| i.root.as_ref() == Some(root))
    }

    /// Apaga o item da pergunta aberta.
    pub fn delete(&mut self) -> Task<Msg> {
        let Some(item) = self.asked().cloned() else {
            return Task::none();
        };
        self.busy = true;
        perform(
            move || {
                library::remove(&item, crate::explorer::trash_entry)?;
                let name = &item.name;
                Ok(if item.link.is_some() {
                    trf(
                        "Atalho {name} apagado. O original ficou.",
                        &[("name", name)],
                    )
                } else {
                    trf("{name} foi para a lixeira.", &[("name", name)])
                })
            },
            Msg::Deleted,
        )
    }

    pub fn refuse(&mut self, reason: String) {
        self.asking = None;
        self.notice = Some((reason, true));
    }

    pub fn view(&self, tokens: ThemeTokens) -> Element<'_, Msg> {
        let header = row![
            icons::icon(Icon::Package, 15.0, tokens.text_secondary),
            text(tr("Skills e agentes"))
                .size(15)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
            horizontal_space(),
            button(icons::icon(Icon::Refresh, 14.0, tokens.text_secondary))
                .padding(5)
                .style(theme::icon_ghost_button)
                .on_press_maybe((!self.busy).then_some(Msg::Refresh)),
            button(icons::icon(Icon::Close, 14.0, tokens.text_secondary))
                .padding(5)
                .style(theme::icon_ghost_button)
                .on_press(Msg::Close),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut tabs = Row::new().spacing(6);
        for kind in Kind::ALL {
            let count = self.items().iter().filter(|i| i.kind == kind).count();
            let label = if count == 0 {
                kind_title(kind).to_string()
            } else {
                format!("{} {count}", kind_title(kind))
            };
            tabs = tabs.push(
                button(text(label).size(12).font(tokens.font_regular()))
                    .padding([5, 10])
                    .style(theme::choice_button(kind == self.kind))
                    .on_press(Msg::Show(kind)),
            );
        }

        let mut body = column![
            header,
            tabs.wrap(),
            small(kind_help(self.kind), tokens).color(tokens.text_muted)
        ]
        .spacing(10);
        if let Some((notice, is_error)) = &self.notice {
            let color = if *is_error {
                tokens.danger
            } else {
                tokens.success
            };
            body = body.push(small(notice.clone(), tokens).color(color));
        }
        body = body.push(horizontal_rule(1).style(theme::hairline_rule));
        body = body.push(match (&self.form, &self.library) {
            (_, None) => small(tr("Lendo as pastas…"), tokens)
                .color(tokens.text_muted)
                .into(),
            (Some(form), Some(_)) => self.view_form(form, tokens),
            (None, Some(found)) => self.view_list(found, tokens),
        });
        container(body)
            .padding(16)
            .width(Length::Fixed(820.0))
            .max_height(680.0)
            .style(theme::palette_card)
            .into()
    }

    fn action<'a>(&self, label: &'a str, msg: Msg, tokens: ThemeTokens) -> Element<'a, Msg> {
        button(small(label, tokens))
            .padding([4, 10])
            .style(theme::secondary_button)
            .on_press_maybe((!self.busy).then_some(msg))
            .into()
    }

    fn view_list<'a>(&'a self, found: &'a Library, tokens: ThemeTokens) -> Element<'a, Msg> {
        let mut top = row![
            text_input(tr("Buscar por nome, descrição ou agente"), &self.query)
                .id(search_id())
                .on_input(Msg::Query)
                .padding([6, 10])
                .size(12)
                .font(tokens.font_regular())
                .style(theme::command_input_style)
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if self.kind.is_file() {
            top = top.push(
                button(small(new_label(self.kind), tokens))
                    .padding([6, 12])
                    .style(theme::primary_button)
                    .on_press_maybe((!self.busy).then_some(Msg::New)),
            );
        }

        let mut list = Column::new().spacing(6);
        for scope in [Scope::Project, Scope::User] {
            let title = match (scope, &found.project) {
                (Scope::Project, None) => continue,
                (Scope::Project, Some(dir)) => {
                    let name = dir.file_name().unwrap_or(dir.as_os_str());
                    trf(
                        "Projeto {name}",
                        &[("name", &name.to_string_lossy().into_owned())],
                    )
                }
                (Scope::User, _) => tr("Usuário: vale em todos os projetos").to_string(),
            };
            list = list.push(
                container(
                    text(title)
                        .size(12)
                        .font(tokens.font_medium())
                        .color(tokens.text_secondary),
                )
                .padding([4, 0]),
            );
            let mut any = false;
            for (index, item) in found.items.iter().enumerate() {
                if item.kind == self.kind && item.scope == scope && self.matches(item) {
                    any = true;
                    list = list.push(self.view_item(index, item, tokens));
                }
            }
            if !any {
                let empty = if self.query.trim().is_empty() {
                    tr("Nada aqui ainda.")
                } else {
                    tr("Nada com essa busca.")
                };
                list = list.push(small(empty, tokens).color(tokens.text_muted));
            }
        }
        if !self.kind.is_file() {
            for path in &found.unreadable {
                let text = trf(
                    "Não deu para ler {path}: há um erro no arquivo.",
                    &[("path", &self.short(path))],
                );
                list = list.push(small(text, tokens).color(tokens.warning));
            }
        }
        column![
            top,
            scrollable(container(list).padding(iced::Padding {
                right: 10.0,
                ..iced::Padding::ZERO
            }))
            .style(theme::subtle_scrollbar)
            .height(Length::Shrink)
        ]
        .spacing(10)
        .into()
    }

    fn view_item<'a>(
        &'a self,
        index: usize,
        item: &'a Item,
        tokens: ThemeTokens,
    ) -> Element<'a, Msg> {
        let mut origin = Row::new().spacing(5).align_y(Alignment::Center);
        for agent in &item.agents {
            origin = origin.push(icons::icon(
                icons::agent_icon(*agent),
                13.0,
                tokens.text_secondary,
            ));
        }
        origin = origin.push(small(agent_names(&item.agents), tokens).color(tokens.text_secondary));
        let mut title = row![
            text(&item.name)
                .size(13)
                .font(tokens.font_medium())
                .color(tokens.text_primary)
                .wrapping(Wrapping::WordOrGlyph),
            origin
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        if item.off {
            title = title.push(small(tr("desligado"), tokens).color(tokens.text_muted));
        }

        let mut about = column![title].spacing(3).width(Length::Fill);
        if !item.description.is_empty() {
            about = about.push(
                small(shorten(&item.description), tokens)
                    .color(tokens.text_secondary)
                    .wrapping(Wrapping::WordOrGlyph),
            );
        }
        let shown = item.root.as_ref().unwrap_or(&item.file);
        about = about.push(
            small(self.short(shown), tokens)
                .color(tokens.text_muted)
                .wrapping(Wrapping::WordOrGlyph),
        );
        if let Some(target) = &item.link {
            let text = trf(
                "Atalho para {path}",
                &[("path", &self.homes.short(target, self.project()))],
            );
            about = about.push(small(text, tokens).color(tokens.text_muted));
        }
        if let Some(problem) = item.problem {
            about = about.push(small(problem_text(problem), tokens).color(tokens.warning));
        }
        if item.shadowed {
            let text = if item.scope == Scope::Project {
                tr("O Claude Code usa a do usuário, que tem o mesmo nome.")
            } else {
                tr("Neste projeto, o Claude Code usa o do projeto, que tem o mesmo nome.")
            };
            about = about.push(small(text, tokens).color(tokens.warning));
        }

        let mut buttons = Row::new().spacing(6).align_y(Alignment::Center);
        let opens = !matches!(
            item.problem,
            Some(Problem::BrokenLink | Problem::NetworkLink | Problem::Unreadable)
        );
        if let Some(root) = &item.root {
            if !item.extra.is_empty() {
                let label = if item.extra.len() == 1 {
                    tr("1 arquivo").to_string()
                } else {
                    trf("{n} arquivos", &[("n", &item.extra.len())])
                };
                buttons = buttons.push(
                    button(small(label, tokens))
                        .padding([4, 10])
                        .style(theme::secondary_button)
                        .on_press(Msg::Files(root.clone())),
                );
            }
            if opens {
                buttons =
                    buttons.push(self.action(tr("Editar"), Msg::Edit(item.file.clone()), tokens));
            }
            buttons = buttons.push(self.action(tr("Apagar"), Msg::AskDelete(root.clone()), tokens));
        } else if item.file != self.homes.claude_json {
            buttons = buttons.push(self.action(tr("Abrir arquivo"), Msg::AskConfig(index), tokens));
        }

        let mut card =
            column![row![about, buttons].spacing(12).align_y(Alignment::Center)].spacing(8);
        if item.root.is_none() && item.file == self.homes.claude_json {
            let text = tr("O Claude Code regrava este arquivo o tempo todo. Mude com claude mcp, no terminal.");
            card = card.push(small(text, tokens).color(tokens.text_muted));
        }
        if item.root.is_some() && self.files_of == item.root {
            card = card.push(self.view_files(item, tokens));
        }
        match &self.asking {
            Some(Asking::Delete(root)) if item.root.as_ref() == Some(root) => {
                card = card.push(self.view_delete(item, tokens));
            }
            Some(Asking::Config(asked)) if *asked == index => {
                let text = tr("Este arquivo pode ter senhas e chaves, e o editor mostra tudo o que está nele.");
                card = card
                    .push(horizontal_rule(1).style(theme::hairline_rule))
                    .push(small(text, tokens).color(tokens.warning))
                    .push(
                        row![
                            self.action(
                                tr("Abrir mesmo assim"),
                                Msg::Edit(item.file.clone()),
                                tokens
                            ),
                            self.action(tr("Cancelar"), Msg::Cancel, tokens)
                        ]
                        .spacing(8),
                    );
            }
            _ => {}
        }
        container(card)
            .width(Length::Fill)
            .padding([10, 12])
            .style(theme::settings_section_card)
            .into()
    }

    fn view_files<'a>(&self, item: &'a Item, tokens: ThemeTokens) -> Element<'a, Msg> {
        let mut files = Column::new().spacing(2);
        for path in &item.extra {
            let name = item.root.as_ref().and_then(|r| path.strip_prefix(r).ok());
            let name = name.unwrap_or(path).display().to_string();
            files = files.push(
                button(
                    small(name.replace('\\', "/"), tokens)
                        .color(tokens.accent)
                        .wrapping(Wrapping::WordOrGlyph),
                )
                .padding(0)
                .style(theme::bare_button)
                .on_press(Msg::Edit(path.clone())),
            );
        }
        files.into()
    }

    fn view_delete<'a>(&self, item: &Item, tokens: ThemeTokens) -> Element<'a, Msg> {
        let mut lines = Column::new().spacing(3);
        let what = if item.link.is_some() {
            tr("Sai só o atalho. O original fica onde está.").to_string()
        } else if item.extra.is_empty() {
            tr("Vai para a lixeira do sistema.").to_string()
        } else {
            tr("A pasta inteira vai para a lixeira do sistema, com os outros arquivos dela.")
                .to_string()
        };
        lines = lines.push(small(what, tokens).color(tokens.text_secondary));
        if item.scope == Scope::User {
            let text = tr("Vale em todos os seus projetos, então sai de todos.");
            lines = lines.push(small(text, tokens).color(tokens.warning));
        }
        if item.agents.len() > 1 {
            let text = trf(
                "Quem usa: {names}.",
                &[("names", &agent_names(&item.agents))],
            );
            lines = lines.push(small(text, tokens).color(tokens.warning));
        }
        let label = if self.busy {
            tr("Apagando…")
        } else {
            tr("Apagar")
        };
        column![
            horizontal_rule(1).style(theme::hairline_rule),
            lines,
            row![
                button(text(label).size(12).font(tokens.font_medium()))
                    .padding([4, 12])
                    .style(theme::danger_button)
                    .on_press_maybe((!self.busy).then_some(Msg::Delete)),
                self.action(tr("Cancelar"), Msg::Cancel, tokens)
            ]
            .spacing(8)
        ]
        .spacing(8)
        .into()
    }

    fn view_form<'a>(&'a self, form: &'a Form, tokens: ThemeTokens) -> Element<'a, Msg> {
        let label = |label: &'a str| {
            text(label)
                .size(12)
                .font(tokens.font_medium())
                .color(tokens.text_secondary)
        };
        let choice = |label: String, on: bool, msg: Option<Msg>| {
            button(text(label).size(12).font(tokens.font_regular()))
                .padding([5, 10])
                .style(theme::choice_button(on))
                .on_press_maybe(msg)
        };
        let input = |hint: &'a str, value: &'a str, on: fn(String) -> Msg| {
            text_input(hint, value)
                .on_input(on)
                .on_submit(Msg::Create)
                .padding([8, 10])
                .size(13)
                .font(tokens.font_regular())
                .style(theme::command_input_style)
        };

        let has_project = self.project().is_some();
        let mut body = column![
            text(new_label(self.kind))
                .size(13)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
            label(tr("Onde vale")),
            row![
                choice(
                    tr("Neste projeto").into(),
                    form.scope == Scope::Project,
                    has_project.then_some(Msg::FormScope(Scope::Project)),
                ),
                choice(
                    tr("Em todos os meus projetos").into(),
                    form.scope == Scope::User,
                    Some(Msg::FormScope(Scope::User)),
                ),
            ]
            .spacing(6),
        ]
        .spacing(8);

        let current = self.form_place();
        let mut places = Row::new().spacing(6);
        for place in self.new_places(form.scope) {
            let agents = agent_names(place.agents);
            let name = if self.kind == Kind::Instructions {
                let file = place.path.file_name().unwrap_or_default();
                let file = file.to_string_lossy();
                if place.is_single() {
                    format!("{file} ({agents})")
                } else {
                    trf("Regra ({agents})", &[("agents", &agents)])
                }
            } else {
                agents
            };
            let on = current.is_some_and(|c| c.path == place.path);
            places = places.push(choice(name, on, Some(Msg::FormPlace(place.path.clone()))));
        }
        body = body.push(label(tr("Para quem"))).push(places.wrap());

        let Some(place) = current else {
            return body
                .push(small(tr("Todos os arquivos daqui já existem."), tokens))
                .push(self.action(tr("Cancelar"), Msg::Cancel, tokens))
                .into();
        };
        if !place.is_single() {
            body = body
                .push(label(tr("Nome")))
                .push(input(tr("Ex.: revisar PR"), &form.name, Msg::Name).id(name_id()));
        }
        if self.kind != Kind::Instructions {
            let hint = if self.kind == Kind::Command {
                tr("O que este comando faz")
            } else {
                tr("O que faz e quando o agente deve usar")
            };
            body = body
                .push(label(tr("Descrição")))
                .push(input(hint, &form.description, Msg::Description).id(description_id()));
        }
        let name = library::clean_name(&form.name);
        let preview = if place.is_single() {
            Some(place.path.clone())
        } else {
            name.map(|name| library::target(place, &name))
        };
        let preview = match preview {
            Some(path) => small(
                trf("Vai criar {path}", &[("path", &self.short(&path))]),
                tokens,
            )
            .color(tokens.text_muted),
            None if form.name.trim().is_empty() => small("", tokens),
            None => small(
                tr("Este nome não serve. Use letras ou números; alguns nomes são reservados."),
                tokens,
            )
            .color(tokens.warning),
        };
        body = body.push(preview.wrapping(Wrapping::WordOrGlyph));
        let ready = !self.busy && self.ready().is_some();
        body.push(
            row![
                horizontal_space(),
                self.action(tr("Cancelar"), Msg::Cancel, tokens),
                button(
                    text(tr("Criar e abrir"))
                        .size(12)
                        .font(tokens.font_medium())
                )
                .padding([5, 14])
                .style(theme::primary_button)
                .on_press_maybe(ready.then_some(Msg::Create)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .into()
    }
}

fn small<'a>(value: impl text::IntoFragment<'a>, tokens: ThemeTokens) -> text::Text<'a> {
    text(value).size(12).font(tokens.font_regular())
}

fn search_id() -> text_input::Id {
    text_input::Id::new("orbit-library-search")
}

fn name_id() -> text_input::Id {
    text_input::Id::new("orbit-library-name")
}

fn description_id() -> text_input::Id {
    text_input::Id::new("orbit-library-description")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Lab {
        home: PathBuf,
        panel: LibraryPanel,
    }

    impl Lab {
        fn new(files: &[(&str, &str)]) -> Self {
            let home = std::env::temp_dir().join(format!("orbit-tela-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(home.join("loja/.git")).unwrap();
            let home = dunce::canonicalize(home).unwrap();
            for (path, text) in files {
                let path = home.join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            let mut lab = Self {
                panel: LibraryPanel::default(),
                home,
            };
            let _ = lab
                .panel
                .open(Some(lab.home.join("loja")), Homes::under(&lab.home));
            lab.load();
            lab
        }

        fn load(&mut self) {
            let found = library::scan(self.panel.cwd.as_deref(), &self.panel.homes);
            self.send(Msg::Loaded(self.panel.generation, Box::new(found)));
        }

        fn send(&mut self, msg: Msg) -> Outcome {
            self.panel.update(msg).0
        }
    }

    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.home);
        }
    }

    const SKILL: &str = "---\nname: x\ndescription: Revisa a migração\n---\n";

    #[test]
    fn a_new_item_needs_a_name_and_says_where_it_goes() {
        let mut lab = Lab::new(&[]);
        lab.send(Msg::New);
        assert!(lab.panel.ready().is_none());
        lab.send(Msg::Name("Revisar PR".into()));
        assert!(lab.panel.ready().is_none(), "falta a descrição");
        lab.send(Msg::Description(" Revisa ".into()));
        let (place, name, description) = lab.panel.ready().unwrap();
        assert_eq!(
            (name.as_str(), description.as_str()),
            ("revisar-pr", "Revisa")
        );
        assert_eq!(place.path, lab.home.join("loja/.claude/skills"));

        // Trocar de nível mantém o agente escolhido.
        let shared = lab.home.join("loja/.agents/skills");
        lab.send(Msg::FormPlace(shared));
        lab.send(Msg::FormScope(Scope::User));
        let (place, ..) = lab.panel.ready().unwrap();
        assert_eq!(place.path, lab.home.join(".agents/skills"));
    }

    #[test]
    fn a_file_that_exists_is_not_offered_as_new() {
        let mut lab = Lab::new(&[("loja/CLAUDE.md", "x")]);
        lab.send(Msg::Show(Kind::Instructions));
        lab.send(Msg::New);
        let offered = |lab: &Lab, scope| {
            let places = lab.panel.new_places(scope);
            places.iter().any(|p| p.path.ends_with("CLAUDE.md"))
        };
        assert!(!offered(&lab, Scope::Project));
        assert!(offered(&lab, Scope::User));
    }

    #[test]
    fn escape_closes_one_thing_at_a_time() {
        let mut lab = Lab::new(&[(".claude/skills/x/SKILL.md", SKILL)]);
        let root = lab.home.join(".claude/skills/x");
        lab.send(Msg::Query("x".into()));
        lab.send(Msg::AskDelete(root));
        assert_eq!(lab.send(Msg::Back), Outcome::None);
        assert!(lab.panel.asking.is_none() && !lab.panel.query.is_empty());
        assert_eq!(lab.send(Msg::Back), Outcome::None);
        assert!(lab.panel.query.is_empty() && lab.panel.is_open());
        assert_eq!(lab.send(Msg::Back), Outcome::Closed);
        assert!(!lab.panel.is_open());
    }

    #[test]
    fn deleting_waits_for_the_question_and_for_the_app() {
        let mut lab = Lab::new(&[(".claude/skills/x/SKILL.md", SKILL)]);
        let root = lab.home.join(".claude/skills/x");
        assert_eq!(lab.send(Msg::Delete), Outcome::None);
        lab.send(Msg::AskDelete(root.clone()));
        assert_eq!(lab.send(Msg::Delete), Outcome::Delete(root.clone()));
        assert!(!lab.panel.deletes_only_a_link());
        lab.panel.refuse("aberto".into());
        assert_eq!(lab.send(Msg::Delete), Outcome::None);
        assert!(root.exists());
    }

    #[test]
    fn a_reload_never_moves_the_question_to_another_item() {
        let config = r#"{"mcpServers":{"b":{"command":"x"}}}"#;
        let mut lab = Lab::new(&[("loja/.mcp.json", config)]);
        lab.send(Msg::Show(Kind::Mcp));
        lab.send(Msg::AskConfig(0));
        let before = lab.panel.generation;
        lab.send(Msg::Tick);
        assert_eq!(
            lab.panel.generation, before,
            "não relê com a pergunta aberta"
        );
        lab.load();
        assert!(lab.panel.asking.is_none());
    }

    #[test]
    fn a_reload_already_under_way_keeps_the_question() {
        let mut lab = Lab::new(&[(".claude/skills/x/SKILL.md", SKILL)]);
        let root = lab.home.join(".claude/skills/x");
        lab.send(Msg::Tick);
        let under_way = lab.panel.generation;
        lab.send(Msg::AskDelete(root.clone()));
        let found = library::scan(lab.panel.cwd.as_deref(), &lab.panel.homes);
        lab.send(Msg::Loaded(under_way, Box::new(found)));
        assert_eq!(lab.send(Msg::Delete), Outcome::Delete(root));
    }

    #[test]
    fn the_search_ignores_accents_and_finds_the_agent() {
        let mut lab = Lab::new(&[(".claude/skills/x/SKILL.md", SKILL)]);
        for (query, found) in [
            ("migracao", true),
            ("claude code", true),
            ("codex", false),
            ("", true),
        ] {
            lab.send(Msg::Query(query.into()));
            assert_eq!(lab.panel.matches(&lab.panel.items()[0]), found, "{query}");
        }
    }

    #[test]
    fn a_long_description_is_cut() {
        assert_eq!(shorten("curta"), "curta");
        assert_eq!(
            shorten(&"é".repeat(500)).chars().count(),
            MAX_DESCRIPTION + 1
        );
    }
}
