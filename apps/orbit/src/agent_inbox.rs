//! Inbox de atencao dos agentes: lista discreta, aberta pela barra de status, com as sessoes
//! de agente de todos os workspaces. As que aguardam entrada vem primeiro (a mais antiga no
//! topo); um clique leva para a aba.

use chrono::{DateTime, Utc};
use iced::widget::text::Wrapping;
use iced::widget::{button, column, container, horizontal_rule, row, scrollable, text, Column};
use iced::{Alignment, Color, Element, Length};
use orbit_core::{AgentStatus, CredentialPromptKind, SessionId};

use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxEntry {
    pub session_id: SessionId,
    pub title: String,
    /// Nome do workspace quando nao e o ativo.
    pub workspace: Option<String>,
    pub status: AgentStatus,
    pub waiting_since: Option<DateTime<Utc>>,
    /// Pedido de senha/confirmacao parado no terminal da sessao.
    pub prompt: Option<CredentialPromptKind>,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Jump(SessionId),
    Close,
    Noop,
}

/// Aguardando primeiro (a espera mais longa no topo), depois rodando, ociosos e encerrados.
pub fn sort_entries(entries: &mut [InboxEntry]) {
    fn rank(status: AgentStatus) -> u8 {
        match status {
            AgentStatus::WaitingInput => 0,
            AgentStatus::Running => 1,
            AgentStatus::Idle => 2,
            AgentStatus::Exited => 3,
        }
    }
    entries.sort_by(|a, b| {
        rank(a.status)
            .cmp(&rank(b.status))
            .then_with(|| match (a.waiting_since, b.waiting_since) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
    });
}

pub fn waiting_count(entries: &[InboxEntry]) -> usize {
    entries
        .iter()
        .filter(|e| e.status == AgentStatus::WaitingInput)
        .count()
}

/// Rotulo de estado da linha: "aguardando há 3 min", "rodando", "aguardando você · senha"...
pub fn status_label(entry: &InboxEntry, now: DateTime<Utc>) -> String {
    if let Some(kind) = entry.prompt {
        let secs = entry
            .waiting_since
            .map(|since| now.signed_duration_since(since).num_seconds().max(0))
            .unwrap_or(0);
        let waited = match secs {
            0..=59 => String::new(),
            60..=3_599 => trf(" há {n} min", &[("n", &(secs / 60))]),
            _ => trf(" há {n} h", &[("n", &(secs / 3_600))]),
        };
        return trf(
            "aguardando você{waited} · {kind}",
            &[("waited", &waited), ("kind", &tr(kind.label()))],
        );
    }
    match (entry.status, entry.waiting_since) {
        (AgentStatus::WaitingInput, Some(since)) => {
            let secs = now.signed_duration_since(since).num_seconds().max(0);
            match secs {
                0..=59 => tr("aguardando agora").to_string(),
                60..=3_599 => trf("aguardando há {n} min", &[("n", &(secs / 60))]),
                _ => trf("aguardando há {n} h", &[("n", &(secs / 3_600))]),
            }
        }
        (status, _) => tr(status.label()).to_lowercase(),
    }
}

fn status_color(status: AgentStatus, tokens: ThemeTokens) -> Color {
    match status {
        AgentStatus::WaitingInput => tokens.warning,
        AgentStatus::Running => tokens.accent,
        AgentStatus::Idle | AgentStatus::Exited => tokens.text_muted,
    }
}

pub fn view<'a>(
    entries: Vec<InboxEntry>,
    active: Option<SessionId>,
    now: DateTime<Utc>,
    tokens: ThemeTokens,
) -> Element<'a, Msg> {
    let waiting = waiting_count(&entries);
    let subtitle = match waiting {
        0 => tr("Nenhum agente aguardando").to_string(),
        1 => tr("1 aguardando entrada").to_string(),
        n => trf("{count} aguardando entrada", &[("count", &n)]),
    };
    let header = row![
        icons::icon(Icon::Agent, 14.0, tokens.text_secondary),
        text(tr("Agentes"))
            .size(13)
            .font(tokens.font_semibold())
            .color(tokens.text_primary),
        text(subtitle)
            .size(11.5)
            .font(tokens.font_regular())
            .color(tokens.text_muted),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let mut list = Column::new().spacing(2);
    if entries.is_empty() {
        list = list.push(
            container(
                text(tr("Nenhuma sessão de agente aberta"))
                    .size(12)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
            )
            .padding([8, 8]),
        );
    }
    for entry in &entries {
        let color = status_color(entry.status, tokens);
        let mut title = row![text(entry.title.clone())
            .size(12.5)
            .font(if entry.status == AgentStatus::WaitingInput {
                tokens.font_medium()
            } else {
                tokens.font_regular()
            })
            .color(tokens.text_primary)
            .wrapping(Wrapping::None)]
        .spacing(6)
        .align_y(Alignment::Center);
        if let Some(ws) = &entry.workspace {
            title = title.push(
                text(ws.clone())
                    .size(11.5)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted)
                    .wrapping(Wrapping::None),
            );
        }
        let line = row![
            dot(color),
            column![
                title,
                text(status_label(entry, now))
                    .size(11)
                    .font(tokens.font_regular())
                    .color(if entry.status == AgentStatus::WaitingInput {
                        tokens.warning
                    } else {
                        tokens.text_muted
                    }),
            ]
            .spacing(1),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        list = list.push(
            button(line)
                .width(Length::Fill)
                .padding([5, 8])
                .style(theme::palette_row_button(active == Some(entry.session_id)))
                .on_press(Msg::Jump(entry.session_id)),
        );
    }

    container(
        column![
            header,
            horizontal_rule(1).style(theme::hairline_rule),
            scrollable(list)
                .style(theme::subtle_scrollbar)
                .height(Length::Shrink),
        ]
        .spacing(8),
    )
    .padding(12)
    .width(Length::Fixed(340.0))
    .max_height(420.0)
    .style(theme::palette_card)
    .into()
}

