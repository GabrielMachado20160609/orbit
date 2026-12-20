//! "Servidores" card in Settings > Remoto (Orbit Server client). State and
//! logic live in [`crate::servers`].

use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, row, text, text_input, Space,
};
use iced::{Alignment, Color, Element, Length};

use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};
use crate::remote::ConnectionStatus;
use crate::servers::{relay_host, ServerRuntime, ServersMsg, ServersState};
use crate::theme::{self, ThemeTokens};

/// Widget id of the pairing-link field.
pub const PAIR_INPUT_ID: &str = "orbit-settings-servers-pair";

/// Status dot color shared by the card and the sidebar.
pub fn server_status_color(runtime: Option<&ServerRuntime>, tokens: ThemeTokens) -> Color {
    match runtime.map(|r| &r.status) {
        Some(ConnectionStatus::Connected) => tokens.success,
        Some(ConnectionStatus::Error { .. }) => tokens.warning,
        _ => tokens.text_muted,
    }
}

/// Short status text for a server.
pub fn server_status_label(runtime: Option<&ServerRuntime>) -> String {
    match runtime {
        Some(rt) if rt.revoked.is_some() => tr("Acesso revogado").to_string(),
        Some(rt) => match &rt.status {
            ConnectionStatus::Connected => {
                let projects = rt.workspaces.len();
                trf("Conectado · {count} projeto(s)", &[("count", &projects)])
            }
            ConnectionStatus::Error { message } => message.clone(),
            status => tr(status.label()).to_string(),
        },
        None => tr("Desligado").to_string(),
    }
}

fn dot<'a, M: 'a>(color: Color, size: f32) -> Element<'a, M> {
    container(Space::new(Length::Fixed(size), Length::Fixed(size)))
        .style(theme::status_dot(color, size))
        .into()
}

pub fn view_section<'a>(state: &'a ServersState, tokens: ThemeTokens) -> Element<'a, ServersMsg> {
    let header = row![
        text(tr("Servidores"))
            .size(12)
            .font(tokens.font_medium())
            .color(tokens.text_muted),
        horizontal_space(),
        text(trf(
            "{connected} de {total} conectado(s)",
            &[
                ("connected", &state.connected_count()),
                ("total", &state.servers().len()),
            ],
        ))
        .size(11)
        .font(tokens.font_regular())
        .color(tokens.text_muted),
    ]
    .align_y(Alignment::Center);

    let intro = text(tr(
        "Use projetos de um Orbit Server (sempre ligado) ao lado dos locais. \
         No servidor, rode `orbit-server pair` e cole o link aqui.",
    ))
    .size(11)
    .font(tokens.font_regular())
    .color(tokens.text_muted);

    let mut list = column![].spacing(2);
    for server in state.servers() {
        let runtime = state.runtime(&server.id);
        let line = row![
            icons::icon(Icon::Cloud, 14.0, tokens.text_secondary),
            column![
                text(server.name.as_str())
                    .size(13)
                    .font(tokens.font_medium())
                    .color(tokens.text_primary),
                row![
                    dot(server_status_color(runtime, tokens), 6.0),
                    text(format!(
                        "{} · {}",
                        server_status_label(runtime),
                        relay_host(&server.relay_url)
                    ))
                    .size(11)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            ]
            .spacing(2)
            .width(Length::Fill),
            button(text(tr("Remover")).size(12).font(tokens.font_regular()))
                .padding([5, 10])
                .style(theme::danger_ghost_button)
                .on_press(ServersMsg::Remove(server.id.clone())),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        list = list.push(container(line).padding([8, 0]));
    }

    let pair_input = text_input(tr("Link de pareamento do servidor"), &state.pair_input)
        .id(text_input::Id::new(PAIR_INPUT_ID))
        .on_input(ServersMsg::PairInputChanged)
        .on_submit(ServersMsg::Pair)
        .font(tokens.font_regular())
        .padding([7, 10])
        .size(13)
        .style(theme::command_input_style);
    let add_button = button(
        text(if state.pairing {
            tr("Pareando…")
        } else {
            tr("Adicionar")
        })
        .size(12)
        .font(tokens.font_regular()),
    )
    .padding([7, 12])
    .style(theme::secondary_button);
    let add_button = if state.pairing || state.pair_input.trim().is_empty() {
        add_button
    } else {
        add_button.on_press(ServersMsg::Pair)
    };

    let mut col = column![header, intro].spacing(8);
    if !state.servers().is_empty() {
        col = col
            .push(list)
            .push(horizontal_rule(1).style(theme::subtle_rule));
    }
    col = col.push(
        row![pair_input, add_button]
            .spacing(6)
            .align_y(Alignment::Center),
    );
    if let Some(err) = &state.error {
        col = col.push(
            text(err.as_str())
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.warning),
        );
    }
    if let Some(notice) = &state.notice {
        col = col.push(
            text(notice.as_str())
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
        );
    }
    col.into()
}
