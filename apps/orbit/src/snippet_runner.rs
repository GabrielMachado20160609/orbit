//! Small form that asks a snippet's `{{variables}}` and previews the final command
//! before it runs (or is typed) in the active terminal.

use std::collections::HashMap;

use iced::widget::text::Wrapping;
use iced::widget::{
    button, column, container, horizontal_space, row, scrollable, text, text_input,
};
use iced::{Alignment, Element, Font, Length};
use orbit_core::snippets::{self, Snippet, Variable};

use crate::i18n::tr;
use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

const WIDTH: f32 = 520.0;

#[derive(Debug, Clone)]
pub enum Msg {
    Input(usize, String),
    /// Enter in field `n`: next field, or run after the last one.
    Submit(usize),
    Run,
    Insert,
    Close,
    Noop,
}

/// What the app should do after a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    None,
    Focus(usize),
    /// Send the command followed by Enter.
    Run {
        name: String,
        command: String,
    },
    /// Type the command at the prompt without running it.
    Insert {
        name: String,
        command: String,
    },
    Close,
}

struct Form {
    snippet: Snippet,
    vars: Vec<Variable>,
    values: Vec<String>,
}

impl Form {
    fn command(&self) -> String {
        let values: HashMap<String, String> = self
            .vars
            .iter()
            .zip(&self.values)
            .map(|(v, value)| (v.name.clone(), value.clone()))
            .collect();
        snippets::render(&self.snippet.command, &values)
    }
}

#[derive(Default)]
pub struct SnippetRunner {
    form: Option<Form>,
}

pub fn input_id(index: usize) -> text_input::Id {
    text_input::Id::new(format!("orbit-snippet-var-{index}"))
}

impl SnippetRunner {
    pub fn is_open(&self) -> bool {
        self.form.is_some()
    }

    /// Opens the form when the snippet has variables; otherwise runs it right away.
    pub fn start(&mut self, snippet: Snippet) -> Outcome {
        let vars = snippets::variables(&snippet.command);
        if vars.is_empty() {
            self.form = None;
            return Outcome::Run {
                name: snippet.name,
                command: snippet.command,
            };
        }
        let values = vars
            .iter()
            .map(|v| v.default.clone().unwrap_or_default())
            .collect();
        self.form = Some(Form {
            snippet,
            vars,
            values,
        });
        Outcome::Focus(0)
    }

    pub fn update(&mut self, msg: Msg) -> Outcome {
        let Some(form) = self.form.as_mut() else {
            return Outcome::None;
        };
        match msg {
            Msg::Input(index, value) => {
                if let Some(slot) = form.values.get_mut(index) {
                    *slot = value;
                }
                Outcome::None
            }
            Msg::Submit(index) if index + 1 < form.vars.len() => Outcome::Focus(index + 1),
            Msg::Submit(_) | Msg::Run => self.finish(true),
            Msg::Insert => self.finish(false),
            Msg::Close => {
                self.form = None;
                Outcome::Close
            }
            Msg::Noop => Outcome::None,
        }
    }

    fn finish(&mut self, run: bool) -> Outcome {
        let Some(form) = self.form.take() else {
            return Outcome::None;
        };
        let command = form.command();
        let name = form.snippet.name;
        if run {
            Outcome::Run { name, command }
        } else {
            Outcome::Insert { name, command }
        }
    }

    pub fn view(&self, tokens: ThemeTokens, mono: Font) -> Element<'_, Msg> {
        let Some(form) = self.form.as_ref() else {
            return column![].into();
        };

        let header = row![
            icons::icon(Icon::Zap, 14.0, tokens.accent),
            text(&form.snippet.name)
                .size(14)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
            horizontal_space(),
            button(icons::icon(Icon::Close, 12.0, tokens.text_muted))
                .padding([4, 6])
                .style(theme::icon_ghost_button)
                .on_press(Msg::Close),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut body = column![header].spacing(12);
        if !form.snippet.description.is_empty() {
            body = body.push(
                text(&form.snippet.description)
                    .size(12)
                    .font(tokens.font_regular())
                    .color(tokens.text_secondary),
            );
        }

        let mut fields = column![].spacing(10);
        for (index, (var, value)) in form.vars.iter().zip(&form.values).enumerate() {
            let placeholder = var.default.as_deref().unwrap_or("valor");
            fields = fields.push(
                column![
                    text(&var.name)
                        .size(11.5)
                        .font(tokens.font_medium())
                        .color(tokens.text_secondary),
                    text_input(placeholder, value)
                        .id(input_id(index))
                        .on_input(move |v| Msg::Input(index, v))
                        .on_submit(Msg::Submit(index))
                        .font(mono)
                        .size(12.5)
                        .padding([7, 10])
                        .style(theme::command_input_style),
                ]
                .spacing(4),
            );
        }
        body = body.push(scrollable(fields).height(Length::Shrink));

        body = body.push(
            column![
                text(tr("COMANDO"))
                    .size(10)
                    .font(tokens.font_semibold())
                    .color(tokens.text_muted),
                container(
                    text(form.command())
                        .size(12)
                        .font(mono)
                        .color(tokens.text_primary)
                )
                .padding([8, 10])
                .width(Length::Fill)
                .style(theme::settings_preview_box),
            ]
            .spacing(6),
        );

        let actions = row![
            text(tr("Enter avança. Esc fecha."))
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            horizontal_space(),
            button(
                text(tr("Inserir no terminal"))
                    .size(12)
                    .font(tokens.font_regular())
            )
            .padding([6, 12])
            .style(theme::secondary_button)
            .on_press(Msg::Insert),
            button(
                text(tr("Executar"))
                    .size(12)
                    .font(tokens.font_medium())
                    .wrapping(Wrapping::None),
            )
            .padding([6, 14])
            .style(theme::primary_button)
            .on_press(Msg::Run),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        body = body.push(actions);

        container(body)
            .padding(16)
            .width(Length::Fixed(WIDTH))
            .style(theme::palette_card)
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snippet(command: &str) -> Snippet {
        Snippet {
            name: "teste".into(),
            command: command.into(),
            description: String::new(),
        }
    }

    #[test]
    fn snippet_without_variables_runs_right_away() {
        let mut runner = SnippetRunner::default();
        assert_eq!(
            runner.start(snippet("ls -la")),
            Outcome::Run {
                name: "teste".into(),
                command: "ls -la".into()
            }
        );
        assert!(!runner.is_open());
    }

    #[test]
    fn form_fills_defaults_walks_fields_and_renders() {
        let mut runner = SnippetRunner::default();
        assert_eq!(
            runner.start(snippet("kubectl logs {{pod}} -n {{ns:prod}}")),
            Outcome::Focus(0)
        );
        assert_eq!(runner.update(Msg::Input(0, "api".into())), Outcome::None);
        assert_eq!(runner.update(Msg::Submit(0)), Outcome::Focus(1));
        assert_eq!(
            runner.update(Msg::Submit(1)),
            Outcome::Run {
                name: "teste".into(),
                command: "kubectl logs api -n prod".into()
            }
        );
        assert!(!runner.is_open());

        runner.start(snippet("echo {{x}}"));
        runner.update(Msg::Input(0, "oi".into()));
        assert_eq!(
            runner.update(Msg::Insert),
            Outcome::Insert {
                name: "teste".into(),
                command: "echo oi".into()
            }
        );
    }
}
