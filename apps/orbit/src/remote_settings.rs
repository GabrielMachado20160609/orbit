//! Views for Orbit Remote: the "Remoto" section in Settings and the compact
//! status-bar indicator. State and logic live in [`crate::remote`].

use iced::mouse;
use iced::widget::canvas::{self, Canvas, Path};
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, row, text, text_input, toggler,
    Space,
};
use iced::{Alignment, Color, Element, Font, Length, Point, Rectangle, Renderer, Size, Theme};
use orbit_remote_client::PairedDevice;

use crate::i18n::{tr, trf};
use crate::icons::{self, Icon};

/// Widget id of the inline rename field, focused when renaming starts.
pub const RENAME_INPUT_ID: &str = "orbit-settings-remote-rename";
use crate::remote::{ConnectionStatus, PairingUi, QrMatrix, RemoteMsg, RemoteState};
use crate::theme::{self, ThemeTokens};

/// Rendered QR size (logical px). Module size is snapped to whole pixels.
const QR_SIZE: f32 = 220.0;
/// Quiet zone in modules (QR spec minimum is 4).
const QR_QUIET_MODULES: usize = 4;

fn status_color(status: &ConnectionStatus, tokens: ThemeTokens) -> Color {
    match status {
        ConnectionStatus::Off => tokens.text_muted,
        ConnectionStatus::Connecting { .. } => tokens.text_secondary,
        ConnectionStatus::Connected => tokens.success,
        ConnectionStatus::Reconnecting { .. } => tokens.text_secondary,
        ConnectionStatus::Error { .. } => tokens.warning,
    }
}

fn dot<'a>(color: Color, size: f32) -> Element<'a, RemoteMsg> {
    container(Space::new(Length::Fixed(size), Length::Fixed(size)))
        .style(theme::status_dot(color, size))
        .into()
}

fn label<'a>(content: impl text::IntoFragment<'a>, tokens: ThemeTokens) -> text::Text<'a> {
    text(content).font(tokens.font_regular())
}

/// Compact status-bar item; `None` when Orbit Remote is off (no relay URL).
pub fn status_indicator<'a>(
    state: &'a RemoteState,
    tokens: ThemeTokens,
) -> Option<Element<'a, RemoteMsg>> {
    if !state.is_enabled() {
        return None;
    }
    let dot_color = match state.status {
        ConnectionStatus::Error { .. } => tokens.warning,
        ConnectionStatus::Connected => tokens.success,
        _ => tokens.text_muted,
    };
    let remote_label = if state.status == ConnectionStatus::Connected {
        trf("Remoto ({count})", &[("count", &state.connected_count())])
    } else {
        tr("Remoto").to_string()
    };
    let content = row![
        dot(dot_color, 6.0),
        text(remote_label)
            .size(11.5)
            .font(tokens.font_regular())
            .color(tokens.text_muted),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    Some(
        button(content)
            .padding([2, 4])
            .style(theme::status_bar_button)
            .on_press(RemoteMsg::OpenSettings)
            .into(),
    )
}

