//! Conversas antigas dos agentes: busca e retomada.
//!
//! Lista as conversas do Claude Code, do Codex, do Antigravity, do GitHub Copilot e do Qwen Code guardadas neste
//! computador ([`orbit_core::agent_conversations`]), da mais recente para a mais antiga. A busca
//! olha primeiro o nome, os pedidos, a pasta e a branch; parando de digitar, procura também no
//! texto das conversas e mostra o trecho. Escolher uma abre uma aba que continua a conversa.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use iced::keyboard::key::Named;
use iced::keyboard::{self, Key};
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, row, scrollable, text, text_input,
};
use iced::{event, Alignment, Element, Event, Length, Task};
use orbit_core::agent_conversations::{self, Conversation, Sources};
use orbit_core::text_fold::fold;

use crate::history_search::ago;
use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

/// Linhas desenhadas; refinar a busca mostra o resto.
const MAX_ROWS: usize = 60;
/// Letras a partir das quais a busca entra no texto das conversas.
const MIN_TEXT_QUERY: usize = 3;
/// Espera depois da última tecla antes de ler os arquivos.
const TYPING_PAUSE: Duration = Duration::from_millis(350);
/// Tempo máximo lendo arquivos numa busca.
const TEXT_BUDGET: Duration = Duration::from_secs(10);

const INPUT_ID: &str = "orbit-conversation-search";

/// Uma conversa pronta para a lista.
#[derive(Debug, Clone)]
pub struct Entry {
    conversation: Conversation,
    /// Texto da busca rápida, sem acento e em minúsculas.
    key: String,
    /// A pasta é a do projeto aberto ou fica dentro dela.
    in_project: bool,
    /// A pasta não existe mais: a CLI não teria onde abrir.
    missing: bool,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Loaded(Vec<Entry>),
    Query(String),
    /// Conversas achadas pelo texto: índice e trecho.
    TextFound(u64, Vec<(usize, String)>),
    OnlyProject(bool),
    ToggleScope,
    Move(isize),
    Pick(usize),
    Accept,
    Close,
    Noop,
}

/// O que o app deve fazer depois de uma mensagem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    None,
    Closed,
    Resume(Conversation),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Match {
    entry: usize,
    snippet: Option<String>,
}

#[derive(Default)]
pub struct ConversationSearch {
    open: bool,
    loading: bool,
    /// Lendo o texto das conversas.
    reading: bool,
    project: Option<String>,
    only_project: bool,
    query: String,
    entries: Vec<Entry>,
    matches: Vec<Match>,
    selected: usize,
    error: Option<String>,
    /// Muda a cada busca; quem está lendo arquivos para quando percebe.
    generation: Arc<AtomicU64>,
}

/// Lê as conversas do disco. Roda fora da tela.
fn load(sources: &Sources, project: Option<&Path>) -> Vec<Entry> {
    agent_conversations::list(sources)
        .into_iter()
        .map(|conversation| Entry {
            key: agent_conversations::search_key(&conversation),
            in_project: project
                .is_some_and(|root| agent_conversations::is_within(&conversation.cwd, root)),
            missing: !conversation.cwd.is_dir(),
            conversation,
        })
        .collect()
}

fn terms(query: &str) -> Vec<String> {
    fold(query).split_whitespace().map(str::to_string).collect()
}

impl ConversationSearch {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Abre a busca. `project` é o nome e a pasta do workspace ativo.
    pub fn open(
        &mut self,
        sources: Sources,
        project: Option<(String, std::path::PathBuf)>,
    ) -> Task<Msg> {
        let (name, root) = project.unzip();
        *self = Self {
            open: true,
            loading: true,
            project: name,
            generation: Arc::clone(&self.generation),
            ..Self::default()
        };
        self.generation.fetch_add(1, Ordering::Relaxed);
        Task::batch([
            text_input::focus(text_input::Id::new(INPUT_ID)),
            Task::perform(
                crate::git_panel::run_blocking(move || load(&sources, root.as_deref())),
                |entries| Msg::Loaded(entries.unwrap_or_default()),
            ),
        ])
    }

    pub fn close(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        *self = Self {
            generation: Arc::clone(&self.generation),
            ..Self::default()
        };
    }

    /// Mostra por que não deu para retomar, sem fechar a busca.
    pub fn fail(&mut self, error: String) {
        self.error = Some(error);
    }

    fn in_scope(&self, entry: &Entry) -> bool {
        !self.only_project || entry.in_project
    }

