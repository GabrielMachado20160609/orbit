//! Confirmação antes de fechar aba, painel ou a janela com agente ou comando em execução.
//!
//! Fechar mata o PTY: o agente perde a conversa em andamento e o comando é interrompido.
//! A regra de decisão é pura (testável) e o diálogo lista os títulos afetados.

use iced::widget::{button, column, container, horizontal_rule, horizontal_space, row, text};
use iced::{Alignment, Element, Length};
use orbit_core::storage::CloseConfirmMode;

use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

/// Títulos listados no diálogo antes de "e mais N".
const MAX_LISTED: usize = 6;

/// O que ainda roda numa aba ou painel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    /// Agente vivo (trabalhando ou aguardando você).
    Agent,
    /// Bloco de comando que ainda não terminou.
    Command,
}

impl Activity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Agent => tr("agente ativo"),
            Self::Command => tr("comando em execução"),
        }
    }
}

/// Uma aba (ou painel) que vai fechar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub title: String,
    pub activity: Option<Activity>,
}

/// Linha do diálogo: título e, quando houver, o que ainda roda.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Affected {
    pub title: String,
    pub activity: Option<Activity>,
}

/// Decide se o fechamento pede confirmação e o que listar. Vazio = fecha direto.
/// `window` diz se é a janela inteira (todas as abas de todos os workspaces).
pub fn affected(mode: CloseConfirmMode, candidates: &[Candidate], window: bool) -> Vec<Affected> {
    let busy = || {
        candidates
            .iter()
            .filter(|c| c.activity.is_some())
            .map(|c| Affected {
                title: c.title.clone(),
                activity: c.activity,
            })
            .collect::<Vec<_>>()
    };
    match mode {
        CloseConfirmMode::Never => Vec::new(),
        CloseConfirmMode::ActiveWork => busy(),
        CloseConfirmMode::MultipleTabs if window && candidates.len() > 1 => {
            // Ativas primeiro: são as que importam se o usuário só olhar o topo da lista.
            let mut all: Vec<Affected> = busy();
            all.extend(
                candidates
                    .iter()
                    .filter(|c| c.activity.is_none())
                    .map(|c| Affected {
                        title: c.title.clone(),
                        activity: None,
                    }),
            );
            all
        }
        CloseConfirmMode::MultipleTabs => busy(),
    }
}

/// Atividade de uma aba a partir dos painéis: agente vence comando.
pub fn combine(activities: impl IntoIterator<Item = Option<Activity>>) -> Option<Activity> {
    let mut found = None;
    for activity in activities.into_iter().flatten() {
        if activity == Activity::Agent {
            return Some(Activity::Agent);
        }
        found = Some(activity);
    }
    found
}

/// O que fecha, para seguir depois da confirmação.
#[derive(Debug, Clone)]
pub enum Target<Tab, Pane, Window> {
    Tab(Tab),
    /// `None` = painel em foco (Ctrl+W).
    Pane(Option<Pane>),
    Window(Window),
}

#[derive(Debug, Clone)]
pub struct PendingClose<Tab, Pane, Window> {
    pub target: Target<Tab, Pane, Window>,
    pub affected: Vec<Affected>,
}

/// Escolha no diálogo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseChoice {
    Proceed,
    Cancel,
}

fn heading<T, P, W>(pending: &PendingClose<T, P, W>) -> &'static str {
    match pending.target {
        Target::Window(_) => tr("Fechar o Orbit?"),
        Target::Pane(_) => tr("Fechar painel?"),
        Target::Tab(_) => tr("Fechar aba?"),
    }
}

fn body<T, P, W>(pending: &PendingClose<T, P, W>) -> &'static str {
    let any_busy = pending.affected.iter().any(|a| a.activity.is_some());
    if !any_busy {
        tr("Todas as abas abertas serão fechadas.")
    } else if matches!(pending.target, Target::Window(_)) {
        tr("O que ainda roda nestas abas será encerrado.")
    } else {
        tr("O que ainda roda aqui será encerrado.")
    }
}

