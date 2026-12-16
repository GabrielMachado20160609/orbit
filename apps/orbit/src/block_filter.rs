//! Filtrar as linhas da saída de um bloco.
//!
//! Abre pela ação "Filtrar" na barra do bloco ou por `Ctrl+K` > "Filtrar saída do bloco".
//! Mostra só as linhas da saída que batem com o texto digitado (sem diferenciar maiúsculas
//! por padrão), com opções de expressão regular, de diferenciar maiúsculas e de inverter
//! (linhas que não batem). Enter copia as linhas filtradas; o botão do editor abre o
//! resultado num buffer sem arquivo.
//!
//! A saída é lida uma vez ao abrir; num comando ainda rodando, reabrir pega o que chegou.

use iced::keyboard::key::Named;
use iced::keyboard::{self, Key};
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, row, scrollable, text, text_input,
};
use iced::{event, Alignment, Element, Event, Font, Length};
use regex::RegexBuilder;

use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

/// Linhas desenhadas na lista; copiar e abrir no editor levam todas.
pub const MAX_ROWS: usize = 500;

const INPUT_ID: &str = "orbit-block-filter";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FilterOptions {
    pub regex: bool,
    pub case_sensitive: bool,
    pub invert: bool,
}

/// Resultado de um filtro: índices das linhas que ficam, ou o erro da expressão.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterResult {
    Lines(Vec<usize>),
    BadPattern(String),
}

/// Aplica o filtro às linhas. Texto vazio mantém todas (mesmo invertido).
pub fn filter_lines(lines: &[String], query: &str, options: FilterOptions) -> FilterResult {
    if query.is_empty() {
        return FilterResult::Lines((0..lines.len()).collect());
    }
    let keep: Vec<usize> = if options.regex {
        let re = match RegexBuilder::new(query)
            .case_insensitive(!options.case_sensitive)
            .size_limit(1 << 20)
            .build()
        {
            Ok(re) => re,
            Err(err) => return FilterResult::BadPattern(first_line(&err.to_string())),
        };
        (0..lines.len())
            .filter(|&i| re.is_match(&lines[i]) != options.invert)
            .collect()
    } else if options.case_sensitive {
        (0..lines.len())
            .filter(|&i| lines[i].contains(query) != options.invert)
            .collect()
    } else {
        let needle = query.to_lowercase();
        (0..lines.len())
            .filter(|&i| lines[i].to_lowercase().contains(&needle) != options.invert)
            .collect()
    };
    FilterResult::Lines(keep)
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or_default()
        .to_string()
}

#[derive(Debug, Clone)]
pub enum Msg {
    Query(String),
    ToggleRegex,
    ToggleCase,
    ToggleInvert,
    Copy,
    OpenInEditor,
    Close,
    Noop,
}

/// O que o app deve fazer depois de uma mensagem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    None,
    Closed,
    Copy(String),
    /// Abrir o texto num buffer do editor com este título.
    OpenInEditor(String, String),
}

#[derive(Default)]
pub struct BlockFilter {
    open: bool,
    command: String,
    lines: Vec<String>,
    query: String,
    options: FilterOptions,
    result: Option<FilterResult>,
}

impl BlockFilter {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Abre com a saída do bloco já extraída.
    pub fn open<T>(&mut self, command: &str, output: &str) -> iced::Task<T> {
        self.open = true;
        self.command = command
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_string();
        self.lines = output.lines().map(str::to_string).collect();
        self.query.clear();
        self.refilter();
        text_input::focus(text_input::Id::new(INPUT_ID))
    }

    pub fn close(&mut self) {
        *self = Self::default();
    }

    fn refilter(&mut self) {
        self.result = Some(filter_lines(&self.lines, &self.query, self.options));
    }

    fn kept(&self) -> &[usize] {
        match &self.result {
            Some(FilterResult::Lines(keep)) => keep,
            _ => &[],
        }
    }

    fn kept_text(&self) -> String {
        let kept = self.kept();
        let mut out = String::new();
        for (n, &i) in kept.iter().enumerate() {
            if n > 0 {
                out.push('\n');
            }
            out.push_str(&self.lines[i]);
        }
        out
    }