    /// Refaz a lista pela busca rápida e agenda a busca no texto.
    fn refilter(&mut self) -> Task<Msg> {
        let terms = terms(&self.query);
        self.matches = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| self.in_scope(e) && terms.iter().all(|t| e.key.contains(t.as_str())))
            .map(|(entry, _)| Match {
                entry,
                snippet: None,
            })
            .collect();
        self.selected = 0;
        self.error = None;
        let generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
        self.reading = self.query.trim().chars().count() >= MIN_TEXT_QUERY;
        if !self.reading {
            return Task::none();
        }
        let rest: Vec<(usize, Conversation)> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(i, e)| self.in_scope(e) && !self.matches.iter().any(|m| m.entry == *i))
            .map(|(i, e)| (i, e.conversation.clone()))
            .collect();
        let current = Arc::clone(&self.generation);
        Task::perform(
            crate::git_panel::run_blocking(move || {
                std::thread::sleep(TYPING_PAUSE);
                let started = Instant::now();
                let stop = || {
                    current.load(Ordering::Relaxed) != generation || started.elapsed() > TEXT_BUDGET
                };
                rest.into_iter()
                    .take_while(|_| !stop())
                    .filter_map(|(i, c)| {
                        Some((i, agent_conversations::find_text(&c, &terms, &stop)?))
                    })
                    .take(MAX_ROWS)
                    .collect::<Vec<_>>()
            }),
            move |found| Msg::TextFound(generation, found.unwrap_or_default()),
        )
    }

    pub fn update(&mut self, msg: Msg) -> (Outcome, Task<Msg>) {
        let task = match msg {
            Msg::Loaded(entries) if self.open => {
                self.loading = false;
                self.only_project = entries.iter().any(|e| e.in_project);
                self.entries = entries;
                self.refilter()
            }
            Msg::Query(query) => {
                self.query = query;
                self.refilter()
            }
            Msg::TextFound(generation, found) => {
                if self.open && generation == self.generation.load(Ordering::Relaxed) {
                    self.reading = false;
                    self.matches
                        .extend(found.into_iter().map(|(entry, snippet)| Match {
                            entry,
                            snippet: Some(snippet),
                        }));
                }
                Task::none()
            }
            Msg::OnlyProject(only) => self.set_scope(only),
            Msg::ToggleScope => self.set_scope(!self.only_project),
            Msg::Move(delta) => {
                let len = self.matches.len().min(MAX_ROWS);
                if len > 0 {
                    self.selected =
                        (self.selected as isize + delta).rem_euclid(len as isize) as usize;
                }
                Task::none()
            }
            Msg::Pick(row) => {
                self.selected = row;
                return (self.accept(), Task::none());
            }
            Msg::Accept => return (self.accept(), Task::none()),
            Msg::Close => {
                self.close();
                return (Outcome::Closed, Task::none());
            }
            Msg::Loaded(_) | Msg::Noop => Task::none(),
        };
        (Outcome::None, task)
    }

    fn set_scope(&mut self, only_project: bool) -> Task<Msg> {
        if self.project.is_none() || self.only_project == only_project {
            return Task::none();
        }
        self.only_project = only_project;
        self.refilter()
    }

    fn selected_entry(&self) -> Option<&Entry> {
        self.entries.get(self.matches.get(self.selected)?.entry)
    }

    fn accept(&mut self) -> Outcome {
        let Some(entry) = self.selected_entry() else {
            return Outcome::None;
        };
        if entry.missing {
            let path = entry.conversation.cwd.display().to_string();
            self.fail(trf(
                "A pasta desta conversa não existe mais: {path}",
                &[("path", &path)],
            ));
            return Outcome::None;
        }
        Outcome::Resume(entry.conversation.clone())
    }

    pub fn view(&self, tokens: ThemeTokens) -> Element<'_, Msg> {
        let small = |value: String| {
            text(value)
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted)
        };
        let mut search_row = row![
            icons::icon(Icon::Search, 15.0, tokens.accent),
            text_input(tr("Buscar nas conversas dos agentes..."), &self.query)
                .id(text_input::Id::new(INPUT_ID))
                .on_input(Msg::Query)
                .on_submit(Msg::Accept)
                .font(tokens.font_regular())
                .padding([9, 12])
                .size(14)
                .style(theme::command_input_style),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        if let Some(project) = &self.project {
            for (label, only) in [
                (project.clone(), true),
                (tr("Todas as pastas").to_string(), false),
            ] {
                search_row = search_row.push(
                    button(
                        text(label)
                            .size(12)
                            .font(tokens.font_regular())
                            .wrapping(text::Wrapping::None),
                    )
                    .padding([6, 10])
                    .style(theme::choice_button(self.only_project == only))
                    .on_press(Msg::OnlyProject(only)),
                );
            }
        }

        let mut list = column![].spacing(2);
        if self.matches.is_empty() {
            list = list.push(self.view_empty(tokens));
        }
        let now = Utc::now();
        for (row_idx, found) in self.matches.iter().take(MAX_ROWS).enumerate() {
            let entry = &self.entries[found.entry];
            let c = &entry.conversation;
            let folder = c.cwd.file_name().map_or_else(
                || c.cwd.display().to_string(),
                |n| n.to_string_lossy().into(),
            );
            let place = match &c.branch {
                Some(branch) => format!("{folder} · {branch}"),
                None => folder,
            };
            let mut lines = column![text(&c.title)
                .size(13)
                .font(tokens.font_medium())
                .color(if entry.missing {
                    tokens.text_muted
                } else {
                    tokens.text_primary
                })
                .wrapping(text::Wrapping::None)]
            .spacing(2)
            .width(Length::Fill)
            .clip(true);
            let below = found.snippet.clone().or_else(|| {
                c.last_prompt
                    .as_ref()
                    .map(|last| trf("Último pedido: {text}", &[("text", last)]))
            });
            if let Some(below) = below {
                lines = lines.push(small(below).wrapping(text::Wrapping::None));
            }
            list = list.push(
                button(
                    row![
                        icons::icon(icons::agent_icon(c.agent), 16.0, tokens.text_secondary),
                        lines,
                        column![
                            small(place).wrapping(text::Wrapping::None),
                            small(if entry.missing {
                                tr("pasta apagada").to_string()
                            } else {
                                ago(c.updated, now)
                            }),
                        ]
                        .spacing(2)
                        .align_x(Alignment::End),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([7, 10])
                .style(theme::palette_item_button(row_idx == self.selected))
                .on_press(Msg::Pick(row_idx)),
            );
        }

        let status = if self.reading && !self.loading {
            tr("Procurando no texto das conversas...").to_string()
        } else {
            match self.matches.len() {
                1 => tr("1 conversa").to_string(),
                n => trf("{n} conversas", &[("n", &n)]),
            }
        };
        let path = self
            .selected_entry()
            .map(|e| e.conversation.cwd.display().to_string())
            .unwrap_or_default();
        let mut footer = row![small(tr("Enter: Retomar").to_string())]
            .spacing(14)
            .align_y(Alignment::Center);
        if self.project.is_some() {
            footer = footer.push(small(tr("Tab: Trocar pastas").to_string()));
        }
        footer = footer
            .push(small(tr("Esc: Fechar").to_string()))
            .push(horizontal_space())
            .push(small(path).wrapping(text::Wrapping::None))
            .push(small(status));

        let mut card = column![
            search_row,
            horizontal_rule(1).style(theme::subtle_rule),
            scrollable(list)
                .height(Length::Shrink)
                .width(Length::Fill)
                .style(theme::subtle_scrollbar),
        ]
        .spacing(10);
        if let Some(error) = &self.error {
            card = card.push(
                text(error)
                    .size(12)
                    .font(tokens.font_regular())
                    .color(tokens.danger),
            );
        }
        card = card
            .push(horizontal_rule(1).style(theme::subtle_rule))
            .push(footer);
        container(card)
            .padding(14)
            .width(Length::Fixed(760.0))
            .max_height(540.0)
            .style(theme::palette_card)
            .into()
    }

    fn view_empty(&self, tokens: ThemeTokens) -> Element<'_, Msg> {
        let (title, hint) = if self.loading {
            (tr("Lendo as conversas..."), "")
        } else if self.entries.is_empty() {
            (
                tr("Nenhuma conversa encontrada neste computador"),
                tr("As conversas do Claude Code, do Codex, do GitHub Copilot e do Qwen Code aparecem aqui, também as que começaram fora do Orbit. As do Antigravity aparecem depois de passar por uma aba do Orbit."),
            )
        } else if self.reading {
            (tr("Procurando no texto das conversas..."), "")
        } else if self.only_project {
            (
                tr("Nada encontrado neste projeto"),
                tr("Tente em todas as pastas ou use outras palavras."),
            )
        } else {
            (
                tr("Nenhuma conversa com essas palavras"),
                tr("Tente outras palavras."),
            )
        };
        container(
            column![
                text(title)
                    .size(13)
                    .font(tokens.font_medium())
                    .color(tokens.text_secondary),
                text(hint)
                    .size(11)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
            ]
            .spacing(5)
            .align_x(Alignment::Center),
        )
        .padding([22, 16])
        .center_x(Length::Fill)
        .into()
    }
}

