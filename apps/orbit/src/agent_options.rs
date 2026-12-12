//! Modelo e esforço de uma aba de agente.
//!
//! Um cartão pequeno, aberto pelo chip discreto da aba do agente ou pela paleta, com duas
//! listas ("Padrão" deixa a CLI decidir). Aplicar guarda a escolha na sessão e reinicia o
//! agente com os novos argumentos; o Claude retoma a mesma conversa, os outros recomeçam.

use iced::keyboard::key::Named;
use iced::keyboard::{self, Key};
use iced::widget::{button, column, container, horizontal_space, pick_list, row, text};
use iced::{event, Alignment, Element, Event, Length};
use orbit_core::agent_options::{
    effort_label, model_names, supports_effort, supports_model, AgentRunOptions, EFFORT_LEVELS,
};
use orbit_core::{AgentKind, SessionId};

use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

/// Uma opção das listas; `value == None` é o padrão da CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub value: Option<String>,
    label: String,
}

impl Choice {
    fn default_choice() -> Self {
        Self {
            value: None,
            label: "Padrão".to_string(),
        }
    }

    fn model(name: &str) -> Self {
        Self {
            value: Some(name.to_string()),
            label: name.to_string(),
        }
    }

    fn effort(level: &str) -> Self {
        Self {
            value: Some(level.to_string()),
            label: effort_label(level).to_string(),
        }
    }
}

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

#[derive(Debug, Clone)]
pub enum Msg {
    Model(Choice),
    Effort(Choice),
    Apply,
    Close,
    Noop,
}

/// O que o app deve fazer depois de uma mensagem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    None,
    Closed,
    /// Guardar as opções na sessão e reiniciar o agente.
    Apply(SessionId, AgentRunOptions),
}

#[derive(Debug, Default)]
pub struct AgentOptionsDialog {
    target: Option<(SessionId, AgentKind)>,
    initial: AgentRunOptions,
    draft: AgentRunOptions,
}

impl AgentOptionsDialog {
    pub fn is_open(&self) -> bool {
        self.target.is_some()
    }

    pub fn open(&mut self, session: SessionId, kind: AgentKind, current: &AgentRunOptions) {
        let current = current.clone().sanitized(kind);
        self.target = Some((session, kind));
        self.initial = current.clone();
        self.draft = current;
    }

    pub fn close(&mut self) {
        self.target = None;
    }

    /// Mudou algo em relação ao que a aba já usa.
    pub fn is_changed(&self) -> bool {
        self.draft != self.initial
    }

    pub fn update(&mut self, msg: Msg) -> Outcome {
        match msg {
            Msg::Model(choice) => {
                self.draft.model = choice.value;
                Outcome::None
            }
            Msg::Effort(choice) => {
                self.draft.effort = choice.value;
                Outcome::None
            }
            Msg::Apply => {
                let Some((session, kind)) = self.target else {
                    return Outcome::None;
                };
                if !self.is_changed() {
                    self.close();
                    return Outcome::Closed;
                }
                let options = self.draft.clone().sanitized(kind);
                self.close();
                Outcome::Apply(session, options)
            }
            Msg::Close => {
                self.close();
                Outcome::Closed
            }
            Msg::Noop => Outcome::None,
        }
    }