/// The "Remoto" card shown inside the Settings modal.
pub fn view_section<'a>(state: &'a RemoteState, tokens: ThemeTokens) -> Element<'a, RemoteMsg> {
    let color = status_color(&state.status, tokens);
    let header = row![
        text(tr("ACESSO REMOTO"))
            .size(10)
            .font(tokens.font_semibold())
            .color(tokens.text_muted),
        container(
            row![
                dot(color, 6.0),
                text(format!(
                    "{}{}",
                    tr(state.status.label()),
                    if state.status == ConnectionStatus::Connected {
                        trf(
                            " · {count} dispositivo(s)",
                            &[("count", &state.connected_count())],
                        )
                    } else {
                        String::new()
                    }
                ))
                .size(10)
                .font(tokens.font_medium()),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        )
        .padding([2, 7])
        .style(theme::status_badge(color)),
        horizontal_space(),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let url_input = text_input(
        tr("https://relay.seu-dominio.com (vazio = desligado)"),
        &state.url_input,
    )
    .id(text_input::Id::new("orbit-settings-remote-url"))
    .on_input(RemoteMsg::UrlInputChanged)
    .on_submit(RemoteMsg::ApplyUrl)
    .font(tokens.font_regular())
    .padding([7, 10])
    .size(13)
    .style(theme::command_input_style);
    let url_row = row![
        url_input,
        button(label(tr("Aplicar"), tokens).size(12))
            .padding([7, 12])
            .style(theme::secondary_button)
            .on_press(RemoteMsg::ApplyUrl),
        button(
            label(
                if state.is_enabled() {
                    tr("Desligar")
                } else {
                    tr("Limpar")
                },
                tokens
            )
            .size(12)
        )
        .padding([7, 10])
        .style(theme::secondary_button)
        .on_press(RemoteMsg::ClearUrl),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let intro: Element<'a, RemoteMsg> = if state.is_enabled() {
        label(
            tr(
                "Acesse este Orbit pelo celular. O desktop conecta por saída ao relay, \
             que só repassa mensagens cifradas ponta a ponta. Deixe vazio para desligar.",
            ),
            tokens,
        )
        .size(11)
        .color(tokens.text_muted)
        .into()
    } else {
        container(
            column![
                icons::icon(Icon::Globe, 24.0, tokens.text_muted),
                label(
                    tr("Acesso remoto desligado. Informe a URL do relay para parear o celular."),
                    tokens,
                )
                .size(12)
                .color(tokens.text_muted),
            ]
            .spacing(8)
            .align_x(Alignment::Center),
        )
        .padding([10, 0])
        .width(Length::Fill)
        .center_x(Length::Fill)
        .into()
    };

    let mut col = column![header, intro, url_row,].spacing(8);

    if let Some(err) = &state.url_error {
        col = col.push(label(err.as_str(), tokens).size(11).color(tokens.warning));
    }
    if let ConnectionStatus::Error { message } = &state.status {
        col = col.push(
            label(
                trf(
                    "{message}. Nova tentativa automática.",
                    &[("message", message)],
                ),
                tokens,
            )
            .size(11)
            .color(tokens.warning),
        );
    }
    if let Some(err) = &state.save_error {
        col = col.push(label(err.as_str(), tokens).size(11).color(tokens.warning));
    }

    if state.is_enabled() {
        col = col
            .push(horizontal_rule(1).style(theme::subtle_rule))
            .push(view_push_toggle(state, tokens))
            .push(horizontal_rule(1).style(theme::subtle_rule))
            .push(view_pairing(state, tokens))
            .push(horizontal_rule(1).style(theme::subtle_rule))
            .push(view_devices(state, tokens));
    }

    container(col)
        .padding(12)
        .width(Length::Fill)
        .style(theme::settings_section_card)
        .into()
}

/// Discreet "Notificações push" switch: label + hint on the left, toggler on the right.
fn view_push_toggle<'a>(state: &'a RemoteState, tokens: ThemeTokens) -> Element<'a, RemoteMsg> {
    row![
        column![
            text(tr("Notificações push"))
                .size(13)
                .font(tokens.font_medium())
                .color(tokens.text_primary),
            label(
                tr(
                    "Avisa o celular quando um agente espera por você ou termina, \
                 mesmo com o app fechado. Não envia conteúdo do terminal."
                ),
                tokens,
            )
            .size(11)
            .color(tokens.text_muted),
        ]
        .spacing(2)
        .width(Length::Fill),
        toggler(state.push_enabled())
            .size(18)
            .on_toggle(RemoteMsg::SetPushNotifications),
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .into()
}

