//! Primary rail: five fixed destinations, Settings at the bottom, and the secondary
//! destinations (Notes, Browser, Remote access) while they are active or pinned.

use super::*;
use iced::widget::column;
use orbit_core::RailItem;

impl OrbitApp {
    /// Whether the destination is on screen (or, for Remote, connected).
    fn rail_item_active(&self, item: RailItem) -> bool {
        match item {
            RailItem::Notes => {
                self.tool_tab_active(ToolTabKind::Notes)
                    || self.shown_activity() == ActivityItem::Notes
            }
            RailItem::Browser => self.tool_tab_active(ToolTabKind::Browser),
            RailItem::Remote => {
                self.remote_settings_shown()
                    || self.remote.status == crate::remote::ConnectionStatus::Connected
            }
        }
    }

    fn remote_settings_shown(&self) -> bool {
        self.settings_open && self.settings_section == SettingsSection::Remote
    }

    /// Secondary destinations currently in the rail, in a stable order.
    fn rail_extras(&self) -> Vec<RailItem> {
        RailItem::ALL
            .into_iter()
            .filter(|item| *item != RailItem::Notes || self.config.panels.notes)
            .filter(|item| self.config.pinned.contains(item) || self.rail_item_active(*item))
            .collect()
    }

    pub(super) fn toggle_rail_pin(&mut self, item: RailItem) {
        if self.config.pinned.contains(&item) {
            self.config.pinned.retain(|pinned| *pinned != item);
        } else {
            self.config.pinned.push(item);
        }
        self.persist_config();
    }

