//! Histórico de comandos pesquisável do workspace (Ctrl+R).
//!
//! Junta os comandos dos blocos de todas as sessões do workspace, sem repetir, do mais recente
//! para o mais antigo. Escolher um comando o insere no prompt do painel focado sem executá-lo,
//! como o Ctrl+R do shell.

use chrono::{DateTime, Utc};
use iced::keyboard::key::Named;
use iced::keyboard::{self, Key};
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, row, scrollable, text, text_input,
};
use iced::{event, Alignment, Element, Event, Font, Length};
use orbit_core::command_history::HistoryRecord;
#[cfg(test)]
use orbit_core::CommandBlock;
use orbit_core::SessionId;

use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

/// Comandos guardados por abertura; os mais antigos além disso ficam de fora.
pub const MAX_ENTRIES: usize = 2_000;
/// Linhas desenhadas na lista; refinar a busca mostra o resto.
pub const MAX_ROWS: usize = 60;

const INPUT_ID: &str = "orbit-history-search";

/// Um comando distinto do histórico.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub command: String,
    pub cwd: Option<String>,
    pub exit_code: Option<i32>,
    pub at: DateTime<Utc>,
    /// Quantas vezes o comando rodou.
    pub runs: usize,
}

/// Junta os blocos em entradas distintas, da execução mais recente para a mais antiga.
/// Comandos iguais (ignorando espaços nas pontas) viram uma entrada com a execução mais nova.
#[cfg(test)]
pub fn collect<'a>(blocks: impl IntoIterator<Item = &'a CommandBlock>) -> Vec<HistoryEntry> {
    collect_records(blocks.into_iter().filter_map(HistoryRecord::from_block))
}

/// Mesmo que [`collect`], para execuções já salvas (abas fechadas) junto com as dos blocos.
pub fn collect_records(records: impl IntoIterator<Item = HistoryRecord>) -> Vec<HistoryEntry> {
    let mut all: Vec<HistoryRecord> = records
        .into_iter()
        .filter(|r| !r.command.trim().is_empty())
        .collect();
    all.sort_by_key(|r| std::cmp::Reverse(r.at));

    let mut out: Vec<HistoryEntry> = Vec::new();
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for record in all {
        let command = record.command.trim().to_string();
        if let Some(&idx) = seen.get(&command) {
            out[idx].runs += 1;
            continue;
        }
        if out.len() >= MAX_ENTRIES {
            continue;
        }
        seen.insert(command.clone(), out.len());
        out.push(HistoryEntry {
            command,
            cwd: record.cwd,
            exit_code: record.exit_code,
            at: record.at,
            runs: 1,
        });
    }
    out
}

/// Índices das entradas que contêm todos os termos da busca (sem diferenciar maiúsculas).
/// Comandos que começam com a busca vêm primeiro; dentro de cada grupo vale a recência.
pub fn rank(entries: &[HistoryEntry], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    let terms: Vec<&str> = query.split_whitespace().collect();
    if terms.is_empty() {
        return (0..entries.len()).collect();
    }
    let mut prefix = Vec::new();
    let mut rest = Vec::new();
    for (idx, entry) in entries.iter().enumerate() {
        let command = entry.command.to_lowercase();
        if !terms.iter().all(|t| command.contains(t)) {
            continue;
        }
        if command.starts_with(&query) {
            prefix.push(idx);
        } else {
            rest.push(idx);
        }
    }
    prefix.extend(rest);
    prefix
}

/// Tempo curto desde `at`.
pub fn ago(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let secs = (now - at).num_seconds().max(0);
    if secs < 60 {
        tr("agora").to_string()
    } else if secs < 3_600 {
        trf("há {n} min", &[("n", &(secs / 60))])
    } else if secs < 86_400 {
        trf("há {n} h", &[("n", &(secs / 3_600))])
    } else if secs < 2 * 86_400 {
        tr("ontem").to_string()
    } else {
        trf("há {n} dias", &[("n", &(secs / 86_400))])
    }
}

#[derive(Debug, Clone)]
pub enum Msg {
    Query(String),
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
    /// Inserir o comando no prompt da sessão.
    Insert(SessionId, String),
}

#[derive(Default)]
pub struct HistorySearch {
    target: Option<SessionId>,
    workspace: String,
    query: String,
    entries: Vec<HistoryEntry>,
    matches: Vec<usize>,
    selected: usize,
}

impl HistorySearch {
    pub fn is_open(&self) -> bool {
        self.target.is_some()
    }

