//! Configurações > Agentes: os CLIs detectados no PATH e os agentes cadastrados pelo usuário.
//!
//! Um agente cadastrado é um nome e uma linha de comando; ele aparece no iniciador de agentes
//! e na paleta ("Abrir agente: <nome>") e abre numa aba de agente como os embutidos.

use std::path::PathBuf;

use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, pick_list, row, text, toggler,
};
use iced::{Alignment, Element, Font, Length};
use orbit_core::agent_options::{ClaudeDefaults, CLAUDE_ADVISOR_CHOICES, CLAUDE_MODEL_CHOICES};
use orbit_core::custom_agents::{validate_new, CustomAgent};
use orbit_core::DetectedAgent;

use crate::i18n::tr;
use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

pub const NAME_INPUT_ID: &str = "orbit-settings-agent-name";

#[derive(Debug, Clone, Default)]
pub struct AgentsForm {
    pub name: String,
    pub command: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Name(String),
    Command(String),
    Add,
    Remove(String),
    ClaudeSkipPermissions(bool),
    ClaudeModel(ModelPick),
    ClaudeAdvisor(ModelPick),
}

/// Opção de modelo num seletor; `value` vazio é o padrão do próprio Claude Code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelPick {
    pub value: Option<String>,
    label: String,
}

impl ModelPick {
    fn new(value: Option<&str>, none_label: &str) -> Self {
        Self {
            value: value.map(str::to_string),
            label: value.unwrap_or(none_label).to_string(),
        }
    }
}

impl std::fmt::Display for ModelPick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

/// Opções do seletor: "nenhum" primeiro, depois `choices` e o valor salvo se for outro.
fn model_picks(choices: &[&str], current: Option<&str>, none_label: &str) -> Vec<ModelPick> {
    let mut picks = vec![ModelPick::new(None, none_label)];
    picks.extend(choices.iter().map(|c| ModelPick::new(Some(c), none_label)));
    if let Some(cur) = current.filter(|c| !choices.contains(c)) {
        picks.push(ModelPick::new(Some(cur), none_label));
    }
    picks
}

/// Aplica `msg`; devolve `true` quando a lista ou os padrões do Claude mudaram e precisam
/// ser salvos.
pub fn update(
    form: &mut AgentsForm,
    msg: Msg,
    list: &mut Vec<CustomAgent>,
    claude: &mut ClaudeDefaults,
) -> bool {
    match msg {
        Msg::ClaudeSkipPermissions(on) => {
            let changed = claude.skip_permissions != on;
            claude.skip_permissions = on;
            changed
        }
        Msg::ClaudeModel(pick) => {
            let changed = claude.model != pick.value;
            claude.model = pick.value;
            changed
        }
        Msg::ClaudeAdvisor(pick) => {
            let changed = claude.advisor != pick.value;
            claude.advisor = pick.value;
            changed
        }
        Msg::Name(v) => {
            form.name = v;
            form.error = None;
            false
        }
        Msg::Command(v) => {
            form.command = v;
            form.error = None;
            false
        }
        Msg::Add => match validate_new(&form.name, &form.command, list) {
            Ok(agent) => {
                list.push(agent);
                *form = AgentsForm::default();
                true
            }
            Err(err) => {
                form.error = Some(err);
                false
            }
        },
        Msg::Remove(id) => {
            let before = list.len();
            list.retain(|a| a.id != id);
            list.len() != before
        }
    }
}

fn caption<'a>(label: &'a str, tokens: ThemeTokens) -> Element<'a, Msg> {
    text(label)
        .size(10)
        .font(tokens.font_semibold())
        .color(tokens.text_muted)
        .into()
}

