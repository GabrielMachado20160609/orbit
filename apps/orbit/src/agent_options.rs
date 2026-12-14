//! Modelo e esforço de uma aba de agente.
//!
//! Um cartão pequeno, aberto pelo chip discreto da aba do agente ou pela paleta. O modelo tem
//! busca: o campo filtra o catálogo e os modelos já usados em outras abas, e um nome fora da
//! lista pode ser usado como está. O esforço é uma lista curta ("Padrão" deixa a CLI decidir). Aplicar guarda a escolha na sessão e reinicia o
//! agente com os novos argumentos; o Claude retoma a mesma conversa, os outros recomeçam.

use iced::keyboard::key::Named;
use iced::keyboard::{self, Key};
use iced::widget::{
    button, column, container, horizontal_space, pick_list, row, scrollable, text, text_input,
};
use iced::{event, Alignment, Element, Event, Length, Task};
use orbit_core::agent_options::{
    effort_label, is_model_name, model_names, supports_effort, supports_model, AgentRunOptions,
    EFFORT_LEVELS,
};
use orbit_core::{AgentKind, SessionId};

use crate::i18n::{tr, trf};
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
            label: tr("Padrão").to_string(),
        }
    }

    fn effort(level: &str) -> Self {
        Self {
            value: Some(level.to_string()),
            label: tr(effort_label(level)).to_string(),
        }
    }
}

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

const SEARCH_ID: &str = "orbit-agent-model-search";

/// Linhas da lista de modelos mostradas de uma vez.
const MAX_MODEL_ROWS: usize = 8;

/// Uma linha da busca de modelos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelRow {
    Default,
    Known(String),
    /// Nome digitado que não está na lista.
    Custom(String),
}

impl ModelRow {
    fn value(&self) -> Option<&str> {
        match self {
            Self::Default => None,
            Self::Known(m) | Self::Custom(m) => Some(m),
        }
    }
}

fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ã' => 'a',
            'é' | 'ê' => 'e',
            'í' => 'i',
            'ó' | 'ô' | 'õ' => 'o',
            'ú' => 'u',
            'ç' => 'c',
            other => other,
        })
        .collect()
}

/// Filtra `known` pela busca: primeiro os que começam com ela, depois os que a contêm, depois
/// os que têm as letras na ordem. "Padrão" entra com a busca vazia ou parecida com ela, e um
/// nome válido que não está na lista vira a última linha.
pub fn model_rows(known: &[String], query: &str) -> Vec<ModelRow> {
    let q = fold(query.trim());
    let mut rows = Vec::new();
    if q.is_empty() || "padrao".starts_with(&q) || "default".starts_with(&q) {
        rows.push(ModelRow::Default);
    }
    let mut scored: Vec<(u8, usize, &String)> = known
        .iter()
        .enumerate()
        .filter_map(|(i, m)| {
            let name = fold(m);
            let rank = if q.is_empty() || name.starts_with(&q) {
                0
            } else if name.contains(&q) {
                1
            } else if is_subsequence(&q, &name) {
                2
            } else {
                return None;
            };
            Some((rank, i, m))
        })
        .collect();
    scored.sort();
    rows.extend(
        scored
            .into_iter()
            .map(|(_, _, m)| ModelRow::Known(m.clone())),
    );
    let typed = query.trim();
    if !typed.is_empty()
        && is_model_name(typed)
        && !known.iter().any(|m| m.eq_ignore_ascii_case(typed))
    {
        rows.push(ModelRow::Custom(typed.to_string()));
    }
    rows
}

fn is_subsequence(needle: &str, hay: &str) -> bool {
    let mut it = hay.chars();
    needle.chars().all(|c| it.any(|h| h == c))
}

#[derive(Debug, Clone)]
pub enum Msg {
    Query(String),
    Move(isize),
    PickModel(usize),
    /// Enter no campo de busca.
    Submit,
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
    /// Catálogo da CLI mais os modelos usados em outras abas do mesmo agente.
    known: Vec<String>,
    query: String,
    rows: Vec<ModelRow>,
    selected: usize,
}

impl AgentOptionsDialog {
    pub fn is_open(&self) -> bool {
        self.target.is_some()
    }

    /// Abre para `session`; `used` são modelos escolhidos em outras abas deste agente.
    pub fn open(
        &mut self,
        session: SessionId,
        kind: AgentKind,
        current: &AgentRunOptions,
        used: &[String],
    ) -> Task<Msg> {
        let current = current.clone().sanitized(kind);
        self.target = Some((session, kind));
        self.known = model_names(kind);
        for m in used.iter().chain(current.model.iter()) {
            if supports_model(kind) && is_model_name(m) && !self.known.contains(m) {
                self.known.push(m.clone());
            }
        }
        self.initial = current.clone();
        self.draft = current;
        self.set_query(String::new());
        text_input::focus(text_input::Id::new(SEARCH_ID))
    }