    /// Abre para inserir no prompt de `target`, com o histórico já coletado.
    pub fn open<T>(
        &mut self,
        target: SessionId,
        workspace: impl Into<String>,
        entries: Vec<HistoryEntry>,
    ) -> iced::Task<T> {
        self.target = Some(target);
        self.workspace = workspace.into();
        self.query.clear();
        self.entries = entries;
        self.refilter();
        text_input::focus(text_input::Id::new(INPUT_ID))
    }

    pub fn close(&mut self) {
        self.target = None;
        self.entries.clear();
        self.matches.clear();
        self.query.clear();
        self.selected = 0;
    }

    fn refilter(&mut self) {
        self.matches = rank(&self.entries, &self.query);
        self.selected = 0;
    }

    pub fn update(&mut self, msg: Msg) -> Outcome {
        match msg {
            Msg::Query(q) => {
                self.query = q;
                self.refilter();
                Outcome::None
            }
            Msg::Move(delta) => {
                let len = self.matches.len().min(MAX_ROWS);
                if len > 0 {
                    self.selected =
                        (self.selected as isize + delta).rem_euclid(len as isize) as usize;
                }
                Outcome::None
            }
            Msg::Pick(row) => {
                self.selected = row;
                self.accept()
            }
            Msg::Accept => self.accept(),
            Msg::Close => {
                self.close();
                Outcome::Closed
            }
            Msg::Noop => Outcome::None,
        }
    }

    fn accept(&mut self) -> Outcome {
        let Some(target) = self.target else {
            return Outcome::None;
        };
        let Some(entry) = self
            .matches
            .get(self.selected)
            .and_then(|&i| self.entries.get(i))
        else {
            return Outcome::None;
        };
        let command = entry.command.clone();
        self.close();
        Outcome::Insert(target, command)
    }

