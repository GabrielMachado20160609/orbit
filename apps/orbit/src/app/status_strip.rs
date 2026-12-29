//! The calm status strip: four pills (Project, Agents, AI, System), each opening a popover
//! anchored right above it. Safety indicators (dictation, broadcast, focus mode) never hide
//! inside a popover: they stay in the strip while active.

use super::*;
use iced::widget::{column, row};

const TEXT: f32 = theme::type_scale::META;
const EDGE: f32 = 12.0;
const GAP: f32 = 6.0;
// Fixed widths for the right-hand pills, so each popover can be anchored without measuring.
const AGENTS_WIDTH: f32 = 112.0;
const AI_WIDTH: f32 = 160.0;
const SYSTEM_WIDTH: f32 = 80.0;
const POPOVER_WIDTH: f32 = 280.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusPill {
    Project,
    Agents,
    Ai,
    System,
}

impl StatusPill {
    /// Distance from the window edge to the pill: left edge for Project, right edge otherwise.
    fn inset(self) -> f32 {
        match self {
            StatusPill::Project | StatusPill::System => EDGE,
            StatusPill::Ai => EDGE + SYSTEM_WIDTH + GAP,
            StatusPill::Agents => EDGE + SYSTEM_WIDTH + GAP + AI_WIDTH + GAP,
        }
    }
}