    pub fn view(&self, tokens: ThemeTokens) -> Element<'_, Msg> {
        let Some((_, kind)) = self.target else {
            return container(text("")).into();
        };
        let label = |s: &'static str| {
            text(s)
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.text_secondary)
                .width(Length::Fixed(72.0))
        };

        let mut body = column![].spacing(10);
        if supports_model(kind) {
            let mut models = vec![Choice::default_choice()];
            models.extend(model_names(kind).iter().map(|m| Choice::model(m)));
            if let Some(current) = &self.draft.model {
                if !models.iter().any(|c| c.value.as_deref() == Some(current)) {
                    models.push(Choice::model(current));
                }
            }
            let selected = self
                .draft
                .model
                .as_deref()
                .map_or_else(Choice::default_choice, Choice::model);
            body = body.push(
                row![
                    label("Modelo"),
                    pick_list(models, Some(selected), Msg::Model)
                        .text_size(12)
                        .padding([5, 8])
                        .width(Length::Fill)
                        .style(theme::settings_pick_list)
                        .menu_style(theme::settings_pick_menu),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            );
        }
        if supports_effort(kind) {
            let mut levels = vec![Choice::default_choice()];
            levels.extend(EFFORT_LEVELS.iter().map(|l| Choice::effort(l)));
            let selected = self
                .draft
                .effort
                .as_deref()
                .map_or_else(Choice::default_choice, Choice::effort);
            body = body.push(
                row![
                    label("Esforço"),
                    pick_list(levels, Some(selected), Msg::Effort)
                        .text_size(12)
                        .padding([5, 8])
                        .width(Length::Fill)
                        .style(theme::settings_pick_list)
                        .menu_style(theme::settings_pick_menu),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            );
        }

        let hint = if kind == AgentKind::Claude {
            "Aplicar reinicia o agente e retoma a mesma conversa."
        } else {
            "Aplicar reinicia o agente. A conversa recomeça do zero."
        };

        let header = row![
            icons::icon(Icon::Agent, 14.0, tokens.accent),
            text(format!("Modelo e esforço · {}", kind.tab_title()))
                .size(13)
                .font(tokens.font_medium())
                .color(tokens.text_primary),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut apply = button(text("Aplicar e reiniciar").size(12))
            .padding([6, 12])
            .style(theme::primary_button);
        if self.is_changed() {
            apply = apply.on_press(Msg::Apply);
        }
        let footer = row![
            horizontal_space(),
            button(text("Cancelar").size(12))
                .padding([6, 12])
                .style(theme::secondary_button)
                .on_press(Msg::Close),
            apply,
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        container(
            column![
                header,
                body,
                text(hint)
                    .size(11)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
                footer,
            ]
            .spacing(14),
        )
        .padding(16)
        .width(Length::Fixed(360.0))
        .style(theme::palette_card)
        .into()
    }
}

pub fn key_msg(event: &Event, status: event::Status) -> Option<Msg> {
    let Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) = event else {
        return None;
    };
    match key {
        Key::Named(Named::Escape) => Some(Msg::Close),
        Key::Named(Named::Enter) if status == event::Status::Ignored => Some(Msg::Apply),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sid() -> SessionId {
        uuid::Uuid::new_v4()
    }

    #[test]
    fn apply_returns_sanitized_options_only_when_something_changed() {
        let mut d = AgentOptionsDialog::default();
        let s = sid();
        d.open(s, AgentKind::Claude, &AgentRunOptions::default());
        assert!(d.is_open());
        assert_eq!(d.update(Msg::Apply), Outcome::Closed);
        assert!(!d.is_open());

        d.open(s, AgentKind::Claude, &AgentRunOptions::default());
        d.update(Msg::Model(Choice::model("opus")));
        d.update(Msg::Effort(Choice::effort("high")));
        assert_eq!(
            d.update(Msg::Apply),
            Outcome::Apply(
                s,
                AgentRunOptions {
                    model: Some("opus".into()),
                    effort: Some("high".into()),
                }
            )
        );
    }

    #[test]
    fn going_back_to_default_counts_as_a_change_and_close_keeps_nothing() {
        let mut d = AgentOptionsDialog::default();
        let s = sid();
        let current = AgentRunOptions {
            model: Some("gpt-5".into()),
            effort: None,
        };
        d.open(s, AgentKind::Codex, &current);
        d.update(Msg::Model(Choice::default_choice()));
        assert!(d.is_changed());
        assert_eq!(d.update(Msg::Close), Outcome::Closed);
        d.open(s, AgentKind::Codex, &current);
        assert!(!d.is_changed());
        d.update(Msg::Model(Choice::default_choice()));
        assert_eq!(
            d.update(Msg::Apply),
            Outcome::Apply(s, AgentRunOptions::default())
        );
    }

    #[test]
    fn choice_labels_are_in_portuguese() {
        assert_eq!(Choice::default_choice().to_string(), "Padrão");
        assert_eq!(Choice::effort("medium").to_string(), "Médio");
        assert_eq!(Choice::model("sonnet").to_string(), "sonnet");
    }
}