    pub fn view(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let search_row = row![
            icons::icon(Icon::Search, 15.0, tokens.accent),
            text_input(tr("Buscar no histórico de comandos..."), &self.query)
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

        let now = Utc::now();
        let mut list = column![].spacing(2);
        if self.matches.is_empty() {
            let (title, hint) = if self.entries.is_empty() {
                (
                    tr("Nenhum comando neste workspace ainda"),
                    tr("Os comandos aparecem aqui depois de rodar num terminal com blocos."),
                )
            } else {
                (
                    tr("Nenhum comando encontrado"),
                    tr("Tente outras palavras."),
                )
            };
            list = list.push(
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
                .width(Length::Fill)
                .center_x(Length::Fill),
            );
        }
        for (row_idx, &entry_idx) in self.matches.iter().take(MAX_ROWS).enumerate() {
            let entry = &self.entries[entry_idx];
            let is_selected = row_idx == self.selected;
            let failed = entry.exit_code.is_some_and(|c| c != 0);
            let mut line = row![
                container(text(""))
                    .width(Length::Fixed(6.0))
                    .height(Length::Fixed(6.0))
                    .style(theme::status_badge(if failed {
                        tokens.danger
                    } else {
                        tokens.text_muted
                    })),
                text(&entry.command)
                    .size(13)
                    .font(mono)
                    .color(tokens.text_primary)
                    .wrapping(text::Wrapping::None),
                horizontal_space(),
            ]
            .spacing(10)
            .align_y(Alignment::Center);
            if entry.runs > 1 {
                line = line.push(
                    text(format!("{}x", entry.runs))
                        .size(11)
                        .font(tokens.font_regular())
                        .color(tokens.text_muted),
                );
            }
            line = line.push(
                text(ago(entry.at, now))
                    .size(11)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
            );
            list = list.push(
                button(line)
                    .width(Length::Fill)
                    .padding([7, 10])
                    .style(theme::palette_item_button(is_selected))
                    .on_press(Msg::Pick(row_idx)),
            );
        }

        let cwd = self
            .matches
            .get(self.selected)
            .and_then(|&i| self.entries.get(i))
            .and_then(|e| e.cwd.clone())
            .unwrap_or_default();
        let footer = row![
            text(tr("Enter: Inserir no prompt"))
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            text(tr("Esc: Fechar"))
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            horizontal_space(),
            text(cwd)
                .size(11)
                .font(mono)
                .color(tokens.text_muted)
                .wrapping(text::Wrapping::None),
            text(trf(
                "{workspace} · {count} comandos",
                &[
                    ("workspace", &self.workspace),
                    ("count", &self.entries.len())
                ],
            ))
            .size(11)
            .font(tokens.font_regular())
            .color(tokens.text_muted),
        ]
        .spacing(14)
        .align_y(Alignment::Center);

        container(
            column![
                search_row,
                horizontal_rule(1).style(theme::subtle_rule),
                scrollable(list)
                    .height(Length::Shrink)
                    .width(Length::Fill)
                    .style(theme::subtle_scrollbar),
                horizontal_rule(1).style(theme::subtle_rule),
                footer,
            ]
            .spacing(10),
        )
        .padding(14)
        .width(Length::Fixed(680.0))
        .max_height(480.0)
        .style(theme::palette_card)
        .into()
    }
}

/// Teclas enquanto a busca está aberta. `toggle` diz se a tecla é o próprio atalho (fecha).
pub fn key_msg(event: &Event, status: event::Status, toggle: bool) -> Option<Msg> {
    let Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) = event else {
        return None;
    };
    if toggle {
        return Some(Msg::Close);
    }
    match key {
        Key::Named(Named::Escape) => Some(Msg::Close),
        Key::Named(Named::ArrowUp) => Some(Msg::Move(-1)),
        Key::Named(Named::ArrowDown) => Some(Msg::Move(1)),
        Key::Named(Named::Enter) if status == event::Status::Ignored => Some(Msg::Accept),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn block(command: &str, mins_ago: i64, exit: Option<i32>) -> CommandBlock {
        let mut b = CommandBlock::new(command);
        b.started_at = Utc::now() - Duration::minutes(mins_ago);
        b.exit_code = exit;
        b
    }

    #[test]
    fn collect_dedupes_and_keeps_latest_run() {
        let blocks = [
            block("cargo test", 30, Some(1)),
            block("git status", 20, Some(0)),
            block("  cargo test ", 5, Some(0)),
            block("   ", 1, None),
        ];
        let entries = collect(&blocks);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].command, "cargo test");
        assert_eq!(entries[0].runs, 2);
        assert_eq!(entries[0].exit_code, Some(0));
        assert_eq!(entries[1].command, "git status");
    }

    #[test]
    fn saved_runs_from_closed_tabs_join_live_blocks() {
        let saved: Vec<HistoryRecord> =
            [block("cargo test", 60, Some(1)), block("make", 50, Some(0))]
                .iter()
                .filter_map(HistoryRecord::from_block)
                .collect();
        let live = [block("cargo test", 5, Some(0))];
        let entries = collect_records(
            saved
                .into_iter()
                .chain(live.iter().filter_map(HistoryRecord::from_block)),
        );
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].command, "cargo test");
        assert_eq!(entries[0].runs, 2);
        assert_eq!(entries[0].exit_code, Some(0));
        assert_eq!(entries[1].command, "make");
    }

    #[test]
    fn rank_puts_prefix_matches_first_and_needs_every_term() {
        let blocks = [
            block("git checkout main", 1, Some(0)),
            block("cargo build --release", 2, Some(0)),
            block("git commit -m teste", 3, Some(0)),
            block("echo git", 0, Some(0)),
        ];
        let entries = collect(&blocks);
        let commands = |idx: Vec<usize>| -> Vec<String> {
            idx.into_iter()
                .map(|i| entries[i].command.clone())
                .collect()
        };
        assert_eq!(
            commands(rank(&entries, "git")),
            ["git checkout main", "git commit -m teste", "echo git"]
        );
        assert_eq!(commands(rank(&entries, "GIT  main")), ["git checkout main"]);
        assert_eq!(rank(&entries, "").len(), 4);
        assert!(rank(&entries, "docker").is_empty());
    }

    #[test]
    fn accept_inserts_the_selected_command_and_closes() {
        let mut search = HistorySearch::default();
        let target = SessionId::new_v4();
        let _: iced::Task<()> = search.open(
            target,
            "orbit",
            collect(&[block("ls", 2, Some(0)), block("pwd", 1, Some(0))]),
        );
        assert!(search.is_open());
        assert_eq!(search.update(Msg::Move(1)), Outcome::None);
        assert_eq!(
            search.update(Msg::Accept),
            Outcome::Insert(target, "ls".to_string())
        );
        assert!(!search.is_open());
    }

    #[test]
    fn query_resets_selection_and_empty_accept_does_nothing() {
        let mut search = HistorySearch::default();
        let target = SessionId::new_v4();
        let _: iced::Task<()> = search.open(target, "orbit", collect(&[block("make", 1, Some(0))]));
        search.update(Msg::Query("nada".into()));
        assert_eq!(search.update(Msg::Accept), Outcome::None);
        assert!(search.is_open());
        assert_eq!(search.update(Msg::Close), Outcome::Closed);
    }

    #[test]
    fn ago_is_short() {
        let now = Utc::now();
        assert_eq!(ago(now, now), "agora");
        assert_eq!(ago(now - Duration::minutes(5), now), "há 5 min");
        assert_eq!(ago(now - Duration::hours(3), now), "há 3 h");
        assert_eq!(ago(now - Duration::days(1), now), "ontem");
        assert_eq!(ago(now - Duration::days(4), now), "há 4 dias");
    }
}