    fn rail_button<'a>(
        &self,
        icon: Icon,
        label: String,
        active: bool,
        message: Message,
        badge: Option<Color>,
        pin: Option<RailItem>,
    ) -> Element<'a, Message> {
        let tokens = self.active_tokens;
        let icon_color = if active {
            tokens.text_primary
        } else {
            tokens.text_muted
        };

        let btn = button(
            container(icons::icon(icon, 18.0, icon_color))
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill),
        )
        .width(Length::Fixed(36.0))
        .height(Length::Fixed(36.0))
        .padding(0)
        .style(theme::activity_bar_button(active))
        .on_press(message);

        let btn: Element<'a, Message> = if let Some(badge) = badge {
            let dot = container(Space::new(Length::Fixed(6.0), Length::Fixed(6.0)))
                .style(theme::status_dot(badge, 6.0))
                .padding(0);
            let ring = container(dot)
                .padding(2)
                .style(theme::status_dot(tokens.bg_chrome, 10.0));
            stack![
                btn,
                container(ring)
                    .width(Length::Fixed(36.0))
                    .height(Length::Fixed(36.0))
                    .align_x(alignment::Horizontal::Right)
                    .align_y(alignment::Vertical::Bottom)
                    .padding([2, 2]),
            ]
            .into()
        } else {
            btn.into()
        };

        // The accent bar on the left edge marks the open section, besides the background.
        let marker = container(Space::new(Length::Fixed(3.0), Length::Fixed(18.0)))
            .style(theme::rail_marker(active));
        let slot = stack![
            container(btn)
                .width(Length::Fixed(ACTIVITY_BAR_WIDTH))
                .center_x(Length::Fixed(ACTIVITY_BAR_WIDTH)),
            container(marker)
                .height(Length::Fixed(36.0))
                .center_y(Length::Fixed(36.0)),
        ];
        let slot: Element<'a, Message> = match pin {
            Some(item) => mouse_area(slot)
                .on_right_press(Message::ToggleRailPin(item))
                .into(),
            None => slot.into(),
        };

        let mut tip = Column::new().push(
            text(label)
                .size(11)
                .font(tokens.font_medium())
                .color(tokens.text_primary),
        );
        if let Some(item) = pin {
            let hint = if self.config.pinned.contains(&item) {
                tr("Clique direito para desafixar")
            } else {
                tr("Clique direito para fixar")
            };
            tip = tip.push(text(hint).size(10).color(tokens.text_muted));
        }

        tooltip(
            slot,
            container(tip).padding([4, 8]).style(theme::tooltip_box),
            tooltip::Position::Right,
        )
        .gap(6)
        .into()
    }

    pub(super) fn view_activity_bar(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let settings_active = self.settings_open;
        let shown = self.shown_activity();
        let is_active = |item: ActivityItem| !settings_active && shown == item;
        let primary = |icon: Icon, label: &str, item: ActivityItem, badge: Option<Color>| {
            self.rail_button(
                icon,
                label.to_string(),
                is_active(item),
                Message::ActivitySelect(item),
                badge,
                None,
            )
        };

        let mut top = column![
            primary(
                Icon::Flow,
                "Flow",
                ActivityItem::Orchestrator,
                self.flow_activity_badge(),
            ),
            primary(Icon::Terminal, "Terminal", ActivityItem::Sessions, None),
            primary(
                Icon::FolderTree,
                tr("Arquivos do projeto"),
                ActivityItem::Files,
                None,
            ),
            primary(Icon::GitBranch, "Git", ActivityItem::Git, None),
            primary(
                Icon::Orbit,
                crate::i18n::from_english("Activity"),
                ActivityItem::AgentMap,
                self.agent_map_badge(),
            ),
        ]
        .spacing(6)
        .align_x(Alignment::Center);

        let extras = self.rail_extras();
        if !extras.is_empty() {
            top = top.push(
                container(Space::new(Length::Fixed(20.0), Length::Fixed(1.0)))
                    .style(theme::status_dot(tokens.border_subtle, 0.0)),
            );
        }
        for item in extras {
            let (icon, label, active, message, badge) = match item {
                RailItem::Notes => (
                    Icon::FileText,
                    tr("Notas (Vault)"),
                    is_active(ActivityItem::Notes),
                    Message::ActivitySelect(ActivityItem::Notes),
                    None,
                ),
                RailItem::Browser => (
                    Icon::Globe,
                    tr("Navegador integrado"),
                    is_active(ActivityItem::Browser),
                    Message::ActivitySelect(ActivityItem::Browser),
                    None,
                ),
                RailItem::Remote => (
                    Icon::Smartphone,
                    tr("Acesso remoto"),
                    self.remote_settings_shown(),
                    Message::Remote(RemoteMsg::OpenSettings),
                    (self.remote.status == crate::remote::ConnectionStatus::Connected)
                        .then_some(tokens.success),
                ),
            };
            top = top.push(self.rail_button(
                icon,
                label.to_string(),
                active,
                message,
                badge,
                Some(item),
            ));
        }

        let settings_message = if settings_active {
            Message::CloseSettings
        } else {
            Message::OpenSettings
        };
        let settings = self.rail_button(
            Icon::Settings,
            tr("Configurações e Temas").to_string(),
            settings_active && !self.remote_settings_shown(),
            settings_message,
            None,
            None,
        );

        let bar = column![top, vertical_space(), settings]
            .width(Length::Fixed(ACTIVITY_BAR_WIDTH))
            .height(Length::Fill)
            .padding([4, 0])
            .align_x(Alignment::Center);

        container(bar)
            .width(Length::Fixed(ACTIVITY_BAR_WIDTH))
            .height(Length::Fill)
            .style(theme::activity_bar_container)
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_app() -> OrbitApp {
        let dir = std::env::temp_dir().join(format!("orbit-rail-{}", uuid::Uuid::new_v4()));
        let (mut app, _startup) = OrbitApp::with_storage(OrbitStorage::new(dir.join("config")));
        app.config.panels = orbit_core::PanelVisibility::default();
        app
    }

    #[test]
    fn secondary_items_are_only_shown_while_active() {
        let mut app = test_app();
        assert!(app.rail_extras().is_empty());
        let _ = app.execute_command(Command::ToggleBrowser);
        assert_eq!(app.rail_extras(), vec![RailItem::Browser]);
        let _ = app.execute_command(Command::ToggleNotes);
        assert!(app.rail_extras().contains(&RailItem::Notes));
        let _ = app.execute_command(Command::OpenRemoteAccess);
        assert!(app.rail_extras().contains(&RailItem::Remote));
    }

    #[test]
    fn pinning_keeps_an_item_in_the_rail_and_persists_it() {
        let mut app = test_app();
        let _ = app.execute_command(Command::ToggleRailPin(RailItem::Remote));
        let _ = app.update(Message::ToggleRailPin(RailItem::Notes));
        assert_eq!(app.rail_extras(), vec![RailItem::Notes, RailItem::Remote]);
        assert_eq!(app.storage.load_config().pinned.len(), 2);

        app.config.panels.notes = false;
        assert_eq!(app.rail_extras(), vec![RailItem::Remote]);
        let _ = app.update(Message::ToggleRailPin(RailItem::Remote));
        assert!(app.rail_extras().is_empty());
    }
}