pub fn view<T, P, W>(
    pending: &PendingClose<T, P, W>,
    tokens: ThemeTokens,
) -> Element<'_, CloseChoice> {
    let header = row![
        icons::icon(Icon::Alert, 16.0, tokens.warning),
        text(heading(pending))
            .size(15)
            .font(tokens.font_semibold())
            .color(tokens.text_primary),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let mut list = column![].spacing(6);
    for item in pending.affected.iter().take(MAX_LISTED) {
        let mut line = row![text(item.title.clone())
            .size(13)
            .font(tokens.font_medium())
            .color(tokens.text_primary)]
        .spacing(8)
        .align_y(Alignment::Center);
        if let Some(activity) = item.activity {
            line = line.push(horizontal_space()).push(
                text(activity.label())
                    .size(11.5)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
            );
        }
        list = list.push(line);
    }
    let hidden = pending.affected.len().saturating_sub(MAX_LISTED);
    if hidden > 0 {
        list = list.push(
            text(trf("e mais {hidden}", &[("hidden", &hidden)]))
                .size(11.5)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
        );
    }

    let actions = row![
        button(text(tr("Cancelar")).size(12).font(tokens.font_regular()))
            .padding([7, 12])
            .style(theme::secondary_button)
            .on_press(CloseChoice::Cancel),
        horizontal_space(),
        button(
            text(tr("Fechar mesmo assim"))
                .size(12)
                .font(tokens.font_medium())
        )
        .padding([7, 14])
        .style(theme::primary_button)
        .on_press(CloseChoice::Proceed),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    container(
        column![
            header,
            text(body(pending))
                .size(13)
                .font(tokens.font_regular())
                .color(tokens.text_secondary),
            list,
            horizontal_rule(1).style(theme::subtle_rule),
            actions,
        ]
        .spacing(14),
    )
    .padding(18)
    .width(Length::Fixed(460.0))
    .style(theme::palette_card)
    .into()
}

/// Segmentos de Configurações > Terminal > Janela.
pub fn settings_control<'a>(
    current: CloseConfirmMode,
    tokens: ThemeTokens,
) -> Element<'a, CloseConfirmMode> {
    let mut segments = row![].spacing(2);
    for mode in CloseConfirmMode::ALL {
        segments = segments.push(
            button(
                container(text(tr(mode.label())).size(12).font(tokens.font_regular()))
                    .center_x(Length::Shrink)
                    .padding([0, 4]),
            )
            .padding([5, 12])
            .style(theme::settings_segment_button(current == mode))
            .on_press(mode),
        );
    }
    container(segments)
        .padding(2)
        .style(theme::settings_segment_track)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mode_label_has_english_text() {
        for mode in CloseConfirmMode::ALL {
            assert!(crate::i18n::has_english(mode.label()), "{}", mode.label());
        }
    }

    fn tab(title: &str, activity: Option<Activity>) -> Candidate {
        Candidate {
            title: title.to_string(),
            activity,
        }
    }

    fn titles(list: &[Affected]) -> Vec<&str> {
        list.iter().map(|a| a.title.as_str()).collect()
    }

    #[test]
    fn idle_tab_closes_without_asking() {
        for mode in CloseConfirmMode::ALL {
            assert!(affected(mode, &[tab("bash", None)], false).is_empty());
        }
    }

    #[test]
    fn active_work_asks_for_agent_or_command() {
        let mode = CloseConfirmMode::ActiveWork;
        let agent = affected(mode, &[tab("claude", Some(Activity::Agent))], false);
        assert_eq!(titles(&agent), vec!["claude"]);
        let cmd = affected(mode, &[tab("build", Some(Activity::Command))], false);
        assert_eq!(cmd[0].activity, Some(Activity::Command));
        assert!(affected(
            CloseConfirmMode::Never,
            &[tab("x", Some(Activity::Agent))],
            true
        )
        .is_empty());
    }

    #[test]
    fn window_lists_only_busy_tabs_by_default() {
        let tabs = [
            tab("bash", None),
            tab("claude", Some(Activity::Agent)),
            tab("npm", Some(Activity::Command)),
        ];
        let list = affected(CloseConfirmMode::ActiveWork, &tabs, true);
        assert_eq!(titles(&list), vec!["claude", "npm"]);
        let idle = [tab("a", None), tab("b", None)];
        assert!(affected(CloseConfirmMode::ActiveWork, &idle, true).is_empty());
    }

    #[test]
    fn multiple_tabs_asks_on_window_with_more_than_one_tab() {
        let mode = CloseConfirmMode::MultipleTabs;
        let idle = [tab("a", None), tab("b", None)];
        assert_eq!(titles(&affected(mode, &idle, true)), vec!["a", "b"]);
        assert!(affected(mode, &idle[..1], true).is_empty());
        // Fechar uma aba ociosa segue direto mesmo com várias abertas.
        assert!(affected(mode, &idle[..1], false).is_empty());
        let mixed = [tab("a", None), tab("claude", Some(Activity::Agent))];
        assert_eq!(titles(&affected(mode, &mixed, true)), vec!["claude", "a"]);
    }

    #[test]
    fn agent_wins_over_command_in_split_tab() {
        assert_eq!(combine([None, None]), None);
        assert_eq!(
            combine([Some(Activity::Command), None]),
            Some(Activity::Command)
        );
        assert_eq!(
            combine([Some(Activity::Command), Some(Activity::Agent)]),
            Some(Activity::Agent)
        );
    }

    #[test]
    fn dialog_texts_follow_target() {
        let busy = vec![Affected {
            title: "claude".into(),
            activity: Some(Activity::Agent),
        }];
        let tab: PendingClose<u8, u8, u8> = PendingClose {
            target: Target::Tab(1),
            affected: busy.clone(),
        };
        assert_eq!(heading(&tab), "Fechar aba?");
        assert_eq!(body(&tab), "O que ainda roda aqui será encerrado.");
        let window: PendingClose<u8, u8, u8> = PendingClose {
            target: Target::Window(1),
            affected: vec![Affected {
                title: "a".into(),
                activity: None,
            }],
        };
        assert_eq!(heading(&window), "Fechar o Orbit?");
        assert_eq!(body(&window), "Todas as abas abertas serão fechadas.");
    }
}