    fn set_query(&mut self, query: String) {
        self.query = query;
        self.rows = model_rows(&self.known, &self.query);
        let current = self.draft.model.as_deref();
        self.selected = if self.query.trim().is_empty() {
            self.rows
                .iter()
                .position(|r| r.value() == current)
                .unwrap_or(0)
        } else {
            0
        };
    }

    fn pick_model(&mut self, index: usize) {
        if let Some(row) = self.rows.get(index) {
            self.draft.model = row.value().map(str::to_string);
            self.selected = index;
        }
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
            Msg::Query(q) => {
                self.set_query(q);
                Outcome::None
            }
            Msg::Move(delta) => {
                let len = self.rows.len().min(MAX_MODEL_ROWS);
                if len > 0 {
                    self.selected =
                        (self.selected as isize + delta).rem_euclid(len as isize) as usize;
                }
                Outcome::None
            }
            Msg::PickModel(index) => {
                self.pick_model(index);
                Outcome::None
            }
            Msg::Submit => {
                // Primeiro Enter escolhe a linha destacada; com ela já escolhida, aplica.
                let highlighted = self.rows.get(self.selected).map(|r| r.value());
                match highlighted {
                    Some(value) if value != self.draft.model.as_deref() => {
                        self.pick_model(self.selected);
                        Outcome::None
                    }
                    _ => self.update(Msg::Apply),
                }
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
            body = body.push(self.view_model_search(tokens));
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
                    label(tr("Esforço")),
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
            tr("Aplicar reinicia o agente e retoma a mesma conversa.")
        } else {
            tr("Aplicar reinicia o agente. A conversa recomeça do zero.")
        };

        let header = row![
            icons::icon(Icon::Agent, 14.0, tokens.accent),
            text(trf(
                "Modelo e esforço · {name}",
                &[("name", &kind.tab_title())]
            ))
            .size(13)
            .font(tokens.font_medium())
            .color(tokens.text_primary),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut apply = button(text(tr("Aplicar e reiniciar")).size(12))
            .padding([6, 12])
            .style(theme::primary_button);
        if self.is_changed() {
            apply = apply.on_press(Msg::Apply);
        }
        let footer = row![
            horizontal_space(),
            button(text(tr("Cancelar")).size(12))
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

impl AgentOptionsDialog {
    fn view_model_search(&self, tokens: ThemeTokens) -> Element<'_, Msg> {
        let current = self.draft.model.as_deref().unwrap_or(tr("Padrão"));
        let header = row![
            text(tr("Modelo"))
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.text_secondary),
            horizontal_space(),
            text(current)
                .size(12)
                .font(tokens.font_medium())
                .color(tokens.text_primary),
        ]
        .align_y(Alignment::Center);
        let search = row![
            icons::icon(Icon::Search, 13.0, tokens.text_muted),
            text_input(tr("Buscar ou digitar um modelo..."), &self.query)
                .id(text_input::Id::new(SEARCH_ID))
                .on_input(Msg::Query)
                .on_submit(Msg::Submit)
                .font(tokens.font_regular())
                .padding([6, 8])
                .size(12)
                .style(theme::command_input_style),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut list = column![].spacing(1);
        if self.rows.is_empty() {
            list = list.push(
                text(tr("Nenhum modelo com esse nome"))
                    .size(11)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
            );
        }
        for (i, r) in self.rows.iter().take(MAX_MODEL_ROWS).enumerate() {
            let chosen = r.value() == self.draft.model.as_deref();
            let (name, note) = match r {
                ModelRow::Default => (tr("Padrão").to_string(), tr("o que a CLI usar")),
                ModelRow::Known(m) => (m.clone(), ""),
                ModelRow::Custom(m) => (trf("Usar \"{m}\"", &[("m", m)]), tr("fora da lista")),
            };
            let mut line = row![text(name)
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.text_primary)]
            .spacing(8)
            .align_y(Alignment::Center);
            line = line.push(horizontal_space());
            if !note.is_empty() {
                line = line.push(
                    text(note)
                        .size(11)
                        .font(tokens.font_regular())
                        .color(tokens.text_muted),
                );
            }
            if chosen {
                line = line.push(
                    container(text(""))
                        .width(Length::Fixed(6.0))
                        .height(Length::Fixed(6.0))
                        .style(theme::status_badge(tokens.accent)),
                );
            }
            list = list.push(
                button(line)
                    .width(Length::Fill)
                    .padding([5, 8])
                    .style(theme::palette_item_button(i == self.selected))
                    .on_press(Msg::PickModel(i)),
            );
        }
        column![
            header,
            search,
            scrollable(list)
                .height(Length::Shrink)
                .style(theme::subtle_scrollbar),
        ]
        .spacing(6)
        .into()
    }
}

pub fn key_msg(event: &Event, status: event::Status) -> Option<Msg> {
    let Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) = event else {
        return None;
    };
    match key {
        Key::Named(Named::Escape) => Some(Msg::Close),
        Key::Named(Named::ArrowUp) => Some(Msg::Move(-1)),
        Key::Named(Named::ArrowDown) => Some(Msg::Move(1)),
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

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn pick(d: &mut AgentOptionsDialog, query: &str) {
        d.update(Msg::Query(query.to_string()));
        d.update(Msg::PickModel(0));
    }

    #[test]
    fn rows_rank_prefix_then_contains_then_letters_and_offer_custom_names() {
        let known = names(&["haiku", "sonnet", "opus", "claude-opus-x"]);
        assert_eq!(model_rows(&known, "").len(), 5);
        assert_eq!(
            model_rows(&known, "op"),
            vec![
                ModelRow::Known("opus".into()),
                ModelRow::Known("claude-opus-x".into()),
                ModelRow::Custom("op".into()),
            ]
        );
        assert_eq!(
            model_rows(&known, "snt"),
            vec![
                ModelRow::Known("sonnet".into()),
                ModelRow::Custom("snt".into())
            ]
        );
        assert_eq!(model_rows(&known, "Padrão")[0], ModelRow::Default);
        let upper = model_rows(&known, "OPUS");
        assert_eq!(upper[0], ModelRow::Known("opus".into()));
        assert!(!upper.contains(&ModelRow::Custom("OPUS".into())));
        assert!(model_rows(&known, "a b").is_empty());
        assert!(model_rows(&known, "-zz").is_empty());
    }

    #[test]
    fn apply_returns_sanitized_options_only_when_something_changed() {
        let mut d = AgentOptionsDialog::default();
        let s = sid();
        let _ = d.open(s, AgentKind::Claude, &AgentRunOptions::default(), &[]);
        assert!(d.is_open());
        assert_eq!(d.update(Msg::Apply), Outcome::Closed);
        assert!(!d.is_open());

        let _ = d.open(s, AgentKind::Claude, &AgentRunOptions::default(), &[]);
        pick(&mut d, "opus");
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
    fn enter_picks_the_highlighted_model_then_applies() {
        let mut d = AgentOptionsDialog::default();
        let s = sid();
        let _ = d.open(s, AgentKind::Claude, &AgentRunOptions::default(), &[]);
        d.update(Msg::Query("my-model".into()));
        assert_eq!(d.update(Msg::Submit), Outcome::None);
        assert_eq!(d.draft.model.as_deref(), Some("my-model"));
        assert_eq!(
            d.update(Msg::Submit),
            Outcome::Apply(
                s,
                AgentRunOptions {
                    model: Some("my-model".into()),
                    effort: None,
                }
            )
        );
    }

    #[test]
    fn models_used_in_other_tabs_join_the_list_and_default_is_preselected() {
        let mut d = AgentOptionsDialog::default();
        let current = AgentRunOptions {
            model: Some("gpt-5".into()),
            effort: None,
        };
        let _ = d.open(
            sid(),
            AgentKind::Codex,
            &current,
            &names(&["o3", "bad name"]),
        );
        assert!(d.known.contains(&"o3".to_string()));
        assert!(!d.known.iter().any(|m| m == "bad name"));
        assert_eq!(d.rows[d.selected], ModelRow::Known("gpt-5".into()));
        d.update(Msg::Move(-2));
        assert_eq!(d.rows[d.selected], ModelRow::Default);
        d.update(Msg::Move(-1));
        assert_eq!(d.rows[d.selected], ModelRow::Known("o3".into()));
    }

    #[test]
    fn going_back_to_default_counts_as_a_change_and_close_keeps_nothing() {
        let mut d = AgentOptionsDialog::default();
        let s = sid();
        let current = AgentRunOptions {
            model: Some("gpt-5".into()),
            effort: None,
        };
        let _ = d.open(s, AgentKind::Codex, &current, &[]);
        pick(&mut d, "");
        assert!(d.is_changed());
        assert_eq!(d.update(Msg::Close), Outcome::Closed);
        let _ = d.open(s, AgentKind::Codex, &current, &[]);
        assert!(!d.is_changed());
        pick(&mut d, "");
        assert_eq!(
            d.update(Msg::Apply),
            Outcome::Apply(s, AgentRunOptions::default())
        );
    }

    #[test]
    fn choice_labels_are_in_portuguese() {
        assert_eq!(Choice::default_choice().to_string(), "Padrão");
        assert_eq!(Choice::effort("medium").to_string(), "Médio");
    }
}
