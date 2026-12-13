//! Barra de abas vertical (Configurações > Aparência > Abas).
//!
//! Uma coluna estreita entre a barra lateral e o painel principal, com as mesmas abas,
//! o mesmo rótulo (ponto de estado, título, painéis e fechar) e as mesmas ações da barra
//! superior: clique seleciona, botão do meio fecha, "+" abre uma aba nova.

use super::*;
use iced::widget::{column, row};

/// Largura da coluna de abas.
pub(super) const VERTICAL_TABS_WIDTH: f32 = 208.0;
/// Caracteres do título antes de cortar com reticências.
const TITLE_MAX_CHARS: usize = 26;

impl OrbitApp {
    pub(super) fn view_vertical_tabs(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;

        let new_tab = button(
            container(icons::icon(Icon::Plus, 13.0, tokens.text_muted))
                .center_x(Length::Fixed(24.0))
                .center_y(Length::Fixed(24.0)),
        )
        .width(Length::Fixed(24.0))
        .height(Length::Fixed(24.0))
        .padding(0)
        .style(theme::chrome_ghost_button)
        .on_press(Message::NewTab);

        let header = row![
            text("ABAS")
                .size(10)
                .font(tokens.font_semibold())
                .color(tokens.text_muted),
            horizontal_space(),
            new_tab,
        ]
        .align_y(Alignment::Center)
        .padding(Padding {
            top: 10.0,
            right: 8.0,
            bottom: 6.0,
            left: 12.0,
        });

        let mut list = column![].spacing(2).padding([0, 6]);
        if let Some(manager) = self.active_tabs() {
            let active_idx = manager.active_index();
            for (idx, tab) in manager.tabs().iter().enumerate() {
                list = list.push(self.view_vertical_tab(tab, active_idx == Some(idx)));
            }
        }

        container(
            column![
                header,
                scrollable(list)
                    .height(Length::Fill)
                    .style(theme::subtle_scrollbar),
            ]
            .height(Length::Fill),
        )
        .width(Length::Fixed(VERTICAL_TABS_WIDTH))
        .height(Length::Fill)
        .style(theme::sidebar_container)
        .into()
    }

    fn view_vertical_tab<'a>(
        &'a self,
        tab: &'a TerminalTab,
        is_active: bool,
    ) -> Element<'a, Message> {
        let tokens = self.active_tokens;
        let hovered = self.hovered_tab == Some(tab.id);
        let kind_icon = if tab.file_id().is_some() {
            Icon::File
        } else if self.tab_agent_status(tab).is_some() {
            Icon::Agent
        } else {
            Icon::Terminal
        };
        let icon_color = if is_active {
            tokens.text_secondary
        } else {
            tokens.text_muted
        };
        let label = row![icons::icon(kind_icon, 13.0, icon_color)]
            .spacing(8)
            .align_y(Alignment::Center)
            .push(self.tab_label(tab, is_active, hovered, TITLE_MAX_CHARS, true));

        let body = container(label)
            .width(Length::Fill)
            .height(Length::Fixed(theme::dim::TAB_HEIGHT))
            .padding(Padding {
                top: 0.0,
                right: 6.0,
                bottom: 0.0,
                left: 8.0,
            })
            .center_y(Length::Fixed(theme::dim::TAB_HEIGHT))
            .style(theme::topbar_tab(is_active, hovered));

        mouse_area(body)
            .on_press(Message::SelectTab(tab.id))
            .on_middle_press(Message::CloseTab(tab.id))
            .on_enter(Message::TabHover(Some(tab.id)))
            .on_exit(Message::TabHover(None))
            .interaction(iced::mouse::Interaction::Pointer)
            .into()
    }
}