fn view_pairing<'a>(state: &'a RemoteState, tokens: ThemeTokens) -> Element<'a, RemoteMsg> {
    let pair_button = |caption: &'static str| {
        let enabled = state.can_pair();
        button(
            row![
                icons::icon(
                    Icon::Plus,
                    12.0,
                    if enabled {
                        tokens.on_accent
                    } else {
                        tokens.text_muted
                    }
                ),
                text(caption).size(12).font(tokens.font_medium()),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([7, 12])
        .style(theme::primary_button)
        .on_press_maybe(enabled.then_some(RemoteMsg::RequestPairing))
    };

    match &state.pairing {
        PairingUi::Showing { offer, qr } => {
            let secs = state.pairing_seconds_left().unwrap_or(0);
            let info = column![
                text(tr("Escaneie com a câmera do celular"))
                    .size(13)
                    .font(tokens.font_medium())
                    .color(tokens.text_primary),
                label(
                    tr(
                        "O QR contém um segredo de uso único que nunca passa pelo relay. \
                     Não compartilhe esta imagem."
                    ),
                    tokens,
                )
                .size(11)
                .color(tokens.text_muted),
                text(offer.code.as_str())
                    .size(22)
                    .font(Font::MONOSPACE)
                    .color(tokens.text_primary),
                label(
                    trf(
                        "Expira em {time}",
                        &[("time", &format!("{}:{:02}", secs / 60, secs % 60))]
                    ),
                    tokens
                )
                .size(11)
                .color(if secs <= 30 {
                    tokens.warning
                } else {
                    tokens.text_secondary
                }),
                label(
                    trf(
                        "Até {time}",
                        &[(
                            "time",
                            &offer
                                .expires_at
                                .with_timezone(&chrono::Local)
                                .format("%H:%M:%S"),
                        )],
                    ),
                    tokens,
                )
                .size(10)
                .color(tokens.text_muted),
                button(label(tr("Copiar link"), tokens).size(12))
                    .padding([6, 12])
                    .style(theme::secondary_button)
                    .on_press(RemoteMsg::CopyPairingLink),
                button(label(tr("Cancelar"), tokens).size(12))
                    .padding([6, 12])
                    .style(theme::secondary_button)
                    .on_press(RemoteMsg::CancelPairing),
            ]
            .spacing(8)
            .width(Length::Fill);
            row![qr_view(qr), info]
                .spacing(16)
                .align_y(Alignment::Center)
                .into()
        }
        PairingUi::Requesting => row![
            pair_button(tr("Parear dispositivo")),
            label(tr("Gerando código…"), tokens)
                .size(11)
                .color(tokens.text_muted),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .into(),
        other => {
            let mut r = row![pair_button(if matches!(other, PairingUi::Idle) {
                tr("Parear dispositivo")
            } else {
                tr("Parear outro dispositivo")
            })]
            .spacing(10)
            .align_y(Alignment::Center);
            let note = match other {
                PairingUi::Done { device_name } => Some((
                    trf("{device_name} pareado.", &[("device_name", device_name)]),
                    tokens.success,
                )),
                PairingUi::Failed(err) => Some((err.clone(), tokens.warning)),
                _ if !state.can_pair() => Some((
                    tr("Disponível quando conectado ao relay.").to_string(),
                    tokens.text_muted,
                )),
                _ => None,
            };
            if let Some((msg, color)) = note {
                r = r.push(label(msg, tokens).size(11).color(color));
            }
            r.into()
        }
    }
}

fn view_devices<'a>(state: &'a RemoteState, tokens: ThemeTokens) -> Element<'a, RemoteMsg> {
    let mut col = column![text(tr("DISPOSITIVOS PAREADOS"))
        .size(10)
        .font(tokens.font_semibold())
        .color(tokens.text_muted)]
    .spacing(6);
    if state.devices().is_empty() {
        return col
            .push(
                label(tr("Nenhum dispositivo pareado."), tokens)
                    .size(11)
                    .color(tokens.text_muted),
            )
            .into();
    }
    for device in state.devices() {
        col = col.push(device_row(state, device, tokens));
    }
    col.push(
        label(
            tr("Para conferir a conexão, o número de segurança deve ser igual ao do celular em Ajustes > Computadores."),
            tokens,
        )
        .size(10)
        .color(tokens.text_muted),
    )
    .into()
}

fn device_row<'a>(
    state: &'a RemoteState,
    device: &'a PairedDevice,
    tokens: ThemeTokens,
) -> Element<'a, RemoteMsg> {
    let online = state.connected.contains(&device.device_id);
    let paired = device
        .paired_at
        .with_timezone(&chrono::Local)
        .format("%d/%m/%Y %H:%M");
    let short_id = device.device_id.chars().take(8).collect::<String>();
    let subtitle = if online {
        trf(
            "{short_id} · Conectado · pareado em {paired}",
            &[("short_id", &short_id), ("paired", &paired)],
        )
    } else {
        trf(
            "{short_id} · Pareado em {paired}",
            &[("short_id", &short_id), ("paired", &paired)],
        )
    };
    row![
        dot(
            if online {
                tokens.success
            } else {
                tokens.text_muted
            },
            6.0
        ),
        {
            let mut info = column![
                device_name(state, device, tokens),
                label(subtitle, tokens).size(10).color(tokens.text_muted),
            ]
            .spacing(1)
            .width(Length::Fill);
            if let Some(number) = state.safety_number(device) {
                info = info.push(
                    row![
                        label(tr("Número de segurança"), tokens)
                            .size(10)
                            .color(tokens.text_muted),
                        text(number)
                            .size(10)
                            .font(Font::MONOSPACE)
                            .color(tokens.text_secondary),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                );
            }
            info
        },
        button(
            row![
                icons::icon(Icon::Edit, 11.0, tokens.text_secondary),
                label(tr("Renomear"), tokens)
                    .size(11)
                    .color(tokens.text_secondary),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        )
        .padding([4, 8])
        .style(theme::chrome_ghost_button)
        .on_press_maybe(
            state
                .renaming
                .is_none()
                .then(|| RemoteMsg::RenameStart(device.device_id.clone()))
        ),
        button(
            row![
                icons::icon(Icon::Trash, 11.0, tokens.danger),
                label(tr("Revogar"), tokens).size(11).color(tokens.danger),
            ]
            .spacing(5)
            .align_y(Alignment::Center),
        )
        .padding([4, 8])
        .style(theme::danger_ghost_button)
        .on_press(RemoteMsg::Revoke(device.device_id.clone())),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into()
}

/// Device name, or the inline rename field while this device is being renamed.
fn device_name<'a>(
    state: &'a RemoteState,
    device: &'a PairedDevice,
    tokens: ThemeTokens,
) -> Element<'a, RemoteMsg> {
    match &state.renaming {
        Some((id, typed)) if id == &device.device_id => row![
            text_input(tr("Nome do dispositivo"), typed)
                .id(text_input::Id::new(RENAME_INPUT_ID))
                .on_input(RemoteMsg::RenameInput)
                .on_submit(RemoteMsg::RenameSave)
                .font(tokens.font_regular())
                .padding([4, 8])
                .size(12)
                .width(Length::Fixed(200.0))
                .style(theme::command_input_style),
            button(label(tr("Salvar"), tokens).size(11))
                .padding([4, 10])
                .style(theme::secondary_button)
                .on_press_maybe((!typed.trim().is_empty()).then_some(RemoteMsg::RenameSave)),
            button(
                label(tr("Cancelar"), tokens)
                    .size(11)
                    .color(tokens.text_secondary)
            )
            .padding([4, 8])
            .style(theme::chrome_ghost_button)
            .on_press(RemoteMsg::RenameCancel),
        ]
        .spacing(6)
        .align_y(Alignment::Center)
        .into(),
        _ => text(device.name.as_str())
            .size(12)
            .font(tokens.font_medium())
            .color(tokens.text_primary)
            .into(),
    }
}