pub(crate) fn view_claude_defaults<'a>(
    claude: &'a ClaudeDefaults,
    tokens: ThemeTokens,
) -> Element<'a, Msg> {
    let label = |t: &'a str| {
        text(t)
            .size(12.5)
            .font(tokens.font_regular())
            .color(tokens.text_primary)
            .width(Length::Fixed(150.0))
    };
    let note = |t: &'a str| {
        text(t)
            .size(11)
            .font(tokens.font_regular())
            .color(tokens.text_muted)
    };
    let default_label = tr("Padrão do Claude");
    let none_label = tr("Nenhum");
    let model = pick_list(
        model_picks(CLAUDE_MODEL_CHOICES, claude.model.as_deref(), default_label),
        Some(ModelPick::new(claude.model.as_deref(), default_label)),
        Msg::ClaudeModel,
    )
    .text_size(12)
    .padding([5, 8])
    .width(Length::Fixed(170.0))
    .style(theme::settings_pick_list);
    let advisor = pick_list(
        model_picks(
            CLAUDE_ADVISOR_CHOICES,
            claude.advisor.as_deref(),
            none_label,
        ),
        Some(ModelPick::new(claude.advisor.as_deref(), none_label)),
        Msg::ClaudeAdvisor,
    )
    .text_size(12)
    .padding([5, 8])
    .width(Length::Fixed(170.0))
    .style(theme::settings_pick_list);
    let mut skip_row = row![
        label(tr("Pular permissões")),
        toggler(claude.skip_permissions)
            .size(18)
            .on_toggle(Msg::ClaudeSkipPermissions),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    if claude.skip_permissions {
        skip_row = skip_row.push(icons::icon(Icon::Alert, 12.0, tokens.warning));
    }
    column![
        caption(tr("PADRÕES DO CLAUDE"), tokens),
        skip_row,
        note(tr(
            "Abre com --dangerously-skip-permissions: o Claude roda comandos e edita arquivos sem perguntar. Use só em pastas em que você confia."
        )),
        row![label(tr("Modelo")), model]
            .spacing(10)
            .align_y(Alignment::Center),
        row![label("Advisor"), advisor]
            .spacing(10)
            .align_y(Alignment::Center),
        note(tr(
            "Valem para abas novas do Claude. O modelo escolhido em Modelo e esforço vence o padrão. O advisor precisa de um Claude Code recente e de um modelo principal compatível."
        )),
    ]
    .spacing(8)
    .into()
}