/// Teclas enquanto a busca está aberta.
pub fn key_msg(event: &Event, status: event::Status) -> Option<Msg> {
    let Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) = event else {
        return None;
    };
    match key {
        Key::Named(Named::Escape) => Some(Msg::Close),
        Key::Named(Named::ArrowUp) => Some(Msg::Move(-1)),
        Key::Named(Named::ArrowDown) => Some(Msg::Move(1)),
        Key::Named(Named::Tab) => Some(Msg::ToggleScope),
        Key::Named(Named::Enter) if status == event::Status::Ignored => Some(Msg::Accept),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_core::AgentKind;

    fn entry(title: &str, in_project: bool, missing: bool) -> Entry {
        let conversation = Conversation {
            agent: AgentKind::Codex,
            id: title.replace(' ', "-"),
            cwd: "/work/loja".into(),
            title: title.into(),
            last_prompt: None,
            branch: None,
            updated: Utc::now(),
            file: None,
        };
        Entry {
            key: agent_conversations::search_key(&conversation),
            conversation,
            in_project,
            missing,
        }
    }

    fn opened(entries: Vec<Entry>) -> ConversationSearch {
        let mut search = ConversationSearch::default();
        let _ = search.open(
            Sources::default(),
            Some(("Loja".into(), "/work/loja".into())),
        );
        let _ = search.update(Msg::Loaded(entries));
        search
    }

    fn titles(search: &ConversationSearch) -> Vec<&str> {
        search
            .matches
            .iter()
            .map(|m| search.entries[m.entry].conversation.title.as_str())
            .collect()
    }

    #[test]
    fn starts_in_the_project_and_widens() {
        let mut search = opened(vec![
            entry("Relatório", true, false),
            entry("Outro lugar", false, false),
        ]);
        assert_eq!(titles(&search), ["Relatório"]);
        let _ = search.update(Msg::ToggleScope);
        assert_eq!(titles(&search), ["Relatório", "Outro lugar"]);
        // Projeto sem nenhuma conversa já abre em todas as pastas.
        let search = opened(vec![entry("Outro lugar", false, false)]);
        assert_eq!(titles(&search), ["Outro lugar"]);
    }

    #[test]
    fn finds_by_words_without_accents_then_by_text() {
        let mut search = opened(vec![
            entry("Corrigir relatório de vendas", true, false),
            entry("Subir versão", true, false),
        ]);
        let _ = search.update(Msg::Query("RELATORIO vendas".into()));
        assert_eq!(titles(&search), ["Corrigir relatório de vendas"]);
        assert!(search.reading);
        let now = search.generation.load(Ordering::Relaxed);
        // Resultado de uma busca anterior não entra.
        let _ = search.update(Msg::TextFound(now - 1, vec![(1, "velho".into())]));
        assert_eq!(search.matches.len(), 1);
        let _ = search.update(Msg::TextFound(
            now,
            vec![(1, "o relatório de vendas".into())],
        ));
        assert_eq!(
            titles(&search),
            ["Corrigir relatório de vendas", "Subir versão"]
        );
        assert!(!search.reading);
    }

    #[test]
    fn a_deleted_folder_explains_instead_of_resuming() {
        let mut search = opened(vec![
            entry("Sumiu", true, true),
            entry("Existe", true, false),
        ]);
        assert_eq!(search.update(Msg::Accept).0, Outcome::None);
        assert!(search.error.as_deref().unwrap().contains("/work/loja"));
        assert!(search.is_open());
        let _ = search.update(Msg::Move(1));
        let Outcome::Resume(c) = search.update(Msg::Accept).0 else {
            panic!("devia retomar");
        };
        assert_eq!(c.title, "Existe");
        assert_eq!(search.update(Msg::Close).0, Outcome::Closed);
        // A leitura do disco que termina depois de fechar não reabre nada.
        let _ = search.update(Msg::Loaded(vec![entry("x", true, false)]));
        assert!(search.entries.is_empty() && !search.is_open());
    }
}