impl OrbitApp {
    fn strip_text(&self, label: String, color: Color) -> Element<'_, Message> {
        text(label)
            .size(TEXT)
            .font(self.active_tokens.font_regular())
            .color(color)
            .wrapping(Wrapping::None)
            .into()
    }

    /// One pill of the strip. `dot` marks it when something inside needs attention.
    fn status_pill<'a>(
        &'a self,
        pill: StatusPill,
        icon: Option<Element<'a, Message>>,
        dot: Option<Element<'a, Message>>,
        label: String,
        width: Length,
    ) -> Element<'a, Message> {
        let tokens = self.active_tokens;
        let open = self.status_popover == Some(pill);
        let mut content = row![].spacing(6).align_y(Alignment::Center);
        if let Some(dot) = dot {
            content = content.push(dot);
        }
        if let Some(icon) = icon {
            content = content.push(icon);
        }
        content = content.push(self.strip_text(label, tokens.text_muted));
        // Fixed-width pills center their content; the Project pill hugs it.
        let content = container(content).clip(true);
        let content = match width {
            Length::Fixed(_) => content.center_x(Length::Fill),
            _ => content,
        };
        button(content)
            .width(width)
            .padding([3, 8])
            .style(move |theme: &Theme, status| {
                let status = if open {
                    button::Status::Hovered
                } else {
                    status
                };
                let mut style = theme::status_bar_button(theme, status);
                if status == button::Status::Hovered {
                    style.background = Some(tokens.bg_surface.into());
                    style.border.radius = 7.0.into();
                }
                style
            })
            .on_press(Message::StatusPillToggle(pill))
            .into()
    }

    pub(super) fn view_status_bar(&self) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let ws = self.active_workspace();
        let name = ws.map(|w| w.name.as_str()).unwrap_or("Local");
        let branch = ws
            .and_then(|w| self.workspace_git_branches.get(&w.id))
            .and_then(|b| b.as_deref());
        let project = match branch {
            Some(branch) => format!(
                "{} · {}",
                truncate_single_line(name, 20),
                truncate_single_line(branch, 32)
            ),
            None => truncate_single_line(name, 32),
        };
        let project_icon = match ws {
            Some(ws) => self.workspace_icon(ws, 13.0, tokens.text_muted),
            None => icons::icon(Icon::Folder, 13.0, tokens.text_muted),
        };

        let mut bar = row![
            self.status_pill(
                StatusPill::Project,
                Some(project_icon),
                None,
                project,
                Length::Shrink
            ),
            horizontal_space(),
        ]
        .spacing(GAP)
        .align_y(Alignment::Center);

        if let Some(notice) = self.update_notice.as_deref() {
            bar = bar.push(self.strip_text(notice.to_string(), tokens.text_muted));
        }
        // Safety indicators.
        if self.focus_mode.is_on() {
            bar = bar.push(
                row![
                    status_dot(tokens.accent, 6.0),
                    self.strip_text(tr("Foco").to_string(), tokens.text_muted)
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
            // The top bar search pill is hidden in focus mode.
            bar = bar.push(
                button(self.strip_text("Ctrl K".to_string(), tokens.text_muted))
                    .padding([2, 4])
                    .style(theme::status_bar_button)
                    .on_press(Message::PaletteOpen),
            );
        }
        if let Some(label) = self.broadcast_label() {
            bar = bar.push(
                row![
                    status_dot(tokens.accent, 6.0),
                    self.strip_text(label, tokens.text_muted)
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        if let Some(item) = self.view_voice_item(TEXT) {
            bar = bar.push(item);
        }

        let counts = self.agent_counts();
        let queued = self.queue.list.waiting_count();
        let (dot, label) = if counts.waiting > 0 {
            let label = if counts.waiting == 1 {
                tr("1 aguardando").to_string()
            } else {
                trf("{count} aguardando", &[("count", &counts.waiting)])
            };
            (Some(status_dot(tokens.warning, 6.0)), label)
        } else if counts.running > 0 {
            let label = if counts.running == 1 {
                tr("1 rodando").to_string()
            } else {
                trf("{count} rodando", &[("count", &counts.running)])
            };
            (Some(status_dot(tokens.accent, 6.0)), label)
        } else if counts.finished > 0 {
            let label = if counts.finished == 1 {
                tr("1 terminou").to_string()
            } else {
                trf("{count} terminaram", &[("count", &counts.finished)])
            };
            (Some(status_dot(tokens.success, 6.0)), label)
        } else if queued > 0 {
            // Nothing is running yet: a hollow ring, as in the prototype.
            let label = trf("{n} na fila", &[("n", &queued)]);
            (Some(queued_dot(tokens.text_muted)), label)
        } else {
            (None, tr("Agentes").to_string())
        };
        bar = bar.push(self.status_pill(
            StatusPill::Agents,
            None,
            dot,
            label,
            Length::Fixed(AGENTS_WIDTH),
        ));

        let ai_icon = self
            .active_tab()
            .and_then(|tab| self.tab_active_agent(tab))
            .map_or(Icon::Agent, icons::agent_icon);
        bar = bar.push(
            self.status_pill(
                StatusPill::Ai,
                Some(icons::icon(ai_icon, 12.0, tokens.text_muted)),
                self.ai_needs_attention()
                    .then(|| status_dot(tokens.warning, 6.0)),
                truncate_single_line(&self.status_bar_ai_label(), 20),
                Length::Fixed(AI_WIDTH),
            ),
        );

        let remote_error = self.remote.is_enabled()
            && matches!(
                self.remote.status,
                crate::remote::ConnectionStatus::Error { .. }
            );
        let system_dot = if remote_error || (self.api_enabled() && self.api_failed()) {
            Some(tokens.warning)
        } else if self.api_enabled() || self.update_available.is_some() {
            Some(tokens.accent)
        } else {
            None
        };
        bar = bar.push(self.status_pill(
            StatusPill::System,
            None,
            system_dot.map(|color| status_dot(color, 6.0)),
            tr("Sistema").to_string(),
            Length::Fixed(SYSTEM_WIDTH),
        ));

        container(
            bar.width(Length::Fill)
                .height(Length::Fixed(STATUS_BAR_HEIGHT))
                .padding([0.0, EDGE]),
        )
        .width(Length::Fill)
        .height(Length::Fixed(STATUS_BAR_HEIGHT))
        .style(theme::status_bar_container)
        .into()
    }

    /// Label of the input broadcast indicator, when it is on for the active terminal tab.
    fn broadcast_label(&self) -> Option<String> {
        let tab = self.active_tab()?;
        if self.broadcast_tab != Some(tab.id) || !tab.is_terminal() {
            return None;
        }
        // Only eligible panes (live PTY, not an agent), matching broadcast_targets.
        let panes = tab
            .session_ids()
            .iter()
            .filter(|sid| self.host.contains(**sid) && !self.is_agent_session(**sid))
            .count();
        Some(if panes > 1 {
            trf("Transmitindo · {panes} painéis", &[("panes", &panes)])
        } else {
            tr("Transmitindo").to_string()
        })
    }

    /// Spend warning, or a context or prompt cache about to run out.
    fn ai_needs_attention(&self) -> bool {
        let Some(sid) = self.active_session_id() else {
            return false;
        };
        let usage_warns = self.agent_usage.get(&sid).is_some_and(|usage| {
            usage
                .context()
                .is_some_and(|c| self.context_health(c) == ContextHealth::Critical)
                || usage
                    .cache
                    .as_ref()
                    .is_some_and(|cache| context_guard::cache_label(cache, Utc::now()).1)
        });
        let spend_warns = self
            .session_ref(sid)
            .and_then(|s| s.agent_kind)
            .filter(|agent| matches!(agent, AgentKind::Claude | AgentKind::Agy))
            .and_then(|agent| {
                costs_panel::status_item(
                    &self.usage_history,
                    &self.config.usage,
                    agent,
                    self.session_billing
                        .get(&sid)
                        .copied()
                        .unwrap_or(Billing::Unknown),
                    sid,
                    Utc::now(),
                )
            })
            .is_some_and(|item| item.warn);
        usage_warns || spend_warns
    }

    fn popover_row<'a>(
        &'a self,
        icon: Element<'a, Message>,
        label: String,
        color: Color,
        on_press: Option<Message>,
    ) -> Element<'a, Message> {
        button(
            row![icon, self.strip_text(label, color)]
                .spacing(8)
                .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([4, 6])
        .style(theme::status_bar_button)
        .on_press_maybe(on_press)
        .into()
    }

    /// The popover of `pill`, placed above the strip. Every message it emits closes it first.
    pub(super) fn view_status_popover(&self, pill: StatusPill) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let icon = |icon: Icon| icons::icon(icon, 12.0, tokens.text_muted);
        let muted = tokens.text_muted;
        let mut list = column![].spacing(4);
        match pill {
            StatusPill::Project => {
                let ws = self.active_workspace();
                let name = ws.map(|w| w.name.as_str()).unwrap_or("Local");
                list = list.push(self.popover_row(
                    icon(Icon::Folder),
                    truncate_single_line(name, 36),
                    tokens.text_primary,
                    None,
                ));
                if let Some(branch) = ws
                    .and_then(|w| self.workspace_git_branches.get(&w.id))
                    .and_then(|b| b.as_deref())
                {
                    list = list.push(self.popover_row(
                        icon(Icon::GitBranch),
                        truncate_single_line(branch, 36),
                        muted,
                        None,
                    ));
                }
                list = list.push(self.popover_row(
                    icon(Icon::Search),
                    tr("Buscar ou executar").to_string(),
                    muted,
                    Some(Message::PaletteOpen),
                ));
            }
            StatusPill::Agents => {
                let counts = self.agent_counts();
                let states = [
                    (
                        counts.running,
                        tokens.accent,
                        tr("1 rodando"),
                        "{count} rodando",
                    ),
                    (
                        counts.waiting,
                        tokens.warning,
                        tr("1 aguardando"),
                        "{count} aguardando",
                    ),
                    (
                        counts.finished,
                        tokens.success,
                        tr("1 terminou"),
                        "{count} terminaram",
                    ),
                ];
                for (count, color, one, many) in states {
                    if count == 0 {
                        continue;
                    }
                    let label = if count == 1 {
                        one.to_string()
                    } else {
                        trf(many, &[("count", &count)])
                    };
                    list = list.push(self.popover_row(
                        status_dot(color, 6.0),
                        label,
                        muted,
                        Some(Message::ToggleAgentInbox),
                    ));
                }
                if let Some(label) = self.queue_label() {
                    list = list.push(self.popover_row(
                        icon(Icon::History),
                        label,
                        muted,
                        Some(Message::QueueOpen),
                    ));
                }
                list = list.push(self.popover_row(
                    icon(Icon::Agent),
                    tr("Abrir a lista de agentes").to_string(),
                    muted,
                    Some(Message::ToggleAgentInbox),
                ));
            }
            StatusPill::Ai => {
                list = list.push(self.popover_row(
                    icon(Icon::Agent),
                    self.status_bar_ai_label(),
                    tokens.text_primary,
                    Some(Message::OpenAgentPicker),
                ));
                for item in [
                    self.view_agent_usage_item(TEXT),
                    self.view_agent_cost_item(TEXT),
                ]
                .into_iter()
                .flatten()
                {
                    list = list.push(container(item).padding([0, 2]));
                }
                let agent_tab = self
                    .active_session_id()
                    .and_then(|sid| self.session_ref(sid))
                    .is_some_and(|s| s.agent_kind.is_some());
                if agent_tab && self.config.request_undo {
                    list = list.push(self.popover_row(
                        icon(Icon::History),
                        tr("Desfazer pedido").to_string(),
                        muted,
                        Some(Message::UndoPanelOpen),
                    ));
                }
                if self.active_claude_sid().is_some() {
                    let color = if self.config.agent_flow_panel {
                        tokens.text_primary
                    } else {
                        muted
                    };
                    list = list.push(self.popover_row(
                        icons::icon(Icon::GitFork, 12.0, color),
                        tr("Fluxo").to_string(),
                        color,
                        Some(Message::AgentFlowToggle),
                    ));
                }
            }
            StatusPill::System => {
                if let Some((version, _)) = self.update_available.as_ref() {
                    let label = match &self.update_phase {
                        UpdatePhase::Idle if crate::update_install::installed_by_winget() => trf(
                            "Atualização v{version} disponível no winget",
                            &[("version", version)],
                        ),
                        UpdatePhase::Idle
                            if crate::update_install::linux_needs_package_manager() =>
                        {
                            trf(
                                "Atualização v{version} disponível no pacote",
                                &[("version", version)],
                            )
                        }
                        UpdatePhase::Idle => {
                            trf("Atualização v{version} disponível", &[("version", version)])
                        }
                        UpdatePhase::Downloading(pct) => {
                            trf("Baixando atualização {pct}%", &[("pct", pct)])
                        }
                        UpdatePhase::Ready(_) => tr("Reiniciar para atualizar").to_string(),
                    };
                    let busy = matches!(self.update_phase, UpdatePhase::Downloading(_));
                    list = list.push(self.popover_row(
                        status_dot(tokens.accent, 6.0),
                        label,
                        tokens.accent,
                        (!busy).then_some(Message::UpdateAction),
                    ));
                }
                if let Some(item) = self.view_api_status_item(TEXT) {
                    list = list.push(container(item).padding([0, 2]));
                }
                if let Some(item) = crate::remote_settings::status_indicator(&self.remote, tokens) {
                    list = list.push(container(item.map(Message::Remote)).padding([0, 2]));
                }
                if self.keep_awake.is_active() {
                    list = list.push(self.popover_row(
                        icon(Icon::Zap),
                        tr("Mantendo ativo").to_string(),
                        muted,
                        None,
                    ));
                }
                list = list.push(self.popover_row(
                    icon(Icon::Settings),
                    tr("Configurações").to_string(),
                    muted,
                    Some(Message::OpenSettings),
                ));
            }
        }

        let card: Element<'_, Message> = container(list)
            .width(Length::Fixed(POPOVER_WIDTH))
            .padding(6)
            .style(theme::tooltip_box)
            .into();
        let card = card.map(|message| Message::StatusPopoverPick(Box::new(message)));
        // Clicks on the card's own padding must not reach the backdrop.
        let card = mouse_area(card).on_press(Message::StatusPopoverNoop);
        let backdrop = mouse_area(
            container(horizontal_space())
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .on_press(Message::StatusPopoverClose);
        let left = pill == StatusPill::Project;
        let placed = container(card)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(if left {
                Alignment::Start
            } else {
                Alignment::End
            })
            .align_y(Alignment::End)
            .padding(Padding {
                top: 0.0,
                right: if left { 0.0 } else { pill.inset() },
                bottom: 4.0,
                left: if left { pill.inset() } else { 0.0 },
            });
        // The strip itself stays clickable, so another pill opens in one click.
        column![
            stack![backdrop, placed]
                .width(Length::Fill)
                .height(Length::Fill),
            Space::new(Length::Fill, Length::Fixed(STATUS_BAR_HEIGHT)),
        ]
        .into()
    }
}

/// Hollow ring: work that is queued and not started.
fn queued_dot<'a>(color: Color) -> Element<'a, Message> {
    container(Space::new(Length::Fixed(7.0), Length::Fixed(7.0)))
        .style(move |_: &Theme| container::Style {
            border: iced::Border {
                color,
                width: 1.5,
                radius: 3.5.into(),
            },
            ..container::Style::default()
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn right_pills_anchor_from_the_window_edge_outwards() {
        assert!(StatusPill::System.inset() < StatusPill::Ai.inset());
        assert!(StatusPill::Ai.inset() < StatusPill::Agents.inset());
        assert_eq!(StatusPill::Project.inset(), EDGE);
    }

    fn test_app() -> OrbitApp {
        let dir = std::env::temp_dir().join(format!("orbit-status-strip-{}", uuid::Uuid::new_v4()));
        let (app, _startup) = OrbitApp::with_storage(OrbitStorage::new(dir.join("config")));
        app
    }

    #[test]
    fn toggling_a_pill_opens_switches_and_closes_its_popover() {
        let mut app = test_app();
        let _ = app.update(Message::StatusPillToggle(StatusPill::Ai));
        assert_eq!(app.status_popover, Some(StatusPill::Ai));
        let _ = app.update(Message::StatusPillToggle(StatusPill::System));
        assert_eq!(app.status_popover, Some(StatusPill::System));
        let _ = app.update(Message::StatusPillToggle(StatusPill::System));
        assert_eq!(app.status_popover, None);
    }

    #[test]
    fn closing_dismisses_the_popover_and_padding_clicks_keep_it() {
        let mut app = test_app();
        let _ = app.update(Message::StatusPillToggle(StatusPill::Project));
        let _ = app.update(Message::StatusPopoverNoop);
        assert_eq!(app.status_popover, Some(StatusPill::Project));
        let _ = app.update(Message::StatusPopoverClose);
        assert_eq!(app.status_popover, None);
    }

    #[test]
    fn picking_from_a_popover_closes_it_and_runs_the_message() {
        let mut app = test_app();
        let _ = app.update(Message::StatusPillToggle(StatusPill::System));
        let _ = app.update(Message::StatusPopoverPick(Box::new(Message::OpenSettings)));
        assert_eq!(app.status_popover, None);
        assert!(app.settings_open);
    }

    #[test]
    fn an_open_popover_counts_as_an_input_overlay() {
        let mut app = test_app();
        app.first_run_open = false;
        app.whats_new.open = false;
        assert!(!app.input_overlay_active());
        let _ = app.update(Message::StatusPillToggle(StatusPill::Agents));
        assert!(app.input_overlay_active());
        let _ = app.update(Message::StatusPopoverClose);
        assert!(!app.input_overlay_active());
    }
}