pub fn view_section<'a>(
    form: &'a AgentsForm,
    custom: &'a [(CustomAgent, Option<PathBuf>)],
    detected: &'a [DetectedAgent],
    claude: &'a ClaudeDefaults,
    tokens: ThemeTokens,
    mono: Font,
) -> Element<'a, Msg> {
    let path_text = |path: Option<String>, missing: &'a str, loud: bool| -> Element<'a, Msg> {
        match path {
            Some(p) => text(p).size(11).font(mono).color(tokens.text_muted).into(),
            None => text(missing)
                .size(11)
                .font(tokens.font_regular())
                .color(if loud {
                    tokens.warning
                } else {
                    tokens.text_muted
                })
                .into(),
        }
    };

    let mut builtins = column![caption(tr("DETECTADOS NO PATH"), tokens)].spacing(8);
    for agent in detected {
        builtins = builtins.push(
            row![
                text(&agent.name)
                    .size(12.5)
                    .font(tokens.font_regular())
                    .color(tokens.text_primary)
                    .width(Length::Fixed(150.0)),
                path_text(agent.short_path(), tr("Não encontrado no PATH"), false),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        );
    }

    let mut list = column![caption(tr("AGENTES PERSONALIZADOS"), tokens)].spacing(8);
    if custom.is_empty() {
        list = list.push(
            text(tr(
                "Nenhum ainda. Cadastre um CLI abaixo e ele aparece no iniciador de agentes.",
            ))
            .size(11)
            .font(tokens.font_regular())
            .color(tokens.text_muted),
        );
    }
    for (i, (agent, path)) in custom.iter().enumerate() {
        if i > 0 {
            list = list.push(horizontal_rule(1).style(theme::hairline_rule));
        }
        list = list.push(
            row![
                column![
                    text(&agent.name)
                        .size(12.5)
                        .font(tokens.font_medium())
                        .color(tokens.text_primary),
                    text(&agent.command)
                        .size(11)
                        .font(mono)
                        .color(tokens.text_secondary),
                    path_text(
                        path.as_ref().map(|p| p.display().to_string()),
                        tr("Programa não encontrado"),
                        true,
                    ),
                ]
                .spacing(3),
                horizontal_space(),
                button(
                    row![
                        icons::icon(Icon::Trash, 12.0, tokens.text_muted),
                        text(tr("Remover")).size(11).font(tokens.font_regular()),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([4, 8])
                .style(theme::danger_ghost_button)
                .on_press(Msg::Remove(agent.id.clone())),
            ]
            .align_y(Alignment::Center),
        );
    }

    let input = |placeholder: &'a str, value: &'a str, on: fn(String) -> Msg| {
        iced::widget::text_input(placeholder, value)
            .on_input(on)
            .on_submit(Msg::Add)
            .font(tokens.font_regular())
            .padding([6, 8])
            .size(12)
            .style(theme::command_input_style)
    };
    let mut add = column![
        caption(tr("CADASTRAR AGENTE"), tokens),
        row![
            input(tr("Nome (ex.: Aider)"), &form.name, Msg::Name)
                .id(iced::widget::text_input::Id::new(NAME_INPUT_ID))
                .width(Length::Fixed(170.0)),
            input(
                tr("Comando (ex.: aider --no-auto-commits)"),
                &form.command,
                Msg::Command
            )
            .width(Length::Fill),
            button(
                row![
                    icons::icon(Icon::Plus, 12.0, tokens.text_primary),
                    text(tr("Adicionar")).size(12).font(tokens.font_regular()),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([6, 10])
            .style(theme::secondary_button)
            .on_press(Msg::Add),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        text(tr(
            "O comando roda direto na pasta do workspace, sem shell: | e && não funcionam."
        ))
        .size(11)
        .font(tokens.font_regular())
        .color(tokens.text_muted),
    ]
    .spacing(8);
    if let Some(err) = &form.error {
        add = add.push(
            text(err)
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.warning),
        );
    }

    let card = |content: Element<'a, Msg>| {
        container(content)
            .padding(12)
            .width(Length::Fill)
            .style(theme::settings_section_card)
    };
    column![
        card(builtins.into()),
        card(view_claude_defaults(claude, tokens)),
        card(list.into()),
        card(add.into())
    ]
    .spacing(16)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_defaults_change_and_report_saves() {
        let mut form = AgentsForm::default();
        let mut list = Vec::new();
        let mut claude = ClaudeDefaults::default();
        assert!(update(
            &mut form,
            Msg::ClaudeSkipPermissions(true),
            &mut list,
            &mut claude
        ));
        assert!(!update(
            &mut form,
            Msg::ClaudeSkipPermissions(true),
            &mut list,
            &mut claude
        ));
        let sonnet = ModelPick::new(Some("sonnet"), "Padrão");
        assert!(update(
            &mut form,
            Msg::ClaudeModel(sonnet.clone()),
            &mut list,
            &mut claude
        ));
        assert!(!update(
            &mut form,
            Msg::ClaudeModel(sonnet),
            &mut list,
            &mut claude
        ));
        let opus = ModelPick::new(Some("opus"), "Nenhum");
        assert!(update(
            &mut form,
            Msg::ClaudeAdvisor(opus),
            &mut list,
            &mut claude
        ));
        assert_eq!(
            claude,
            ClaudeDefaults {
                skip_permissions: true,
                model: Some("sonnet".into()),
                advisor: Some("opus".into()),
            }
        );
        let off = ModelPick::new(None, "Nenhum");
        assert!(update(
            &mut form,
            Msg::ClaudeAdvisor(off),
            &mut list,
            &mut claude
        ));
        assert_eq!(claude.advisor, None);
    }

    #[test]
    fn model_picks_put_default_first_and_keep_a_custom_saved_value() {
        let picks = model_picks(&["sonnet", "opus"], Some("claude-opus-5-5"), "Padrão");
        let labels: Vec<String> = picks.iter().map(ToString::to_string).collect();
        assert_eq!(labels, ["Padrão", "sonnet", "opus", "claude-opus-5-5"]);
        assert_eq!(picks[0].value, None);
        assert_eq!(model_picks(&["sonnet"], Some("sonnet"), "Padrão").len(), 2);
    }

    #[test]
    fn add_validates_clears_the_form_and_remove_reports_changes() {
        let mut form = AgentsForm::default();
        let mut list = Vec::new();
        let mut claude = ClaudeDefaults::default();
        update(&mut form, Msg::Name("Aider".into()), &mut list, &mut claude);
        assert!(!update(&mut form, Msg::Add, &mut list, &mut claude));
        assert!(form.error.is_some());
        update(
            &mut form,
            Msg::Command("aider --yes".into()),
            &mut list,
            &mut claude,
        );
        assert!(form.error.is_none());
        assert!(update(&mut form, Msg::Add, &mut list, &mut claude));
        assert_eq!(list.len(), 1);
        assert!(form.name.is_empty() && form.command.is_empty());

        form.name = "aider".into();
        form.command = "x".into();
        assert!(!update(&mut form, Msg::Add, &mut list, &mut claude));
        assert_eq!(form.name, "aider");

        assert!(!update(
            &mut form,
            Msg::Remove("nope".into()),
            &mut list,
            &mut claude
        ));
        assert!(update(
            &mut form,
            Msg::Remove("aider".into()),
            &mut list,
            &mut claude
        ));
        assert!(list.is_empty());
    }
}
