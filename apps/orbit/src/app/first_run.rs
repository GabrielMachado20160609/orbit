//! Primeiro uso guiado: aparece só na primeira abertura (sem `config.toml` e sem
//! `state.json`) e pode ser reaberto pela paleta. Mostra o shell e os agentes
//! detectados e oferece idioma, tema e os Padrões do Claude (Configurações > Agentes).

use super::*;
use iced::widget::{column, row};

/// Largura do cartão.
const CARD_WIDTH: f32 = 520.0;

impl OrbitApp {
    pub(super) fn open_first_run(&mut self) {
        self.first_run_open = true;
        self.sync_terminal_focus();
    }

    /// Fecha o guia e grava `config.toml`, para ele não voltar na próxima abertura.
    pub(super) fn close_first_run(&mut self) {
        self.first_run_open = false;
        self.persist_config();
        self.sync_terminal_focus();
    }

    pub(super) fn view_first_run(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let caption = |label: &'static str| {
            text(label)
                .size(10)
                .font(tokens.font_semibold())
                .color(tokens.text_muted)
        };
        let label = |value: String| {
            text(value)
                .size(12.5)
                .font(tokens.font_regular())
                .color(tokens.text_primary)
        };
        let muted = |value: &'static str| {
            text(value)
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_muted)
        };

        let header = column![
            text(tr("Bem-vindo ao Orbit"))
                .size(15)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
            muted(tr(
                "Ajuste o básico para começar. Tudo isso continua em Configurações."
            )),
        ]
        .spacing(4);

        let shell_program =
            orbit_pty::resolve_shell_program(self.config.normalized_default_shell()).0;
        let shell_name = Path::new(&shell_program)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or(shell_program);
        let shell_row = row![
            icons::icon(Icon::Terminal, 13.0, tokens.text_secondary),
            label(shell_name),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut agents_row = row![].spacing(14).align_y(Alignment::Center);
        let mut found = 0;
        for agent in self
            .detected_agents
            .iter()
            .filter(|a| a.resolved_path.is_some())
        {
            found += 1;
            agents_row = agents_row.push(
                row![
                    icons::icon(icons::agent_icon(agent.kind), 13.0, tokens.text_secondary),
                    label(agent.name.clone()),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        let agents: Element<'_, Message> = if found == 0 {
            muted(tr(
                "Nenhum agente encontrado no PATH. Instale um e use Reescanear agentes no PATH na paleta.",
            ))
            .into()
        } else {
            agents_row.into()
        };
        let detected = column![caption(tr("DETECTADO")), shell_row, agents,].spacing(8);

        let language_segment = |name: &'static str, value: orbit_core::UiLanguage| {
            button(ui_text(name, tokens).size(12))
                .padding([5, 12])
                .style(theme::settings_segment_button(
                    self.config.language == value,
                ))
                .on_press(Message::SetUiLanguage(value))
        };
        let language = container(
            row![
                language_segment(tr("Automático"), orbit_core::UiLanguage::System),
                language_segment(
                    orbit_core::Language::Portuguese.native_name(),
                    orbit_core::UiLanguage::Portuguese
                ),
                language_segment(
                    orbit_core::Language::English.native_name(),
                    orbit_core::UiLanguage::English
                ),
            ]
            .spacing(2),
        )
        .padding(2)
        .style(theme::settings_segment_track);

        let theme_now = if self.config.theme.is_system() {
            orbit_core::SYSTEM_THEME_ID
        } else {
            self.base_theme_id()
        };
        let theme_segment = |name: &'static str, id: &'static str| {
            button(ui_text(name, tokens).size(12))
                .padding([5, 12])
                .style(theme::settings_segment_button(theme_now == id))
                .on_press(Message::SelectTheme(id.to_string()))
        };
        let theme_control = container(
            row![
                theme_segment(tr("Sistema"), orbit_core::SYSTEM_THEME_ID),
                theme_segment(tr("Escuro"), DEFAULT_THEME_ID),
                theme_segment(tr("Claro"), orbit_core::LIGHT_THEME_ID),
            ]
            .spacing(2),
        )
        .padding(2)
        .style(theme::settings_segment_track);

        let preferences = column![
            row![
                label(tr("Idioma").to_string()).width(Length::Fixed(150.0)),
                language
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            row![
                label(tr("Tema").to_string()).width(Length::Fixed(150.0)),
                theme_control
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(8);

        let claude = agents_settings::view_claude_defaults(&self.config.claude_defaults, tokens)
            .map(Message::AgentsSettings);

        let actions = row![
            muted(tr("Reabra pela paleta: Primeiro uso.")),
            horizontal_space(),
            button(text(tr("Pular")).size(12).font(tokens.font_regular()))
                .padding([7, 12])
                .style(theme::secondary_button)
                .on_press(Message::FirstRunClose),
            button(text(tr("Começar")).size(12).font(tokens.font_medium()))
                .padding([7, 14])
                .style(theme::primary_button)
                .on_press(Message::FirstRunClose),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        container(
            column![
                header,
                horizontal_rule(1).style(theme::subtle_rule),
                detected,
                horizontal_rule(1).style(theme::subtle_rule),
                preferences,
                muted(tr(
                    "Notas, Docker e Azure DevOps começam escondidos. Ligue cada um em Configurações > Aparência > Painéis."
                )),
                horizontal_rule(1).style(theme::subtle_rule),
                claude,
                horizontal_rule(1).style(theme::subtle_rule),
                actions,
            ]
            .spacing(14),
        )
        .padding(18)
        .width(Length::Fixed(CARD_WIDTH))
        .style(theme::palette_card)
        .into()
    }
}

pub(super) fn listen_first_run_events(
    event: Event,
    _status: event::Status,
    window: window::Id,
) -> Option<Message> {
    if let Some(msg) = window_event_message(&event, window) {
        return Some(msg);
    }
    match event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(Named::Escape),
            ..
        }) => Some(Message::FirstRunClose),
        _ => None,
    }
}