fn dot<'a>(color: Color) -> Element<'a, Msg> {
    container(iced::widget::Space::new(
        Length::Fixed(7.0),
        Length::Fixed(7.0),
    ))
    .style(theme::status_dot(color, 7.0))
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use uuid::Uuid;

    fn entry(status: AgentStatus, since: Option<i64>) -> InboxEntry {
        let t0 = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        InboxEntry {
            session_id: Uuid::new_v4(),
            title: format!("{status:?}"),
            workspace: None,
            status,
            waiting_since: since.map(|s| t0 + Duration::seconds(s)),
            prompt: None,
        }
    }

    #[test]
    fn waiting_agents_come_first_oldest_on_top() {
        let mut list = vec![
            entry(AgentStatus::Running, None),
            entry(AgentStatus::WaitingInput, Some(50)),
            entry(AgentStatus::Exited, None),
            entry(AgentStatus::WaitingInput, Some(10)),
            entry(AgentStatus::Idle, None),
        ];
        sort_entries(&mut list);
        let order: Vec<_> = list.iter().map(|e| (e.status, e.waiting_since)).collect();
        assert_eq!(order[0].0, AgentStatus::WaitingInput);
        assert!(order[0].1 < order[1].1);
        assert_eq!(order[2].0, AgentStatus::Running);
        assert_eq!(order[3].0, AgentStatus::Idle);
        assert_eq!(order[4].0, AgentStatus::Exited);
        assert_eq!(waiting_count(&list), 2);
    }

    #[test]
    fn labels_say_how_long_an_agent_waits() {
        let e = entry(AgentStatus::WaitingInput, Some(0));
        let since = e.waiting_since.unwrap();
        assert_eq!(
            status_label(&e, since + Duration::seconds(20)),
            "aguardando agora"
        );
        assert_eq!(
            status_label(&e, since + Duration::seconds(185)),
            "aguardando há 3 min"
        );
        assert_eq!(
            status_label(&e, since + Duration::seconds(7_300)),
            "aguardando há 2 h"
        );
        assert_eq!(
            status_label(&entry(AgentStatus::Running, None), since),
            "rodando"
        );
    }

    #[test]
    fn credential_prompts_say_what_is_asked() {
        let mut e = entry(AgentStatus::WaitingInput, Some(0));
        e.prompt = Some(CredentialPromptKind::Password);
        let since = e.waiting_since.unwrap();
        assert_eq!(
            status_label(&e, since + Duration::seconds(5)),
            "aguardando você · senha"
        );
        e.prompt = Some(CredentialPromptKind::Confirmation);
        assert_eq!(
            status_label(&e, since + Duration::seconds(130)),
            "aguardando você há 2 min · confirmação"
        );
        assert_eq!(waiting_count(&[e]), 1);
    }

    #[test]
    fn inbox_labels_have_english() {
        use orbit_core::{AgentStatus, CredentialPromptKind};
        for kind in [
            CredentialPromptKind::Password,
            CredentialPromptKind::Passphrase,
            CredentialPromptKind::Confirmation,
        ] {
            assert!(crate::i18n::has_english(kind.label()), "{:?}", kind.label());
        }
        // "login" is the same word in English.
        assert_eq!(
            crate::i18n::tr(CredentialPromptKind::Login.label()),
            "login"
        );
        for status in [
            AgentStatus::Running,
            AgentStatus::Idle,
            AgentStatus::WaitingInput,
            AgentStatus::Exited,
        ] {
            assert!(
                crate::i18n::has_english(status.label()),
                "{:?}",
                status.label()
            );
            assert!(
                crate::i18n::has_english(status.description()),
                "{:?}",
                status.description()
            );
        }
    }
}
