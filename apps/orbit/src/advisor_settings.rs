//! Configurações > Orquestrador: models and call limit of ADVISOR mode.
//!
//! Same rows as the other settings sections (label and description on the
//! left, control on the right): executor, advisor and the most advisor calls
//! per run.

use iced::widget::{button, column, container, pick_list, row, text};
use iced::{Alignment, Element, Length};
use orbit_core::orchestrator_advisor::{AdvisorSettings, MAX_ADVISOR_CALLS};
use orbit_core::{model_for, model_options, AgentKind, ManualEntry, ModelChoice, TaskTier};

use crate::density::DensityMetrics;
use crate::i18n::tr;
use crate::icons::{self, Icon};
use crate::orchestrator_ui::ProviderPick;
use crate::settings_ui;
use crate::theme::{self, ThemeTokens};

/// One change made in the section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdvisorEdit {
    ExecutorProvider(ProviderPick),
    ExecutorModel(ModelChoice),
    AdvisorProvider(ProviderPick),
    AdvisorModel(ModelChoice),
    Calls(u32),
}

/// Apply `edit`. Picking a provider also picks its default model for the
/// role: light tier for the executor, heavy tier for the advisor.
pub fn apply(settings: &mut AdvisorSettings, edit: AdvisorEdit) {
    match edit {
        AdvisorEdit::ExecutorProvider(p) => {
            settings.executor = ManualEntry::new(p.kind, &model_for(p.kind, TaskTier::Light));
        }
        AdvisorEdit::AdvisorProvider(p) => {
            settings.advisor = ManualEntry::new(p.kind, &model_for(p.kind, TaskTier::Heavy));
        }
        AdvisorEdit::ExecutorModel(m) => set_model(&mut settings.executor, m),
        AdvisorEdit::AdvisorModel(m) => set_model(&mut settings.advisor, m),
        AdvisorEdit::Calls(n) => settings.max_calls = n.clamp(1, MAX_ADVISOR_CALLS),
    }
}

fn set_model(entry: &mut ManualEntry, m: ModelChoice) {
    entry.model = m.model;
    entry.effort = m.effort;
}

/// "haiku (Claude Code)" style label for the orchestrator tab.
pub fn entry_label(entry: &ManualEntry) -> String {
    match entry.resolved() {
        Some((_, m)) => m.to_string(),
        None => entry.model.clone(),
    }
}

/// The section body.
pub fn view<'a, M: Clone + 'a>(
    settings: &AdvisorSettings,
    picks: Vec<ProviderPick>,
    narrow: bool,
    density: DensityMetrics,
    tokens: ThemeTokens,
    on_edit: impl Fn(AdvisorEdit) -> M + Clone + 'a,
) -> Element<'a, M> {
    let model_row = |entry: &ManualEntry,
                     to_provider: fn(ProviderPick) -> AdvisorEdit,
                     to_model: fn(ModelChoice) -> AdvisorEdit|
     -> Element<'a, M> {
        let resolved = entry.resolved();
        let kind = resolved.as_ref().map(|(k, _)| *k);
        let on_provider = on_edit.clone();
        let on_model = on_edit.clone();
        let provider = pick_list(picks.clone(), kind.map(|kind| ProviderPick { kind }), {
            move |p| on_provider(to_provider(p))
        })
        .text_size(12)
        .padding([5, 8])
        .width(Length::Fixed(150.0))
        .style(theme::settings_pick_list);
        let model = pick_list(
            model_options(kind.unwrap_or(AgentKind::Claude)),
            resolved.map(|(_, m)| m),
            move |m| on_model(to_model(m)),
        )
        .text_size(12)
        .padding([5, 8])
        .width(Length::Fixed(170.0))
        .style(theme::settings_pick_list);
        row![provider, model]
            .spacing(8)
            .align_y(Alignment::Center)
            .into()
    };

    let calls = settings.call_limit();
    let stepper = |icon: Icon, enabled: bool, value: u32| -> Element<'a, M> {
        let mut b = button(
            container(icons::icon(icon, 12.0, tokens.text_primary)).center_x(Length::Fixed(18.0)),
        )
        .padding([6, 6])
        .style(theme::settings_stepper_button);
        if enabled {
            b = b.on_press(on_edit(AdvisorEdit::Calls(value)));
        }
        b.into()
    };
    let calls_control: Element<'a, M> = row![
        stepper(Icon::Minus, calls > 1, calls.saturating_sub(1)),
        container(
            text(calls.to_string())
                .size(13)
                .font(tokens.font_medium())
                .color(tokens.text_primary)
        )
        .center_x(Length::Fixed(34.0)),
        stepper(Icon::Plus, calls < MAX_ADVISOR_CALLS, calls + 1),
    ]
    .spacing(4)
    .align_y(Alignment::Center)
    .into();

    settings_ui::card(column![
        settings_ui::section_title(tr("Modo Advisor"), tokens),
        settings_ui::hairline(),
        settings_ui::rows(vec![
            settings_ui::settings_row(
                "Executor",
                tr("Modelo barato que planeja e executa cada subtarefa."),
                model_row(
                    &settings.executor,
                    AdvisorEdit::ExecutorProvider,
                    AdvisorEdit::ExecutorModel
                ),
                narrow,
                density,
                tokens,
            ),
            settings_ui::settings_row(
                tr("Conselheiro"),
                tr("Modelo forte chamado antes do plano, quando a mesma subtarefa falha duas vezes e antes do resultado final."),
                model_row(
                    &settings.advisor,
                    AdvisorEdit::AdvisorProvider,
                    AdvisorEdit::AdvisorModel
                ),
                narrow,
                density,
                tokens,
            ),
            settings_ui::settings_row(
                tr("Limite de chamadas"),
                tr("Máximo de chamadas ao conselheiro por execução. Sem chamadas restantes, o executor segue sozinho."),
                calls_control,
                narrow,
                density,
                tokens,
            ),
        ]),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picking_a_provider_picks_the_role_default_model() {
        let mut s = AdvisorSettings::default_for(AgentKind::Claude);
        apply(
            &mut s,
            AdvisorEdit::AdvisorProvider(ProviderPick {
                kind: AgentKind::Codex,
            }),
        );
        assert_eq!(s.advisor.provider, "codex");
        assert_eq!(s.advisor.effort.as_deref(), Some("high"));
        apply(
            &mut s,
            AdvisorEdit::ExecutorProvider(ProviderPick {
                kind: AgentKind::Codex,
            }),
        );
        assert_eq!(s.executor.model, "gpt-5-mini");
        apply(
            &mut s,
            AdvisorEdit::ExecutorModel(ModelChoice {
                model: "gpt-5".into(),
                effort: None,
            }),
        );
        assert_eq!(entry_label(&s.executor), "gpt-5");
    }

    #[test]
    fn call_limit_stays_in_range() {
        let mut s = AdvisorSettings::default_for(AgentKind::Claude);
        apply(&mut s, AdvisorEdit::Calls(0));
        assert_eq!(s.max_calls, 1);
        apply(&mut s, AdvisorEdit::Calls(99));
        assert_eq!(s.max_calls, MAX_ADVISOR_CALLS);
    }
}