    pub fn update(&mut self, msg: Msg) -> Outcome {
        match msg {
            Msg::Query(q) => {
                self.query = q;
                self.refilter();
            }
            Msg::ToggleRegex => {
                self.options.regex = !self.options.regex;
                self.refilter();
            }
            Msg::ToggleCase => {
                self.options.case_sensitive = !self.options.case_sensitive;
                self.refilter();
            }
            Msg::ToggleInvert => {
                self.options.invert = !self.options.invert;
                self.refilter();
            }
            Msg::Copy => {
                if self.kept().is_empty() {
                    return Outcome::None;
                }
                let text = self.kept_text();
                self.close();
                return Outcome::Copy(text);
            }
            Msg::OpenInEditor => {
                if self.kept().is_empty() {
                    return Outcome::None;
                }
                let title = if self.query.is_empty() {
                    self.command.clone()
                } else {
                    format!("{} | {}", self.command, self.query)
                };
                let text = self.kept_text();
                self.close();
                return Outcome::OpenInEditor(title, text);
            }
            Msg::Close => {
                self.close();
                return Outcome::Closed;
            }
            Msg::Noop => {}
        }
        Outcome::None
    }

    pub fn view(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let toggle = |label: &'static str, on: bool, msg: Msg| {
            button(text(label).size(11).font(tokens.font_medium()))
                .padding([4, 8])
                .style(theme::choice_button(on))
                .on_press(msg)
        };
        let search_row = row![
            icons::icon(Icon::Search, 15.0, tokens.accent),
            text_input(tr("Filtrar linhas da saída..."), &self.query)
                .id(text_input::Id::new(INPUT_ID))
                .on_input(Msg::Query)
                .on_submit(Msg::Copy)
                .font(mono)
                .padding([9, 12])
                .size(14)
                .style(theme::command_input_style),
            toggle("Regex", self.options.regex, Msg::ToggleRegex),
            toggle("Aa", self.options.case_sensitive, Msg::ToggleCase),
            toggle(tr("Inverter"), self.options.invert, Msg::ToggleInvert),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut list = column![].spacing(0);
        let kept = self.kept();
        if let Some(FilterResult::BadPattern(err)) = &self.result {
            list = list.push(
                text(trf("Expressão inválida: {err}", &[("err", err)]))
                    .size(12)
                    .font(tokens.font_regular())
                    .color(tokens.danger),
            );
        } else if kept.is_empty() {
            list = list.push(
                container(
                    text(if self.lines.is_empty() {
                        tr("Bloco sem saída")
                    } else {
                        tr("Nenhuma linha encontrada")
                    })
                    .size(13)
                    .font(tokens.font_medium())
                    .color(tokens.text_secondary),
                )
                .padding([22, 16])
                .width(Length::Fill)
                .center_x(Length::Fill),
            );
        }
        let number_width = self.lines.len().max(1).to_string().len();
        for &i in kept.iter().take(MAX_ROWS) {
            list = list.push(
                row![
                    text(format!("{:>number_width$}", i + 1))
                        .size(12)
                        .font(mono)
                        .color(tokens.text_muted),
                    text(&self.lines[i])
                        .size(12)
                        .font(mono)
                        .color(tokens.text_primary)
                        .wrapping(text::Wrapping::None),
                ]
                .spacing(12),
            );
        }
        if kept.len() > MAX_ROWS {
            list = list.push(
                text(trf(
                    "+{hidden} linhas (copie ou abra no editor para ver todas)",
                    &[("hidden", &(kept.len() - MAX_ROWS))],
                ))
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            );
        }

        let has_lines = !kept.is_empty();
        let action = |label: &'static str, msg: Msg| {
            button(text(label).size(11).font(tokens.font_medium()))
                .padding([4, 9])
                .style(theme::choice_button(false))
                .on_press_maybe(has_lines.then_some(msg))
        };
        let footer = row![
            text(trf(
                "{kept} de {total} linhas",
                &[("kept", &kept.len()), ("total", &self.lines.len())],
            ))
            .size(11)
            .font(tokens.font_regular())
            .color(tokens.text_muted),
            text(&self.command)
                .size(11)
                .font(mono)
                .color(tokens.text_muted)
                .wrapping(text::Wrapping::None),
            horizontal_space(),
            text(tr("Esc: Fechar"))
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            action(tr("Abrir no editor"), Msg::OpenInEditor),
            action(tr("Copiar linhas (Enter)"), Msg::Copy),
        ]
        .spacing(12)
        .align_y(Alignment::Center);