fn qr_view(qr: &QrMatrix) -> Element<'_, RemoteMsg> {
    Canvas::new(QrCanvas { qr })
        .width(Length::Fixed(QR_SIZE))
        .height(Length::Fixed(QR_SIZE))
        .into()
}

/// Pixel geometry for drawing a QR code: whole-pixel module size, centered,
/// with the quiet zone included (so it scans on any theme).
pub fn qr_layout(width_modules: usize, side_px: f32) -> (f32, f32) {
    let total = (width_modules + 2 * QR_QUIET_MODULES) as f32;
    let module = (side_px / total).floor().max(1.0);
    let offset = ((side_px - module * total) / 2.0).floor() + module * QR_QUIET_MODULES as f32;
    (module, offset)
}

struct QrCanvas<'a> {
    qr: &'a QrMatrix,
}

impl<Message> canvas::Program<Message> for QrCanvas<'_> {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let side = bounds.width.min(bounds.height).floor();
        frame.fill_rectangle(Point::ORIGIN, Size::new(side, side), Color::WHITE);
        let (module, offset) = qr_layout(self.qr.width, side);
        let modules = Path::new(|b| {
            for y in 0..self.qr.width {
                let mut x = 0;
                while x < self.qr.width {
                    if !self.qr.is_dark(x, y) {
                        x += 1;
                        continue;
                    }
                    let start = x;
                    while x < self.qr.width && self.qr.is_dark(x, y) {
                        x += 1;
                    }
                    b.rectangle(
                        Point::new(offset + start as f32 * module, offset + y as f32 * module),
                        Size::new((x - start) as f32 * module, module),
                    );
                }
            }
        });
        frame.fill(&modules, Color::BLACK);
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_connection_status_label_has_english_text() {
        for status in [
            ConnectionStatus::Off,
            ConnectionStatus::Connecting { attempt: 1 },
            ConnectionStatus::Connected,
            ConnectionStatus::Reconnecting { attempt: 1 },
            ConnectionStatus::Error {
                message: String::new(),
            },
        ] {
            assert!(
                crate::i18n::has_english(status.label()),
                "{}",
                status.label()
            );
        }
    }

    #[test]
    fn qr_layout_snaps_modules_to_whole_pixels_with_quiet_zone() {
        let (module, offset) = qr_layout(45, QR_SIZE);
        assert_eq!(module, (QR_SIZE / 53.0).floor());
        assert_eq!(module.fract(), 0.0);
        assert_eq!(offset.fract(), 0.0);
        assert!(offset >= module * QR_QUIET_MODULES as f32);
        assert!(offset + 45.0 * module <= QR_SIZE - module * QR_QUIET_MODULES as f32);
        assert_eq!(qr_layout(500, 10.0).0, 1.0);
    }
}