        container(
            column![
                search_row,
                horizontal_rule(1).style(theme::subtle_rule),
                scrollable(container(list).padding([0, 4]))
                    .height(Length::Fill)
                    .width(Length::Fill)
                    .direction(scrollable::Direction::Both {
                        vertical: scrollable::Scrollbar::default(),
                        horizontal: scrollable::Scrollbar::default(),
                    })
                    .style(theme::subtle_scrollbar),
                horizontal_rule(1).style(theme::subtle_rule),
                footer,
            ]
            .spacing(10),
        )
        .padding(14)
        .width(Length::Fixed(820.0))
        .height(Length::Fixed(520.0))
        .style(theme::palette_card)
        .into()
    }
}

/// Teclas enquanto o filtro está aberto.
pub fn key_msg(event: &Event, status: event::Status) -> Option<Msg> {
    let Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) = event else {
        return None;
    };
    match key {
        Key::Named(Named::Escape) => Some(Msg::Close),
        Key::Named(Named::Enter) if status == event::Status::Ignored => Some(Msg::Copy),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_string).collect()
    }

    fn kept(result: FilterResult) -> Vec<usize> {
        match result {
            FilterResult::Lines(keep) => keep,
            FilterResult::BadPattern(err) => panic!("bad pattern: {err}"),
        }
    }

    #[test]
    fn plain_text_ignores_case_by_default() {
        let out = lines("ok 1\nERROR disk\nwarning\nerror net");
        let opts = FilterOptions::default();
        assert_eq!(kept(filter_lines(&out, "error", opts)), vec![1, 3]);
        let case = FilterOptions {
            case_sensitive: true,
            ..opts
        };
        assert_eq!(kept(filter_lines(&out, "error", case)), vec![3]);
        assert_eq!(kept(filter_lines(&out, "", opts)), vec![0, 1, 2, 3]);
    }

    #[test]
    fn invert_keeps_lines_that_do_not_match() {
        let out = lines("a\nb\nab");
        let inv = FilterOptions {
            invert: true,
            ..FilterOptions::default()
        };
        assert_eq!(kept(filter_lines(&out, "a", inv)), vec![1]);
    }

    #[test]
    fn regex_mode_matches_and_reports_bad_patterns() {
        let out = lines("test a ... ok\ntest b ... FAILED\nrunning 2 tests");
        let re = FilterOptions {
            regex: true,
            ..FilterOptions::default()
        };
        assert_eq!(
            kept(filter_lines(&out, r"^test .* (ok|failed)$", re)),
            vec![0, 1]
        );
        assert!(matches!(
            filter_lines(&out, "(", re),
            FilterResult::BadPattern(_)
        ));
        // Sem regex, "(" é texto comum.
        assert!(kept(filter_lines(&out, "(", FilterOptions::default())).is_empty());
    }

    #[test]
    fn copy_takes_only_the_kept_lines_and_closes() {
        let mut filter = BlockFilter::default();
        let _: iced::Task<()> = filter.open("cargo test", "a 1\nb 2\na 3");
        filter.update(Msg::Query("a".into()));
        assert_eq!(filter.update(Msg::Copy), Outcome::Copy("a 1\na 3".into()));
        assert!(!filter.is_open());
    }

    #[test]
    fn open_in_editor_names_the_buffer_after_command_and_query() {
        let mut filter = BlockFilter::default();
        let _: iced::Task<()> = filter.open("make\nsecond line", "x\ny");
        filter.update(Msg::Query("y".into()));
        assert_eq!(
            filter.update(Msg::OpenInEditor),
            Outcome::OpenInEditor("make | y".into(), "y".into())
        );
    }

    #[test]
    fn nothing_to_copy_keeps_it_open() {
        let mut filter = BlockFilter::default();
        let _: iced::Task<()> = filter.open("ls", "x");
        filter.update(Msg::Query("zzz".into()));
        assert_eq!(filter.update(Msg::Copy), Outcome::None);
        assert!(filter.is_open());
    }
}
