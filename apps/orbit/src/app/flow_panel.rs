//! Desktop Flow screen: unified command cockpit, DAG graph, timeline lanes, and persistent
//! Economy / Step inspector powered by [`orbit_core::flow::FlowView`].

use iced::widget::text::Wrapping;
use iced::widget::{
    column, container, horizontal_rule, horizontal_space, row, scrollable, stack, text,
    text_editor, text_input, tooltip, vertical_rule, Space,
};
use iced::{Alignment, Color, Element, Length, Padding};

use orbit_core::agent_costs::{start_of_local_day, UsageHistory};
use orbit_core::agent_hooks;
use orbit_core::agent_usage;
use orbit_core::flow::{
    ContextAlertLevel, FlowAgentSummary, FlowAttentionItem, FlowAttentionKind, FlowNodeSummary,
    FlowQueueState, FlowRunStatus, FlowRunSummary, FlowView, SessionMetrics,
};
use orbit_core::orchestrator_advisor::Role;
use orbit_core::orchestrator_outcome::Verdict;
use orbit_core::remote::RemoteAgentStatus;
use orbit_core::{AgentKind, OrchestratorMode, SubtaskState, TaskTier};

use crate::i18n::{from_english, tr};
use crate::icons::{self, Icon};
use crate::orchestrator_ui::{
    format_cost_micros, short_provider_name, state_color, truncate_chars, DotGridCanvas,
    FlowInspectorTab, GraphCanvas, Phase, ProviderPick, RunnerConfig,
};
use crate::theme::{self, ThemeTokens};

use super::*;

const INSPECTOR_WIDTH: f32 = 316.0;
const INSPECTOR_NARROW_WIDTH: f32 = 272.0;
/// Width of the history drawer ([`OrbitApp::view_orchestrator_sidebar`]).
const HISTORY_WIDTH: f32 = 248.0;
/// Below this window height the timeline and summary scroll together under the graph.
const SHORT_WINDOW_HEIGHT: f32 = 760.0;
const CACHE_COOLING_SECS: u64 = 60;
/// Characters per line of a request inside an inspector card.
const ASK_LINE_CHARS: usize = 34;

/// Width of the inspector beside the cockpit, or `None` when the pane is too narrow for both.
fn inspector_width(pane_width: f32) -> Option<f32> {
    if pane_width >= 960.0 {
        Some(INSPECTOR_WIDTH)
    } else if pane_width >= 820.0 {
        Some(INSPECTOR_NARROW_WIDTH)
    } else {
        None
    }
}

/// What the cockpit has room for at a given width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CockpitFit {
    /// Title, status and buttons share one line.
    one_line_header: bool,
    /// Presets and provider share one line.
    one_line_presets: bool,
    /// The summary of the selected preset fits beside the presets.
    mode_hint: bool,
}

fn cockpit_fit(width: f32) -> CockpitFit {
    CockpitFit {
        one_line_header: width >= 640.0,
        one_line_presets: width >= 640.0,
        mode_hint: width >= 860.0,
    }
}

/// Flow opens automatically ONLY on a brand-new install (no `config.toml` and no `state.json`).
/// Existing users' saved tabs and active view are never overridden.
pub(super) fn should_open_flow_on_startup(is_new_install: bool) -> bool {
    is_new_install
}

/// Optional badge color shown on the Flow activity-rail icon.
pub(super) fn flow_rail_badge(flow: &FlowView, tokens: &ThemeTokens) -> Option<Color> {
    if !flow.attention.is_empty() {
        return Some(tokens.warning);
    }
    if flow.runs.iter().any(|r| r.status.is_active()) {
        return Some(tokens.accent);
    }
    None
}

/// Remaining seconds and formatted countdown (`45s`, `4m18s` or `1h05m`) derived from
/// [`SessionMetrics::cache_expires_at_ms`]. Returns `None` once expired.
pub(super) fn format_countdown(expires_at_ms: u64, now_ms: u64) -> Option<(u64, String)> {
    let remaining_ms = expires_at_ms.checked_sub(now_ms)?;
    if remaining_ms == 0 {
        return None;
    }
    let secs = remaining_ms.div_ceil(1000);
    let label = if secs >= 3600 {
        let hours = secs / 3600;
        let mins = (secs % 3600) / 60;
        format!("{hours}h{mins:02}m")
    } else if secs >= 60 {
        format!("{}m{:02}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    };
    Some((secs, label))
}

/// Picks the best open agent session reporting prompt-cache state (preferring warm Claude sessions,
/// then warm any-agent sessions, then the most recently cached cold session).
pub(super) fn primary_cache_session(
    agents: &[FlowAgentSummary],
    now_ms: u64,
) -> Option<(&FlowAgentSummary, &SessionMetrics)> {
    agents
        .iter()
        .filter(|agent| agent.agent_kind.as_deref() == Some("claude"))
        .filter_map(|agent| {
            let m = agent.metrics.as_ref()?;
            (m.cache_ttl_secs.is_some() || m.cached_tokens > 0).then_some((agent, m))
        })
        .max_by_key(|(_, m)| {
            let warm = m.cache_expires_at_ms.is_some_and(|exp| exp > now_ms)
                || (m.cache_expires_at_ms.is_none() && m.cache_warm);
            (warm, m.cache_expires_at_ms.unwrap_or(0), m.cached_tokens)
        })
}

/// Picks the open agent with the highest context usage percentage for the Context Health radar.
pub(super) fn highest_context_session(
    agents: &[FlowAgentSummary],
) -> Option<(&FlowAgentSummary, &SessionMetrics)> {
    agents
        .iter()
        .filter_map(|agent| {
            let m = agent.metrics.as_ref()?;
            m.context_percent.map(|pct| (pct, agent, m))
        })
        .max_by_key(|(pct, _, m)| (*pct, m.context_tokens))
        .map(|(_, agent, m)| (agent, m))
}

/// Fraction clamped to `[0.0, 1.0]` converted to integer fill portions `[0..=1000]`.
fn fill_portions(fraction: f32) -> (u16, u16) {
    let filled = (fraction.clamp(0.0, 1.0) * 1000.0).round() as u16;
    (filled, 1000u16.saturating_sub(filled))
}

/// Clean 6px horizontal progress bar matching `.bar` in the Flow v2 prototype.
fn progress_bar<'a>(fraction: f32, color: Color) -> Element<'a, Message> {
    let (filled, rest) = fill_portions(fraction);
    let inner: Element<'a, Message> = if filled == 0 {
        Space::new(Length::Fill, Length::Fixed(6.0)).into()
    } else if rest == 0 {
        container(Space::new(Length::Fill, Length::Fixed(6.0)))
            .width(Length::Fill)
            .height(Length::Fixed(6.0))
            .style(theme::flow_progress_fill(color))
            .into()
    } else {
        row![
            container(Space::new(Length::Fill, Length::Fixed(6.0)))
                .width(Length::FillPortion(filled))
                .height(Length::Fixed(6.0))
                .style(theme::flow_progress_fill(color)),
            Space::new(Length::FillPortion(rest), Length::Fixed(6.0)),
        ]
        .width(Length::Fill)
        .height(Length::Fixed(6.0))
        .into()
    };
    container(inner)
        .width(Length::Fill)
        .height(Length::Fixed(6.0))
        .style(theme::flow_progress_track)
        .into()
}

/// Compact 3-bar signal strength indicator for a [`TaskTier`].
fn tier_bars<'a>(tier: TaskTier, tokens: ThemeTokens) -> Element<'a, Message> {
    let lit = match tier {
        TaskTier::Light => 1,
        TaskTier::Standard => 2,
        TaskTier::Heavy => 3,
    };
    let bar = |height: f32, active: bool| {
        let color = if active {
            tokens.text_secondary
        } else {
            tokens.fg4
        };
        container(Space::new(Length::Fixed(3.0), Length::Fixed(height)))
            .style(theme::flow_kind_bar(color))
    };
    row![
        row![bar(4.0, lit >= 1), bar(6.5, lit >= 2), bar(9.0, lit >= 3)]
            .spacing(2)
            .align_y(Alignment::End),
        text(tr(tier.display_name()))
            .size(12)
            .font(tokens.font_regular())
            .color(tokens.text_secondary),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .into()
}

/// 28x28 rounded brand badge (`sel` bg, 8px radius) matching `.brand` in the Flow v2 prototype.
fn brand_badge<'a>(kind: Option<AgentKind>, tokens: ThemeTokens) -> Element<'a, Message> {
    let icon = kind.map_or(Icon::Agent, icons::agent_icon);
    container(icons::icon(icon, 16.0, tokens.text_primary))
        .width(Length::Fixed(28.0))
        .height(Length::Fixed(28.0))
        .center_x(Length::Fixed(28.0))
        .center_y(Length::Fixed(28.0))
        .style(theme::flow_brand_badge)
        .into()
}

fn agent_status_dot(status: RemoteAgentStatus, finished: bool, tokens: ThemeTokens) -> Color {
    match status {
        RemoteAgentStatus::Running => tokens.accent,
        RemoteAgentStatus::AwaitingApproval => tokens.warning,
        RemoteAgentStatus::AwaitingInput if !finished => tokens.warning,
        RemoteAgentStatus::AwaitingInput | RemoteAgentStatus::Done => tokens.success,
        RemoteAgentStatus::Error => tokens.danger,
        RemoteAgentStatus::Idle => tokens.fg4,
    }
}

fn agent_status_label(status: RemoteAgentStatus, finished: bool) -> &'static str {
    match status {
        RemoteAgentStatus::Running => from_english("Running"),
        RemoteAgentStatus::AwaitingApproval => from_english("Waiting for you"),
        RemoteAgentStatus::AwaitingInput if !finished => from_english("Waiting for you"),
        RemoteAgentStatus::AwaitingInput | RemoteAgentStatus::Done => from_english("Done"),
        RemoteAgentStatus::Error => from_english("Error"),
        RemoteAgentStatus::Idle => from_english("Idle"),
    }
}

fn run_status_dot(status: FlowRunStatus, tokens: ThemeTokens) -> Color {
    match status {
        FlowRunStatus::Planning | FlowRunStatus::Running => tokens.accent,
        FlowRunStatus::Review | FlowRunStatus::Stopped => tokens.warning,
        FlowRunStatus::Completed => tokens.success,
        FlowRunStatus::Failed => tokens.danger,
        FlowRunStatus::Unknown => tokens.fg4,
    }
}

fn run_status_label(status: FlowRunStatus) -> &'static str {
    match status {
        FlowRunStatus::Planning => from_english("Planning"),
        FlowRunStatus::Review => from_english("Awaiting review"),
        FlowRunStatus::Running => from_english("Running"),
        FlowRunStatus::Completed => from_english("Completed"),
        FlowRunStatus::Failed => from_english("Failed"),
        FlowRunStatus::Stopped => from_english("Stopped"),
        FlowRunStatus::Unknown => from_english("Unknown"),
    }
}

fn verdict_label(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Approved => from_english("Approved"),
        Verdict::ChangesRequested => from_english("Changes requested"),
        Verdict::Blocked => from_english("Blocked"),
    }
}

fn now_unix_ms(now: DateTime<Utc>) -> u64 {
    u64::try_from(now.timestamp_millis()).unwrap_or(0)
}

fn today_spend_usd(history: &UsageHistory, now: DateTime<Utc>) -> f64 {
    history.totals(Some(start_of_local_day(now)), |_| true).usd
}

impl OrbitApp {
    /// Unified Flow view used by both the desktop Flow screen and remote Flow watchers.
    pub(super) fn flow_view(&self) -> FlowView {
        self.remote_flow_view()
    }

    /// True while the Flow screen is visible and an open agent has a live prompt-cache timer.
    pub(super) fn flow_needs_cache_tick(&self) -> bool {
        if !self.tool_tab_active(ToolTabKind::Orchestrator) {
            return false;
        }
        let now = Utc::now();
        self.agent_usage
            .values()
            .any(|u| u.cache.as_ref().is_some_and(|c| c.is_warm(now)))
    }

    /// Badge color for the Flow icon on the activity rail.
    pub(super) fn flow_activity_badge(&self) -> Option<Color> {
        // Drawn on every frame: skip the run history, the queue and the usage metrics.
        flow_rail_badge(&self.flow_badge_view(), &self.active_tokens)
    }

    /// Width left for the Flow screen after the rail, the drawers and the side panels.
    fn flow_pane_width(&self) -> f32 {
        let focus = self.focus_mode.is_on();
        let mut width = self.window_size.width - theme::dim::PANEL_MARGIN_RIGHT;
        if focus {
            // The rail is replaced by the same margin the canvas has on the right.
            width -= theme::dim::PANEL_MARGIN_RIGHT;
        } else {
            width -= theme::dim::RAIL_WIDTH;
            if self.inspector_visible {
                width -= 321.0;
            }
            if self.sidebar_visible {
                width -= match self.active_activity {
                    ActivityItem::Orchestrator => HISTORY_WIDTH,
                    _ => self.panel_widths().sidebar,
                } + 1.0;
            }
            if self.config.vertical_tabs {
                width -= super::vertical_tabs::VERTICAL_TABS_WIDTH + 1.0;
            }
        }
        if self.agent_flow_shown() {
            width -= AGENT_FLOW_WIDTH + 1.0;
        }
        width.max(0.0)
    }

    /// Main Desktop Flow view: cockpit on the left and the Economy/Step inspector on the right.
    /// A narrow pane shows one of the two at a time.
    pub(super) fn view_flow_tab(&self) -> Element<'_, Message> {
        let flow = self.flow_view();
        let now_utc = Utc::now();
        let now_inst = Instant::now();
        let pane = self.flow_pane_width();

        match inspector_width(pane) {
            Some(side) => row![
                self.view_flow_cockpit(&flow, pane - side - 1.0, false, now_inst),
                vertical_rule(1).style(theme::hairline_rule),
                container(self.view_flow_inspector(&flow, now_utc, now_inst))
                    .width(Length::Fixed(side))
                    .height(Length::Fill),
            ]
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
            None if self.orchestrator.details_open => {
                let back = button(
                    text(from_english("Back to Flow"))
                        .size(12)
                        .font(self.active_tokens.font_medium())
                        .wrapping(Wrapping::None),
                )
                .padding([6, 12])
                .style(theme::secondary_button)
                .on_press(Message::FlowToggleDetails);
                column![
                    container(back).padding(Padding {
                        top: 12.0,
                        right: 16.0,
                        bottom: 0.0,
                        left: 16.0,
                    }),
                    self.view_flow_inspector(&flow, now_utc, now_inst),
                ]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
            }
            None => self.view_flow_cockpit(&flow, pane, true, now_inst),
        }
    }

    fn view_flow_cockpit(
        &self,
        flow: &FlowView,
        width: f32,
        details_toggle: bool,
        now: Instant,
    ) -> Element<'_, Message> {
        let fit = cockpit_fit(width);
        let tokens = self.active_tokens;
        let orch = &self.orchestrator;
        let providers = orchestrator_providers(&self.detected_agents);
        let active_provider =
            resolve_active_provider(&providers, self.config.orchestrator_provider.as_deref())
                .cloned();
        let available: Vec<_> = providers.iter().filter(|p| p.available).collect();
        let can_run = RunnerConfig::resolve(active_provider.as_ref(), PathBuf::from(".")).is_some();
        let mode = self.config.orchestrator_mode;
        let busy = orch.is_active();
        let current_summary = orch.displayed_summary();

        // 1. Cockpit header (`.chead`): title + live status line + mode segment + action buttons.
        let (dot_color, status_line) = self.flow_header_status(
            flow,
            current_summary.as_ref(),
            active_provider.as_ref(),
            can_run,
            now,
        );

        let mode_seg = |m: OrchestratorMode| -> Element<'_, Message> {
            let on = mode == m;
            button(
                text(m.display_name())
                    .size(12)
                    .font(if on {
                        tokens.font_medium()
                    } else {
                        tokens.font_regular()
                    })
                    .wrapping(Wrapping::None),
            )
            .padding([5, 11])
            .style(theme::settings_segment_button(on))
            .on_press_maybe((!busy).then_some(Message::OrchestratorSetMode(m)))
            .into()
        };
        let mode_control = container(
            row![
                mode_seg(OrchestratorMode::Auto),
                mode_seg(OrchestratorMode::Manual),
                mode_seg(OrchestratorMode::Advisor),
            ]
            .spacing(2),
        )
        .padding(2)
        .style(theme::settings_segment_track);

        let mut header_right = row![mode_control].spacing(8).align_y(Alignment::Center);
        if busy {
            header_right = header_right.push(
                button(
                    row![
                        icons::icon(Icon::Interrupt, 12.0, tokens.text_primary),
                        text(from_english("Stop"))
                            .size(12)
                            .font(tokens.font_medium())
                            .wrapping(Wrapping::None),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([6, 12])
                .style(theme::secondary_button)
                .on_press(Message::OrchestratorStop),
            );
        } else if orch.plan.is_some() {
            header_right = header_right.push(
                button(
                    row![
                        icons::icon(Icon::Plus, 12.0, tokens.text_primary),
                        text(from_english("New"))
                            .size(12)
                            .font(tokens.font_medium())
                            .wrapping(Wrapping::None),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([6, 12])
                .style(theme::secondary_button)
                .on_press(Message::OrchestratorNew),
            );
        }
        if !orch.history.is_empty() {
            header_right = header_right.push(
                tooltip(
                    button(icons::icon(Icon::History, 14.0, tokens.text_secondary))
                        .padding([6, 8])
                        .style(theme::secondary_button)
                        .on_press(Message::FlowToggleHistory),
                    container(
                        text(from_english("Run history"))
                            .size(11)
                            .font(tokens.font_medium())
                            .color(tokens.text_primary),
                    )
                    .padding([4, 8])
                    .style(theme::tooltip_box),
                    tooltip::Position::Bottom,
                )
                .gap(4),
            );
        }

        if details_toggle {
            let waiting = flow.attention.len();
            let label = if waiting > 0 {
                format!("{} ({waiting})", from_english("Details"))
            } else {
                from_english("Details").to_string()
            };
            header_right = header_right.push(
                button(
                    text(label)
                        .size(12)
                        .font(tokens.font_medium())
                        .wrapping(Wrapping::None),
                )
                .padding([6, 12])
                .style(if waiting > 0 {
                    theme::primary_button
                } else {
                    theme::secondary_button
                })
                .on_press(Message::FlowToggleDetails),
            );
        }

        let title = text("Flow")
            .size(18)
            .font(tokens.font_semibold())
            .color(tokens.text_primary)
            .wrapping(Wrapping::None);
        // Clipped, so a long status never pushes the buttons out.
        let status = container(
            row![
                container(Space::new(7, 7)).style(theme::status_dot(dot_color, 7.0)),
                text(truncate_chars(&status_line, 76))
                    .size(13)
                    .font(tokens.font_regular())
                    .color(tokens.text_secondary)
                    .wrapping(Wrapping::None),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .clip(true);
        let header: Element<'_, Message> = if fit.one_line_header {
            row![title, status, header_right]
                .spacing(14)
                .align_y(Alignment::Center)
                .into()
        } else {
            column![
                row![title, status].spacing(14).align_y(Alignment::Center),
                header_right,
            ]
            .spacing(10)
            .into()
        };
        let header = container(header)
            .padding(Padding {
                top: 18.0,
                right: 24.0,
                bottom: 14.0,
                left: 24.0,
            })
            .width(Length::Fill);

        // 2. Command card (`.cmd`): two rows inside a rounded raised card.
        let reviewing = orch.phase == Phase::Review;
        let placeholder = if busy && !reviewing {
            from_english("Send another message to queue it...")
        } else {
            from_english("Describe a task to plan and run...")
        };
        let mut input = text_input(placeholder, &orch.task_input)
            .size(14)
            .padding([12, 6])
            .font(tokens.font_regular())
            .style(theme::flow_command_input)
            .width(Length::Fill);
        if !reviewing {
            input = input
                .id(text_input::Id::new(ORCHESTRATOR_INPUT))
                .on_input(Message::OrchestratorTaskInput)
                .on_submit(Message::OrchestratorStart);
        }

        let primary_action: Element<'_, Message> = if reviewing {
            row![
                button(
                    text(from_english("Discard"))
                        .size(12)
                        .font(tokens.font_medium()),
                )
                .padding([7, 12])
                .style(theme::secondary_button)
                .on_press(Message::OrchestratorStop),
                button(
                    text(from_english("Run"))
                        .size(12)
                        .font(tokens.font_semibold()),
                )
                .padding([7, 14])
                .style(theme::primary_button)
                .on_press(Message::OrchestratorConfirm),
            ]
            .spacing(8)
            .into()
        } else if busy {
            button(
                text(from_english("Queue"))
                    .size(12)
                    .font(tokens.font_semibold()),
            )
            .padding([7, 14])
            .style(theme::primary_button)
            .on_press_maybe(
                (!orch.task_input.trim().is_empty()).then_some(Message::OrchestratorStart),
            )
            .into()
        } else {
            let enabled = can_run && !orch.task_input.trim().is_empty();
            let label = if mode == OrchestratorMode::Manual {
                from_english("Plan")
            } else {
                from_english("Plan & Run")
            };
            let btn = button(text(label).size(12).font(tokens.font_semibold()))
                .padding([7, 14])
                .style(theme::primary_button)
                .on_press_maybe(enabled.then_some(Message::OrchestratorStart));
            if can_run {
                btn.into()
            } else {
                tooltip(
                    btn,
                    container(
                        text(from_english("Install claude, codex or agy in PATH"))
                            .size(11)
                            .color(tokens.text_primary),
                    )
                    .padding([4, 8])
                    .style(theme::tooltip_box),
                    tooltip::Position::Bottom,
                )
                .into()
            }
        };

        let row1 = row![
            icons::icon(Icon::Agent, 16.0, tokens.accent),
            input,
            primary_action,
        ]
        .spacing(10)
        .padding(Padding {
            top: 4.0,
            right: 10.0,
            bottom: 4.0,
            left: 16.0,
        })
        .align_y(Alignment::Center);

        // Row 2: workflow preset chips + provider selector + right-aligned preset summary.
        let preset_btn = |icon: Icon, label: &'static str, target: OrchestratorMode| {
            let active = mode == target;
            let icon_color = if active {
                tokens.accent
            } else {
                tokens.text_secondary
            };
            button(
                row![
                    icons::icon(icon, 13.0, icon_color),
                    text(label)
                        .size(12)
                        .font(tokens.font_medium())
                        .wrapping(Wrapping::None),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([6, 10])
            .style(theme::flow_preset_button(active))
            .on_press_maybe((!busy).then_some(Message::OrchestratorSetMode(target)))
        };

        let provider_btn: Element<'_, Message> = match &active_provider {
            Some(p) => button(
                row![
                    icons::icon(icons::agent_icon(p.kind), 13.0, tokens.text_secondary),
                    text(truncate_chars(&p.name, 24))
                        .size(12)
                        .font(tokens.font_regular())
                        .color(tokens.text_secondary)
                        .wrapping(Wrapping::None),
                    icons::icon(Icon::ChevronDown, 11.0, tokens.text_muted),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([5, 8])
            .style(theme::chrome_ghost_button)
            .on_press(Message::ToggleOrchestratorMenu)
            .into(),
            None => text(from_english("No agent CLI on PATH"))
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.text_muted)
                .into(),
        };

        let mode_hint = match mode {
            OrchestratorMode::Auto => {
                from_english("Auto routes each step by tier in parallel").to_string()
            }
            OrchestratorMode::Advisor => {
                let s = self.advisor_settings();
                format!(
                    "{} + {} · {} {}",
                    crate::advisor_settings::entry_label(&s.executor),
                    crate::advisor_settings::entry_label(&s.advisor),
                    s.call_limit(),
                    from_english("calls max"),
                )
            }
            OrchestratorMode::Manual => {
                from_english("Review plan and override models before running").to_string()
            }
            OrchestratorMode::Squad => {
                from_english("Agents share the steps and review each other").to_string()
            }
        };

        let presets = row![
            preset_btn(
                Icon::Zap,
                from_english("Auto Parallel"),
                OrchestratorMode::Auto
            ),
            preset_btn(
                Icon::Star,
                from_english("Claude Saver"),
                OrchestratorMode::Advisor
            ),
            preset_btn(
                Icon::Settings,
                from_english("Manual"),
                OrchestratorMode::Manual
            ),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        let mut provider_row = row![provider_btn].spacing(6).align_y(Alignment::Center);
        if mode == OrchestratorMode::Advisor {
            provider_row = provider_row.push(
                button(
                    text(from_english("Models"))
                        .size(12)
                        .font(tokens.font_medium())
                        .color(tokens.accent)
                        .wrapping(Wrapping::None),
                )
                .padding([4, 7])
                .style(theme::chrome_ghost_button)
                .on_press(Message::OrchestratorOpenSettings),
            );
        }

        let row2: Element<'_, Message> = if fit.one_line_presets {
            let hint: Element<'_, Message> = if fit.mode_hint {
                container(
                    text(truncate_chars(&mode_hint, 48))
                        .size(12)
                        .font(tokens.font_regular())
                        .color(tokens.text_muted)
                        .wrapping(Wrapping::None),
                )
                .width(Length::Fill)
                .align_x(Alignment::End)
                .clip(true)
                .into()
            } else {
                horizontal_space().into()
            };
            row![
                presets,
                container(Space::new(1, 14)).style(theme::vertical_separator),
                provider_row,
                hint,
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .into()
        } else {
            column![presets, provider_row].spacing(6).into()
        };

        let command_card = container(
            column![
                row1,
                horizontal_rule(1).style(theme::hairline_rule),
                container(row2).padding([7, 10]).width(Length::Fill),
            ]
            .width(Length::Fill),
        )
        .width(Length::Fill)
        .style(theme::flow_command_card);

        let mut top_stack = column![
            header,
            container(command_card)
                .padding(Padding {
                    top: 0.0,
                    right: 24.0,
                    bottom: 0.0,
                    left: 24.0,
                })
                .width(Length::Fill),
        ]
        .spacing(0)
        .width(Length::Fill);

        // Optional inline strips below the command card (provider picker, queue, vaults, errors, manual profile).
        let mut extras = column![].spacing(8).width(Length::Fill);
        let mut has_extras = false;

        if self.orchestrator_menu_open && !available.is_empty() {
            has_extras = true;
            let mut list = row![].spacing(6).align_y(Alignment::Center);
            for p in &available {
                let is_active = active_provider.as_ref().is_some_and(|a| a.id == p.id);
                list = list.push(
                    button(
                        row![
                            icons::icon(icons::agent_icon(p.kind), 13.0, tokens.text_primary),
                            text(p.name.clone())
                                .size(12)
                                .font(tokens.font_medium())
                                .color(if is_active {
                                    tokens.accent
                                } else {
                                    tokens.text_secondary
                                }),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    )
                    .padding([5, 10])
                    .style(theme::flow_preset_button(is_active))
                    .on_press(Message::OrchestratorProviderSelected(p.id.clone())),
                );
            }
            extras = extras.push(list);
        }

        if !orch.queued.is_empty() {
            has_extras = true;
            let mut queue_col = column![text(from_english("Queued follow-ups"))
                .size(11)
                .font(tokens.font_medium())
                .color(tokens.text_muted)]
            .spacing(4);
            for (idx, msg) in orch.queued.iter().enumerate() {
                let preview = truncate_chars(&msg.text, 90);
                queue_col = queue_col.push(
                    row![
                        text(format!("{}. {preview}", idx + 1))
                            .size(12)
                            .font(tokens.font_regular())
                            .color(tokens.text_secondary)
                            .width(Length::Fill),
                        button(text("×").size(12).color(tokens.text_muted))
                            .padding([0, 6])
                            .style(theme::bare_button)
                            .on_press(Message::OrchestratorUnqueue(idx)),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                );
            }
            extras = extras.push(queue_col);
        }

        let names = super::project_config_ui::linked_names(&self.vault_state);
        if !names.is_empty() {
            has_extras = true;
            extras = extras.push(
                row![
                    icons::icon(Icon::Link, 11.0, tokens.text_muted),
                    text(format!(
                        "{}: {}",
                        from_english("Reference"),
                        names.join(", ")
                    ))
                    .size(12)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
            if self.config.claude_defaults.skip_permissions {
                extras = extras.push(
                    text(from_english(
                        "Unrestricted runs can bypass read-only vault rules.",
                    ))
                    .size(11)
                    .font(tokens.font_regular())
                    .color(tokens.warning),
                );
            }
        }

        if !can_run {
            has_extras = true;
            extras = extras.push(
                text(from_english(
                    "No agent CLI found on PATH. Install claude, codex, or agy to start a Flow.",
                ))
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.warning),
            );
        }

        if let Phase::Error(err) = &orch.phase {
            has_extras = true;
            extras = extras.push(
                text(format!("{}: {err}", from_english("Planning failed")))
                    .size(12)
                    .font(tokens.font_regular())
                    .color(tokens.danger),
            );
        }

        if mode == OrchestratorMode::Manual && matches!(orch.phase, Phase::Idle | Phase::Error(_)) {
            has_extras = true;
            extras = extras.push(self.view_orchestrator_profile());
        }

        if has_extras {
            top_stack = top_stack.push(
                container(extras)
                    .padding(Padding {
                        top: 10.0,
                        right: 24.0,
                        bottom: 0.0,
                        left: 24.0,
                    })
                    .width(Length::Fill),
            );
        }

        // 3. Center canvas (`.canvas`) + Timeline lanes (`.lanes`).
        let graph = GraphCanvas::from_state(
            orch,
            tokens,
            tokens.font_medium(),
            crate::terminal::FONT_REGULAR,
            now,
            Message::OrchestratorSelect,
            Message::OrchestratorGraphView,
        );

        let window_height = self.window_size.height;
        let short = window_height < SHORT_WINDOW_HEIGHT;
        let canvas_area: Element<'_, Message> = match graph {
            Some(g) => {
                let waterfall = g.waterfall();
                let h_lanes = waterfall.is_some();
                let mut col = column![iced::widget::Canvas::new(g)
                    .width(Length::Fill)
                    .height(Length::Fill)]
                .width(Length::Fill)
                .height(Length::Fill);

                let mut lower = column![].width(Length::Fill);

                if let Some(w) = waterfall {
                    let h = w.visible_height();
                    let ch = w.content_height();
                    lower = lower
                        .push(horizontal_rule(1).style(theme::hairline_rule))
                        .push(
                            container(
                                column![
                                    text(from_english("Timeline"))
                                        .size(12)
                                        .font(tokens.font_medium())
                                        .color(tokens.text_muted),
                                    scrollable(
                                        iced::widget::Canvas::new(w)
                                            .width(Length::Fill)
                                            .height(Length::Fixed(ch)),
                                    )
                                    .height(Length::Fixed(h))
                                    .style(theme::subtle_scrollbar),
                                ]
                                .spacing(6),
                            )
                            .padding(Padding {
                                top: 10.0,
                                right: 24.0,
                                bottom: 12.0,
                                left: 24.0,
                            })
                            .width(Length::Fill),
                        );
                }

                if orch.summary.is_some() {
                    lower = lower
                        .push(horizontal_rule(1).style(theme::hairline_rule))
                        .push(
                            container(
                                column![
                                    text(from_english("Summary"))
                                        .size(12)
                                        .font(tokens.font_medium())
                                        .color(tokens.text_muted),
                                    text_editor(&orch.summary_content)
                                        .on_action(Message::OrchestratorSummaryAction)
                                        .font(crate::terminal::FONT_REGULAR)
                                        .size(12)
                                        .padding(10)
                                        .height(Length::Fixed(140.0)),
                                ]
                                .spacing(6),
                            )
                            .padding([10, 24])
                            .width(Length::Fill),
                        );
                }

                // On a short window the graph keeps its room and the rest scrolls.
                col = if short && (orch.summary.is_some() || h_lanes) {
                    let height = if window_height < 620.0 { 84.0 } else { 150.0 };
                    col.push(
                        scrollable(lower)
                            .height(Length::Fixed(height))
                            .style(theme::subtle_scrollbar),
                    )
                } else {
                    col.push(lower)
                };

                col.into()
            }
            None => self.view_flow_overview(flow),
        };

        column![
            top_stack,
            Space::new(0, 14),
            horizontal_rule(1).style(theme::hairline_rule),
            container(canvas_area)
                .width(Length::Fill)
                .height(Length::Fill),
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    fn flow_header_status(
        &self,
        flow: &FlowView,
        current_run: Option<&FlowRunSummary>,
        active_provider: Option<&orbit_core::OrchestratorProvider>,
        can_run: bool,
        now: Instant,
    ) -> (Color, String) {
        let tokens = self.active_tokens;
        let orch = &self.orchestrator;
        let waiting = flow.attention.len();

        match &orch.phase {
            Phase::Planning if orch.advisor_reviewing_plan() => (
                tokens.accent,
                from_english("Advisor reviewing plan...").to_string(),
            ),
            Phase::Planning => (
                tokens.accent,
                format!(
                    "{} {}",
                    from_english("Planning with"),
                    orch.cfg
                        .as_ref()
                        .map_or(from_english("the agent"), |c| c.provider_name.as_str())
                ),
            ),
            Phase::Review => (
                tokens.warning,
                format!(
                    "{} · {} {}",
                    from_english("Review plan"),
                    orch.runs.len(),
                    if orch.runs.len() == 1 {
                        from_english("step")
                    } else {
                        from_english("steps")
                    }
                ),
            ),
            Phase::Error(_) => (tokens.danger, from_english("Planning failed").to_string()),
            Phase::Idle => {
                if waiting > 0 {
                    (
                        tokens.warning,
                        format!("{waiting} {}", from_english("waiting for you")),
                    )
                } else if !flow.agents.is_empty() {
                    let running = flow
                        .agents
                        .iter()
                        .filter(|a| a.status == RemoteAgentStatus::Running)
                        .count();
                    let label = if running > 0 {
                        format!(
                            "{running} {} · {} {}",
                            from_english("running"),
                            flow.agents.len(),
                            from_english("open")
                        )
                    } else {
                        format!("{} {}", flow.agents.len(), from_english("open agents"))
                    };
                    (
                        if running > 0 {
                            tokens.accent
                        } else {
                            tokens.fg4
                        },
                        label,
                    )
                } else if let Some(p) = active_provider {
                    (
                        tokens.fg4,
                        format!("{} {}", from_english("Ready with"), p.name),
                    )
                } else if can_run {
                    (tokens.fg4, from_english("Simulation mode").to_string())
                } else {
                    (
                        tokens.fg4,
                        from_english("Install an agent CLI to start").to_string(),
                    )
                }
            }
            phase => {
                let (done, total) = orch.progress();
                let color = if waiting > 0 {
                    tokens.warning
                } else {
                    match phase {
                        Phase::Running => tokens.accent,
                        Phase::Stopped => tokens.warning,
                        _ if orch.runs.iter().all(|r| r.state == SubtaskState::Done) => {
                            tokens.success
                        }
                        _ => tokens.danger,
                    }
                };
                let mut parts = vec![format!(
                    "{done} {} {total} {}",
                    from_english("of"),
                    from_english("steps")
                )];
                let cost = current_run.map_or(0, |r| r.cost_micros);
                if cost > 0 {
                    parts.push(format_cost_micros(cost));
                }
                if let Some(d) = orch.elapsed(now) {
                    parts.push(orbit_core::format_duration(d));
                }
                if waiting > 0 {
                    parts.push(format!("{waiting} {}", from_english("waiting for you")));
                }
                (color, parts.join(" · "))
            }
        }
    }

    /// Overview rendered on the dot-grid canvas when no run graph is currently open: shows open
    /// agents and recent runs from the unified [`FlowView`], or a clean fresh-install guidance card.
    fn view_flow_overview(&self, flow: &FlowView) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let orch = &self.orchestrator;
        let grid = iced::widget::Canvas::new(DotGridCanvas {
            dot_color: tokens.line2,
        })
        .width(Length::Fill)
        .height(Length::Fill);

        let foreground: Element<'_, Message> = if orch.phase == Phase::Planning {
            container(
                column![
                    container(Space::new(8, 8)).style(theme::status_dot(tokens.accent, 8.0)),
                    text(from_english("Breaking the task into steps..."))
                        .size(13)
                        .font(tokens.font_medium())
                        .color(tokens.text_secondary),
                ]
                .spacing(10)
                .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into()
        } else if flow.agents.is_empty() && flow.runs.is_empty() {
            container(
                container(
                    column![
                        icons::icon(Icon::Flow, 22.0, tokens.accent),
                        text(from_english("Ready to orchestrate"))
                            .size(15)
                            .font(tokens.font_semibold())
                            .color(tokens.text_primary),
                        text(from_english(
                            "Describe a task above to plan steps in parallel, or jump straight into a terminal or agent session.",
                        ))
                        .size(13)
                        .font(tokens.font_regular())
                        .color(tokens.text_muted),
                        row![
                            button(
                                row![
                                    icons::icon(Icon::Terminal, 13.0, tokens.text_primary),
                                    text(from_english("New terminal"))
                                        .size(12)
                                        .font(tokens.font_medium()),
                                ]
                                .spacing(6)
                                .align_y(Alignment::Center),
                            )
                            .padding([7, 12])
                            .style(theme::secondary_button)
                            .on_press(Message::NewTab),
                            button(
                                row![
                                    icons::icon(Icon::Agent, 13.0, tokens.text_primary),
                                    text(from_english("Open agent"))
                                        .size(12)
                                        .font(tokens.font_medium()),
                                ]
                                .spacing(6)
                                .align_y(Alignment::Center),
                            )
                            .padding([7, 12])
                            .style(theme::secondary_button)
                            .on_press(Message::OpenAgentPicker),
                        ]
                        .spacing(8),
                    ]
                    .spacing(10)
                    .align_x(Alignment::Center),
                )
                .max_width(420.0)
                .padding(20)
                .style(theme::flow_command_card),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into()
        } else {
            let mut content = column![].spacing(18).padding(24).width(Length::Fill);

            if !flow.agents.is_empty() {
                let mut cards = column![].spacing(8).width(Length::Fill);
                for chunk in flow.agents.chunks(2) {
                    let mut pair = row![].spacing(10).width(Length::Fill);
                    for agent in chunk {
                        pair = pair.push(self.view_flow_agent_card(agent));
                    }
                    if chunk.len() == 1 {
                        pair = pair.push(Space::new(Length::Fill, 0));
                    }
                    cards = cards.push(pair);
                }
                content = content.push(
                    column![
                        text(from_english("Open agents"))
                            .size(12)
                            .font(tokens.font_medium())
                            .color(tokens.text_muted),
                        cards,
                    ]
                    .spacing(8),
                );
            }

            if !flow.runs.is_empty() {
                let mut runs_col = column![].spacing(8).width(Length::Fill);
                for run in flow.runs.iter().take(6) {
                    runs_col = runs_col.push(self.view_flow_run_card(run));
                }
                content = content.push(
                    column![
                        text(from_english("Recent runs"))
                            .size(12)
                            .font(tokens.font_medium())
                            .color(tokens.text_muted),
                        runs_col,
                    ]
                    .spacing(8),
                );
            }

            scrollable(content)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(theme::subtle_scrollbar)
                .into()
        };

        stack![grid, foreground]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn view_flow_agent_card(&self, agent: &FlowAgentSummary) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let kind = agent.agent_kind.as_deref().and_then(AgentKind::from_id);
        let dot = agent_status_dot(agent.status, agent.finished, tokens);
        let status_text = agent_status_label(agent.status, agent.finished);
        let sid = agent.session_id.parse::<SessionId>().ok();

        let meta = match &agent.metrics {
            Some(m) => {
                let mut parts = Vec::new();
                if let Some(pct) = m.context_percent {
                    parts.push(format!("{pct}% ctx"));
                }
                if m.cost_micros > 0 {
                    parts.push(format_cost_micros(m.cost_micros));
                }
                if parts.is_empty() {
                    status_text.to_string()
                } else {
                    parts.join(" · ")
                }
            }
            None => status_text.to_string(),
        };

        let body = row![
            brand_badge(kind, tokens),
            column![
                text(truncate_chars(&agent.title, 28))
                    .size(13)
                    .font(tokens.font_semibold())
                    .color(tokens.text_primary)
                    .wrapping(Wrapping::None),
                text(meta)
                    .size(12)
                    .font(crate::terminal::FONT_REGULAR)
                    .color(tokens.text_muted)
                    .wrapping(Wrapping::None),
            ]
            .spacing(2)
            .width(Length::Fill),
            container(Space::new(7, 7)).style(theme::status_dot(dot, 7.0)),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let needs_you = matches!(
            agent.status,
            RemoteAgentStatus::AwaitingApproval | RemoteAgentStatus::AwaitingInput
        ) && !agent.finished;

        button(body)
            .padding([11, 12])
            .width(Length::Fill)
            .style(theme::flow_overview_card(needs_you))
            .on_press_maybe(sid.map(Message::FlowFocusSession))
            .into()
    }

    fn view_flow_run_card(&self, run: &FlowRunSummary) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let dot = run_status_dot(run.status, tokens);
        let kind = AgentKind::from_id(&run.provider);
        let mut meta = vec![
            run_status_label(run.status).to_string(),
            format!(
                "{}/{} {}",
                run.nodes_done,
                run.nodes_total,
                from_english("steps")
            ),
        ];
        if run.cost_micros > 0 {
            meta.push(format_cost_micros(run.cost_micros));
        }

        let body = row![
            brand_badge(kind, tokens),
            column![
                text(truncate_chars(&run.task, 56))
                    .size(13)
                    .font(tokens.font_semibold())
                    .color(tokens.text_primary)
                    .wrapping(Wrapping::None),
                text(meta.join(" · "))
                    .size(12)
                    .font(crate::terminal::FONT_REGULAR)
                    .color(tokens.text_muted)
                    .wrapping(Wrapping::None),
            ]
            .spacing(2)
            .width(Length::Fill),
            container(Space::new(7, 7)).style(theme::status_dot(dot, 7.0)),
        ]
        .spacing(10)
        .align_y(Alignment::Center);

        let can_open = !self.orchestrator.is_active() && run.nodes_total > 0;
        button(body)
            .padding([10, 12])
            .width(Length::Fill)
            .style(theme::flow_overview_card(false))
            .on_press_maybe(can_open.then(|| Message::OrchestratorOpenRun(run.id.clone())))
            .into()
    }

    // -------------------------------------------------------------------------
    // Right Inspector (316px): Economy | Step
    // -------------------------------------------------------------------------

    fn view_flow_inspector(
        &self,
        flow: &FlowView,
        now_utc: DateTime<Utc>,
        now_inst: Instant,
    ) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let tab = self.orchestrator.inspector_tab;

        let seg = |label: &'static str, target: FlowInspectorTab| {
            let active = tab == target;
            button(
                container(text(label).size(12).font(if active {
                    tokens.font_medium()
                } else {
                    tokens.font_regular()
                }))
                .width(Length::Fill)
                .center_x(Length::Fill),
            )
            .width(Length::Fill)
            .padding([6, 10])
            .style(theme::settings_segment_button(active))
            .on_press(Message::FlowInspectorTab(target))
        };

        let switcher = container(
            container(
                row![
                    seg(from_english("Economy"), FlowInspectorTab::Economy),
                    seg(from_english("Step"), FlowInspectorTab::Step),
                ]
                .spacing(2)
                .width(Length::Fill),
            )
            .padding(2)
            .width(Length::Fill)
            .style(theme::settings_segment_track),
        )
        .padding(Padding {
            top: 14.0,
            right: 16.0,
            bottom: 4.0,
            left: 16.0,
        })
        .width(Length::Fill);

        let body: Element<'_, Message> = match tab {
            FlowInspectorTab::Economy => self.view_flow_economy_inspector(flow, now_utc),
            FlowInspectorTab::Step => self.view_flow_step_inspector(flow, now_inst),
        };

        container(
            column![
                switcher,
                scrollable(body)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(theme::subtle_scrollbar),
            ]
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    fn view_flow_economy_inspector<'a>(
        &'a self,
        flow: &FlowView,
        now_utc: DateTime<Utc>,
    ) -> Element<'a, Message> {
        let tokens = self.active_tokens;
        let now_ms = now_unix_ms(now_utc);
        let mut sections = column![].width(Length::Fill);

        let section = |content: Element<'a, Message>| {
            container(content).padding([14, 16]).width(Length::Fill)
        };

        // 1. Needs you (from unified `FlowView.attention`).
        if !flow.attention.is_empty() {
            let mut ask_col = column![text(from_english("Needs you"))
                .size(12)
                .font(tokens.font_medium())
                .color(tokens.text_muted)]
            .spacing(8);
            for item in flow.attention.iter().take(4) {
                ask_col = ask_col.push(self.view_flow_attention_card(item));
            }
            sections = sections
                .push(section(ask_col.into()))
                .push(horizontal_rule(1).style(theme::hairline_rule));
        }

        // 2. Claude Prompt Cache (live countdown from `SessionMetrics.cache_expires_at_ms`).
        sections = sections
            .push(section(self.view_flow_cache_section(flow, now_ms)))
            .push(horizontal_rule(1).style(theme::hairline_rule));

        // 3. Context Health (radar + Compact / Continue clean actions).
        sections = sections
            .push(section(self.view_flow_context_section(flow)))
            .push(horizontal_rule(1).style(theme::hairline_rule));

        // 4. Spend & Usage (real UsageHistory + FlowRunSummary cost + Advisor/agent breakdown).
        sections = sections.push(section(self.view_flow_spend_section(flow, now_utc)));

        // 5. Queued prompts (from `FlowView.queue`, if any).
        if !flow.queue.is_empty() {
            let mut q_col = column![row![
                text(from_english("Prompt queue"))
                    .size(12)
                    .font(tokens.font_medium())
                    .color(tokens.text_muted),
                horizontal_space(),
                button(
                    text(from_english("Open"))
                        .size(11)
                        .font(tokens.font_medium())
                        .color(tokens.accent),
                )
                .padding([2, 6])
                .style(theme::chrome_ghost_button)
                .on_press(Message::QueueOpen),
            ]
            .align_y(Alignment::Center)]
            .spacing(6);
            for item in flow.queue.iter().take(4) {
                let dot = match item.state {
                    FlowQueueState::Running => tokens.accent,
                    FlowQueueState::Waiting => tokens.fg4,
                    FlowQueueState::Stopped => tokens.warning,
                    FlowQueueState::Unknown => tokens.fg4,
                };
                q_col = q_col.push(
                    row![
                        container(Space::new(6, 6)).style(theme::status_dot(dot, 6.0)),
                        text(truncate_chars(&item.text, 34))
                            .size(12)
                            .font(tokens.font_regular())
                            .color(tokens.text_secondary)
                            .wrapping(Wrapping::None),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );
            }
            sections = sections
                .push(horizontal_rule(1).style(theme::hairline_rule))
                .push(section(q_col.into()));
        }

        sections.into()
    }

    fn view_flow_attention_card(&self, item: &FlowAttentionItem) -> Element<'_, Message> {
        let tokens = self.active_tokens;

        // Match live pending hook asks so 1-click Approve/Deny resolves directly.
        if matches!(
            item.kind,
            FlowAttentionKind::Approval | FlowAttentionKind::Question | FlowAttentionKind::Plan
        ) {
            if let Some(pending) = self
                .approvals
                .pending
                .iter()
                .find(|p| p.id.to_string() == item.id)
            {
                let kind = self.session_active_agent(pending.session);
                let wants = agent_hooks::wants(&pending.ask);
                let subtitle = kind.map(short_provider_name).unwrap_or("Agent").to_string();
                let header = row![
                    brand_badge(kind, tokens),
                    column![
                        text(truncate_chars(&item.title, 26))
                            .size(13)
                            .font(tokens.font_semibold())
                            .color(tokens.text_primary)
                            .wrapping(Wrapping::None),
                        text(truncate_chars(&format!("{subtitle} · {wants}"), 30))
                            .size(11)
                            .font(tokens.font_regular())
                            .color(tokens.text_muted)
                            .wrapping(Wrapping::None),
                    ]
                    .spacing(1)
                    .width(Length::Fill),
                ]
                .spacing(9)
                .align_y(Alignment::Center);

                // Same body as the corner card: the whole request, and no approval when it
                // does not fit.
                let body = self.ask_body(pending, ASK_LINE_CHARS);

                return container(column![header, body].spacing(9))
                    .padding(12)
                    .width(Length::Fill)
                    .style(theme::flow_ask_card)
                    .into();
            }
        }

        // Non-hook attention items: RunPlan, BlockedNode, WaitingAgent.
        let (subtitle, actions): (&str, Element<'_, Message>) = match item.kind {
            FlowAttentionKind::RunPlan => (
                from_english("Plan awaiting review"),
                row![
                    button(
                        container(
                            text(from_english("Discard"))
                                .size(12)
                                .font(tokens.font_medium()),
                        )
                        .width(Length::Fill)
                        .center_x(Length::Fill),
                    )
                    .width(Length::Fill)
                    .padding([6, 10])
                    .style(theme::secondary_button)
                    .on_press(Message::OrchestratorStop),
                    button(
                        container(
                            text(from_english("Run"))
                                .size(12)
                                .font(tokens.font_semibold()),
                        )
                        .width(Length::Fill)
                        .center_x(Length::Fill),
                    )
                    .width(Length::Fill)
                    .padding([6, 10])
                    .style(theme::primary_button)
                    .on_press(Message::OrchestratorConfirm),
                ]
                .spacing(6)
                .into(),
            ),
            FlowAttentionKind::BlockedNode => {
                let node_id = item.node_id.clone();
                (
                    from_english("Step blocked"),
                    button(
                        container(
                            text(from_english("Inspect step"))
                                .size(12)
                                .font(tokens.font_semibold()),
                        )
                        .width(Length::Fill)
                        .center_x(Length::Fill),
                    )
                    .width(Length::Fill)
                    .padding([6, 10])
                    .style(theme::primary_button)
                    .on_press_maybe(node_id.map(Message::OrchestratorSelect))
                    .into(),
                )
            }
            _ => {
                let sid = item
                    .session_id
                    .as_deref()
                    .and_then(|s| s.parse::<SessionId>().ok());
                (
                    from_english("Waiting for reply"),
                    button(
                        container(
                            text(from_english("Open session"))
                                .size(12)
                                .font(tokens.font_semibold()),
                        )
                        .width(Length::Fill)
                        .center_x(Length::Fill),
                    )
                    .width(Length::Fill)
                    .padding([6, 10])
                    .style(theme::primary_button)
                    .on_press_maybe(sid.map(Message::FlowFocusSession))
                    .into(),
                )
            }
        };

        let mut card = column![row![
            brand_badge(None, tokens),
            column![
                text(truncate_chars(&item.title, 26))
                    .size(13)
                    .font(tokens.font_semibold())
                    .color(tokens.text_primary)
                    .wrapping(Wrapping::None),
                text(subtitle)
                    .size(11)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
            ]
            .spacing(1)
            .width(Length::Fill),
        ]
        .spacing(9)
        .align_y(Alignment::Center)]
        .spacing(9);

        if !item.detail.is_empty() {
            card = card.push(
                container(
                    text(truncate_chars(&item.detail, 120))
                        .size(12)
                        .font(crate::terminal::FONT_REGULAR)
                        .color(tokens.text_primary),
                )
                .padding([7, 9])
                .width(Length::Fill)
                .style(theme::flow_code_box),
            );
        }
        card = card.push(actions);

        container(card)
            .padding(12)
            .width(Length::Fill)
            .style(theme::flow_ask_card)
            .into()
    }

    fn view_flow_cache_section(&self, flow: &FlowView, now_ms: u64) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let Some((agent, metrics)) = primary_cache_session(&flow.agents, now_ms) else {
            return column![
                row![
                    text(from_english("Claude Prompt Cache"))
                        .size(12)
                        .font(tokens.font_medium())
                        .color(tokens.text_muted),
                    horizontal_space(),
                    text(from_english("idle"))
                        .size(12)
                        .font(tokens.font_medium())
                        .color(tokens.text_muted),
                ]
                .align_y(Alignment::Center),
                text("--")
                    .size(22)
                    .font(tokens.font_semibold())
                    .color(tokens.text_muted),
                progress_bar(0.0, tokens.fg4),
                text(from_english(
                    "Open a Claude session to track prompt cache warmth and TTL.",
                ))
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            ]
            .spacing(8)
            .into();
        };

        let ttl_secs = metrics.cache_ttl_secs.unwrap_or(300).max(1) as u64;
        let countdown = metrics
            .cache_expires_at_ms
            .and_then(|exp| format_countdown(exp, now_ms));

        let (pill_label, pill_color, big_text, fraction) = match countdown {
            Some((rem, label)) if rem <= CACHE_COOLING_SECS => (
                from_english("cooling"),
                tokens.warning,
                label,
                rem as f32 / ttl_secs as f32,
            ),
            Some((rem, label)) => (
                from_english("warm"),
                tokens.success,
                label,
                rem as f32 / ttl_secs as f32,
            ),
            None => (
                from_english("cold"),
                tokens.text_muted,
                from_english("Cold").to_string(),
                0.0,
            ),
        };

        let detail = if metrics.cached_tokens > 0 {
            format!(
                "{} · {} cached tokens. {}",
                truncate_chars(&agent.title, 18),
                agent_usage::compact_count(metrics.cached_tokens),
                from_english(
                    "Replying before it hits zero reuses the context you already paid for."
                )
            )
        } else {
            from_english("Replying before it hits zero reuses the context you already paid for.")
                .to_string()
        };

        column![
            row![
                text(from_english("Claude Prompt Cache"))
                    .size(12)
                    .font(tokens.font_medium())
                    .color(tokens.text_muted),
                horizontal_space(),
                row![
                    container(Space::new(6, 6)).style(theme::status_dot(pill_color, 6.0)),
                    text(pill_label)
                        .size(12)
                        .font(tokens.font_medium())
                        .color(pill_color),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            ]
            .align_y(Alignment::Center),
            text(big_text)
                .size(22)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
            progress_bar(
                fraction,
                if pill_color == tokens.warning {
                    tokens.warning
                } else {
                    tokens.accent
                }
            ),
            text(detail)
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
        ]
        .spacing(8)
        .into()
    }

    fn view_flow_context_section(&self, flow: &FlowView) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let Some((agent, metrics)) = highest_context_session(&flow.agents) else {
            return column![
                row![
                    text(from_english("Context Health"))
                        .size(12)
                        .font(tokens.font_medium())
                        .color(tokens.text_muted),
                    horizontal_space(),
                    text(from_english("idle"))
                        .size(12)
                        .font(tokens.font_medium())
                        .color(tokens.text_muted),
                ]
                .align_y(Alignment::Center),
                text("--")
                    .size(22)
                    .font(tokens.font_semibold())
                    .color(tokens.text_muted),
                progress_bar(0.0, tokens.fg4),
                text(from_english(
                    "Context window usage appears once an agent replies.",
                ))
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            ]
            .spacing(8)
            .into();
        };

        let pct = metrics.context_percent.unwrap_or(0);
        let (pill_label, pill_color, bar_color) = match metrics.context_alert {
            Some(ContextAlertLevel::Critical) => {
                (from_english("critical"), tokens.danger, tokens.danger)
            }
            Some(ContextAlertLevel::Advisory) => {
                (from_english("advisory"), tokens.warning, tokens.warning)
            }
            _ => (from_english("light"), tokens.success, tokens.success),
        };

        let sid = agent.session_id.parse::<SessionId>().ok();
        let kind = agent.agent_kind.as_deref().and_then(AgentKind::from_id);
        let can_compact = sid.is_some() && !matches!(kind, Some(AgentKind::Agy));

        let usage_detail = if metrics.context_limit > 0 {
            format!(
                "{} · {} / {} tokens",
                truncate_chars(&agent.title, 18),
                agent_usage::compact_count(metrics.context_tokens),
                agent_usage::compact_count(metrics.context_limit),
            )
        } else {
            truncate_chars(&agent.title, 26)
        };

        let mut actions = row![].spacing(6);
        if let Some(sid) = sid {
            if can_compact {
                actions = actions.push(
                    button(
                        text(from_english("Compact"))
                            .size(12)
                            .font(tokens.font_medium()),
                    )
                    .padding([5, 10])
                    .style(theme::secondary_button)
                    .on_press(Message::ContextGuard(
                        context_guard::Msg::CompactSession(sid),
                    )),
                );
            }
            actions = actions.push(
                button(
                    text(from_english("Continue clean"))
                        .size(12)
                        .font(tokens.font_medium()),
                )
                .padding([5, 10])
                .style(theme::secondary_button)
                .on_press(Message::ContextGuard(
                    context_guard::Msg::ContinueClean(sid),
                )),
            );
        }

        column![
            row![
                text(from_english("Context Health"))
                    .size(12)
                    .font(tokens.font_medium())
                    .color(tokens.text_muted),
                horizontal_space(),
                text(pill_label)
                    .size(12)
                    .font(tokens.font_medium())
                    .color(pill_color),
            ]
            .align_y(Alignment::Center),
            row![
                text(format!("{pct}%"))
                    .size(22)
                    .font(tokens.font_semibold())
                    .color(tokens.text_primary),
                text(from_english("of window"))
                    .size(12)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
            ]
            .spacing(6)
            .align_y(Alignment::End),
            progress_bar(pct as f32 / 100.0, bar_color),
            text(usage_detail)
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.text_muted),
            actions,
        ]
        .spacing(8)
        .into()
    }

    fn view_flow_spend_section(
        &self,
        flow: &FlowView,
        now_utc: DateTime<Utc>,
    ) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let orch = &self.orchestrator;
        let today = today_spend_usd(&self.usage_history, now_utc);
        let run_cost = orch.displayed_summary().map_or(0, |r| r.cost_micros);

        let mut col = column![
            row![
                text(from_english("Spend & Usage"))
                    .size(12)
                    .font(tokens.font_medium())
                    .color(tokens.text_muted),
                horizontal_space(),
                button(
                    text(from_english("Report"))
                        .size(11)
                        .font(tokens.font_medium())
                        .color(tokens.accent),
                )
                .padding([2, 6])
                .style(theme::chrome_ghost_button)
                .on_press(Message::CostsOpen),
            ]
            .align_y(Alignment::Center),
            row![
                text(format!("${today:.2}"))
                    .size(22)
                    .font(tokens.font_semibold())
                    .color(tokens.text_primary),
                text(from_english("today"))
                    .size(12)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
            ]
            .spacing(6)
            .align_y(Alignment::End),
        ]
        .spacing(8);

        if run_cost > 0 {
            col = col.push(
                row![
                    text(from_english("This Flow"))
                        .size(12)
                        .font(tokens.font_regular())
                        .color(tokens.text_secondary)
                        .width(Length::Fixed(78.0)),
                    progress_bar(1.0, tokens.accent),
                    text(format_cost_micros(run_cost))
                        .size(12)
                        .font(crate::terminal::FONT_REGULAR)
                        .color(tokens.text_secondary),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }

        // Advisor role comparison when the current run uses Advisor mode.
        if orch.is_advisor() {
            let (used, limit) = orch.advisor_budget();
            col = col.push(
                text(format!(
                    "{}: {used} {} {limit}",
                    from_english("Advisor calls"),
                    from_english("of")
                ))
                .size(12)
                .font(tokens.font_regular())
                .color(tokens.text_secondary),
            );
            let exec_usd = orch.usage_for(Role::Executor).cost_usd.unwrap_or(0.0);
            let adv_usd = orch.usage_for(Role::Advisor).cost_usd.unwrap_or(0.0);
            let peak = exec_usd.max(adv_usd).max(0.0001);
            for (label, usd, color) in [
                (from_english("Executor"), exec_usd, tokens.accent),
                (from_english("Advisor"), adv_usd, tokens.fg4),
            ] {
                col = col.push(
                    row![
                        text(label)
                            .size(12)
                            .font(tokens.font_regular())
                            .color(tokens.text_secondary)
                            .width(Length::Fixed(78.0)),
                        progress_bar((usd / peak) as f32, color),
                        text(format!("${usd:.2}"))
                            .size(12)
                            .font(crate::terminal::FONT_REGULAR)
                            .color(tokens.text_secondary),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );
            }
        } else {
            // Show per-agent cost bars for open agents that report cost.
            let mut priced: Vec<(&str, u64)> = flow
                .agents
                .iter()
                .filter_map(|a| {
                    let cost = a.metrics.as_ref()?.cost_micros;
                    (cost > 0).then_some((a.title.as_str(), cost))
                })
                .collect();
            priced.sort_by_key(|(_, cost)| std::cmp::Reverse(*cost));
            if let Some(&(_, max_cost)) = priced.first() {
                for (title, cost) in priced.into_iter().take(3) {
                    col = col.push(
                        row![
                            text(truncate_chars(title, 11))
                                .size(12)
                                .font(tokens.font_regular())
                                .color(tokens.text_secondary)
                                .width(Length::Fixed(78.0))
                                .wrapping(Wrapping::None),
                            progress_bar(cost as f32 / max_cost as f32, tokens.accent),
                            text(format_cost_micros(cost))
                                .size(12)
                                .font(crate::terminal::FONT_REGULAR)
                                .color(tokens.text_secondary),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    );
                }
            }
        }

        col = col.push(
            text(from_english(
                "Estimated from API pricing, not your invoice.",
            ))
            .size(12)
            .font(tokens.font_regular())
            .color(tokens.text_muted),
        );

        col.into()
    }

    fn view_flow_step_inspector(&self, flow: &FlowView, now: Instant) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let orch = &self.orchestrator;

        if let Some(id) = orch
            .selected
            .as_deref()
            .filter(|id| orch.advisor_call(id).is_some())
        {
            return self.view_flow_advisor_step(id, now);
        }

        let (Some(run), Some(sub)) = (orch.selected_run(), orch.selected_subtask()) else {
            return container(
                column![
                    text(from_english("No step selected"))
                        .size(13)
                        .font(tokens.font_medium())
                        .color(tokens.text_secondary),
                    text(from_english(
                        "Click any node on the Flow graph to inspect its model, worktree, diff, and latest output.",
                    ))
                    .size(12)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
                ]
                .spacing(6),
            )
            .padding([18, 16])
            .width(Length::Fill)
            .into();
        };

        let kind = orch.subtask_agent_kind(&sub.id, sub.tier);
        let flow_node: Option<FlowNodeSummary> = orch
            .displayed_summary()
            .and_then(|s| s.nodes.into_iter().find(|n| n.id == sub.id));

        let kv = |k: &'static str, v: String, mono: bool| -> Element<'_, Message> {
            row![
                text(k)
                    .size(12)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted)
                    .width(Length::Fixed(84.0)),
                text(v)
                    .size(13)
                    .font(if mono {
                        crate::terminal::FONT_REGULAR
                    } else {
                        tokens.font_regular()
                    })
                    .color(tokens.text_primary),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into()
        };

        // Header section: brand badge + title + provider + status dot.
        let header = container(
            row![
                brand_badge(Some(kind), tokens),
                column![
                    text(run.title.clone())
                        .size(15)
                        .font(tokens.font_semibold())
                        .color(tokens.text_primary),
                    text(short_provider_name(kind))
                        .size(12)
                        .font(tokens.font_regular())
                        .color(tokens.text_muted),
                ]
                .spacing(2)
                .width(Length::Fill),
                container(Space::new(7, 7))
                    .style(theme::status_dot(state_color(run.state, &tokens), 7.0)),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding([14, 16])
        .width(Length::Fill);

        let mut sections =
            column![header, horizontal_rule(1).style(theme::hairline_rule)].width(Length::Fill);

        // Attention callout if this node is blocked in `FlowView.attention`.
        if let Some(att) = flow
            .attention
            .iter()
            .find(|a| a.node_id.as_deref() == Some(sub.id.as_str()))
        {
            sections = sections
                .push(
                    container(self.view_flow_attention_card(att))
                        .padding([12, 16])
                        .width(Length::Fill),
                )
                .push(horizontal_rule(1).style(theme::hairline_rule));
        }

        // Key-value details section.
        let mut status = tr(run.state.display_name()).to_string();
        if let Some(code) = run.exit_code {
            status.push_str(&format!(" (exit {code})"));
        }
        let duration = run
            .elapsed(now)
            .map_or("-".to_string(), orbit_core::format_duration);

        let editable =
            orch.phase == Phase::Review && orch.cfg.as_ref().is_some_and(|c| c.manual.is_some());

        let mut details = column![kv(from_english("Status"), status, false)].spacing(8);
        if editable {
            let cfg = orch.cfg.as_ref();
            let (resolved_kind, model) = cfg.map_or(
                (
                    AgentKind::Claude,
                    orbit_core::model_for(AgentKind::Claude, sub.tier),
                ),
                |c| c.resolve_model(&sub.id, sub.tier),
            );
            let sid = sub.id.clone();
            let sid2 = sub.id.clone();
            let label = |k: &'static str| {
                text(k)
                    .size(12)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted)
                    .width(Length::Fixed(84.0))
            };
            let provider_pick = pick_list(
                self.manual_provider_picks(),
                Some(ProviderPick {
                    kind: resolved_kind,
                }),
                move |p| Message::OrchestratorOverrideProvider(sid.clone(), p),
            )
            .text_size(12)
            .padding([5, 8])
            .width(Length::Fill)
            .style(theme::settings_pick_list);
            let model_pick = pick_list(
                orbit_core::model_options(resolved_kind),
                Some(model),
                move |m| Message::OrchestratorOverrideModel(sid2.clone(), m),
            )
            .text_size(12)
            .padding([5, 8])
            .width(Length::Fill)
            .style(theme::settings_pick_list);
            details = details
                .push(row![label(from_english("Agent")), provider_pick].align_y(Alignment::Center))
                .push(row![label(from_english("Model")), model_pick].align_y(Alignment::Center));
            if orch
                .cfg
                .as_ref()
                .and_then(|c| c.override_for(&sub.id))
                .is_some()
            {
                details = details.push(
                    button(
                        text(from_english("Restore profile default"))
                            .size(12)
                            .font(tokens.font_medium()),
                    )
                    .padding([5, 10])
                    .style(theme::sel_button)
                    .on_press(Message::OrchestratorOverrideClear(sub.id.clone())),
                );
            }
        } else {
            details = details
                .push(kv(
                    from_english("Agent"),
                    orch.subtask_provider_name(&sub.id, sub.tier),
                    false,
                ))
                .push(kv(
                    from_english("Model"),
                    orch.model_label(&sub.id, sub.tier),
                    true,
                ));
        }

        details = details
            .push(
                row![
                    text(from_english("Tier"))
                        .size(12)
                        .font(tokens.font_regular())
                        .color(tokens.text_muted)
                        .width(Length::Fixed(84.0)),
                    tier_bars(sub.tier, tokens),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .push(kv(
                from_english("Worktree"),
                if sub.changes_code {
                    from_english("isolated git worktree").to_string()
                } else {
                    from_english("main (read-only)").to_string()
                },
                true,
            ))
            .push(kv(from_english("Duration"), duration, true));

        if let Some(node) = &flow_node {
            if node.cost_micros > 0 {
                details = details.push(kv(
                    from_english("Cost"),
                    format_cost_micros(node.cost_micros),
                    true,
                ));
            }
            if node.files_changed > 0 || node.additions > 0 || node.deletions > 0 {
                details = details.push(kv(
                    from_english("Diff"),
                    format!(
                        "{} {} · +{} -{}",
                        node.files_changed,
                        if node.files_changed == 1 {
                            from_english("file")
                        } else {
                            from_english("files")
                        },
                        node.additions,
                        node.deletions
                    ),
                    true,
                ));
            }
            if let Some(commit) = &node.commit {
                details = details.push(kv(
                    from_english("Commit"),
                    commit.chars().take(10).collect(),
                    true,
                ));
            }
            if let Some(passed) = node.tests_passed {
                details = details.push(kv(
                    from_english("Tests"),
                    if passed {
                        from_english("Passed").to_string()
                    } else {
                        from_english("Failed").to_string()
                    },
                    false,
                ));
            }
            if let Some(verdict) = node.verdict {
                details = details.push(kv(
                    from_english("Verdict"),
                    verdict_label(verdict).to_string(),
                    false,
                ));
            }
        }

        if orch.is_advisor() {
            details = details.push(kv(
                from_english("Usage"),
                usage_label(orch.usage_of(&sub.id)),
                false,
            ));
        }

        let deps = orch.dependency_titles(&sub.id);
        if !deps.is_empty() {
            details = details.push(kv(from_english("Depends on"), deps.join(", "), false));
        }
        let attempts = orch.attempt_count(&sub.id);
        if attempts > 1 {
            details = details.push(kv(from_english("Attempts"), attempts.to_string(), false));
        }

        sections = sections
            .push(container(details).padding([14, 16]).width(Length::Fill))
            .push(horizontal_rule(1).style(theme::hairline_rule));

        // Why this model section.
        let reason = if orch.is_advisor() {
            from_english("Advisor mode: every step runs on the configured executor.").to_string()
        } else if sub.reason.trim().is_empty() {
            from_english("Tier {tier} set by the planner.")
                .replace("{tier}", tr(sub.tier.display_name()))
        } else {
            sub.reason.clone()
        };
        sections = sections
            .push(
                container(
                    column![
                        text(from_english("Why this model"))
                            .size(12)
                            .font(tokens.font_medium())
                            .color(tokens.text_muted),
                        text(reason)
                            .size(13)
                            .font(tokens.font_regular())
                            .color(tokens.text_secondary),
                    ]
                    .spacing(6),
                )
                .padding([14, 16])
                .width(Length::Fill),
            )
            .push(horizontal_rule(1).style(theme::hairline_rule));

        // Outcome summary (if reported by NodeOutcome).
        if let Some(summary) = flow_node
            .as_ref()
            .map(|n| n.summary.as_str())
            .filter(|s| !s.is_empty())
        {
            sections = sections
                .push(
                    container(
                        column![
                            text(from_english("Outcome"))
                                .size(12)
                                .font(tokens.font_medium())
                                .color(tokens.text_muted),
                            text(summary.to_string())
                                .size(12)
                                .font(tokens.font_regular())
                                .color(tokens.text_secondary),
                        ]
                        .spacing(6),
                    )
                    .padding([14, 16])
                    .width(Length::Fill),
                )
                .push(horizontal_rule(1).style(theme::hairline_rule));
        }

        // Latest output section.
        let tail = orbit_core::tail_lines(&run.output_tail, 16);
        sections = sections
            .push(
                container(
                    column![
                        text(from_english("Latest output"))
                            .size(12)
                            .font(tokens.font_medium())
                            .color(tokens.text_muted),
                        container(
                            text(if tail.is_empty() {
                                from_english("(no output yet)").to_string()
                            } else {
                                tail
                            })
                            .size(12)
                            .font(crate::terminal::FONT_REGULAR)
                            .color(tokens.text_secondary),
                        )
                        .padding([8, 10])
                        .width(Length::Fill)
                        .style(theme::flow_code_box),
                    ]
                    .spacing(6),
                )
                .padding([14, 16])
                .width(Length::Fill),
            )
            .push(horizontal_rule(1).style(theme::hairline_rule));

        // Footer actions (step stop/rerun + run-level stop/rerun/confirm).
        let mut actions_col = column![].spacing(8);
        if let Some(hint) = orch.skipped_hint(&sub.id) {
            actions_col = actions_col.push(
                text(hint)
                    .size(12)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
            );
        }
        if orch.can_stop_node(&sub.id) {
            actions_col = actions_col.push(
                button(
                    row![
                        icons::icon(Icon::Interrupt, 12.0, tokens.text_primary),
                        text(from_english("Stop step"))
                            .size(12)
                            .font(tokens.font_medium()),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([7, 12])
                .width(Length::Fill)
                .style(theme::secondary_button)
                .on_press(Message::OrchestratorStopNode(sub.id.clone())),
            );
        } else if orch.can_rerun_node(&sub.id) {
            actions_col = actions_col.push(
                button(
                    row![
                        icons::icon(Icon::Refresh, 12.0, tokens.text_primary),
                        text(from_english("Rerun step"))
                            .size(12)
                            .font(tokens.font_medium()),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([7, 12])
                .width(Length::Fill)
                .style(theme::secondary_button)
                .on_press(Message::OrchestratorRerunNode(sub.id.clone())),
            );
        }
        actions_col = actions_col.push(self.view_orchestrator_footer());
        sections = sections.push(container(actions_col).padding([14, 16]).width(Length::Fill));

        sections.into()
    }

    fn view_flow_advisor_step(&self, id: &str, now: Instant) -> Element<'_, Message> {
        let tokens = self.active_tokens;
        let orch = &self.orchestrator;
        let Some(call) = orch.advisor_call(id) else {
            return Space::new(0, 0).into();
        };

        let header = container(
            row![
                brand_badge(Some(call.kind), tokens),
                column![
                    text(from_english("Advisor"))
                        .size(15)
                        .font(tokens.font_semibold())
                        .color(tokens.text_primary),
                    text(tr(call.point.display_name()))
                        .size(12)
                        .font(tokens.font_regular())
                        .color(tokens.text_muted),
                ]
                .spacing(2)
                .width(Length::Fill),
                container(Space::new(7, 7))
                    .style(theme::status_dot(state_color(call.state, &tokens), 7.0)),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .padding([14, 16])
        .width(Length::Fill);

        let mut details = column![
            self.orchestrator_kv(
                from_english("Status"),
                tr(call.state.display_name()).to_string(),
                false,
            ),
            self.orchestrator_kv(
                from_english("Agent"),
                call.kind.display_name().to_string(),
                false,
            ),
            self.orchestrator_kv(from_english("Model"), call.model.clone(), true),
            self.orchestrator_kv(
                from_english("Duration"),
                call.elapsed(now)
                    .map_or("-".to_string(), orbit_core::format_duration),
                true,
            ),
            self.orchestrator_kv(from_english("Usage"), usage_label(orch.usage_of(id)), false,),
        ]
        .spacing(8);

        if let Some(title) = call.subtask.as_deref().and_then(|sid| {
            orch.runs
                .iter()
                .find(|r| r.id == sid)
                .map(|r| r.title.clone())
        }) {
            details = details.push(self.orchestrator_kv(from_english("Step"), title, false));
        }

        let mut sections = column![
            header,
            horizontal_rule(1).style(theme::hairline_rule),
            container(details).padding([14, 16]).width(Length::Fill),
            horizontal_rule(1).style(theme::hairline_rule),
        ]
        .width(Length::Fill);

        if let Some(outcome) = &call.outcome {
            sections = sections
                .push(
                    container(
                        column![
                            text(from_english("Result"))
                                .size(12)
                                .font(tokens.font_medium())
                                .color(tokens.text_muted),
                            text(outcome.clone())
                                .size(13)
                                .font(tokens.font_regular())
                                .color(tokens.text_secondary),
                        ]
                        .spacing(6),
                    )
                    .padding([14, 16])
                    .width(Length::Fill),
                )
                .push(horizontal_rule(1).style(theme::hairline_rule));
        }

        let tail = orbit_core::tail_lines(&call.output_tail, 16);
        sections = sections
            .push(
                container(
                    column![
                        text(from_english("Latest output"))
                            .size(12)
                            .font(tokens.font_medium())
                            .color(tokens.text_muted),
                        container(
                            text(if tail.is_empty() {
                                from_english("(no output yet)").to_string()
                            } else {
                                tail
                            })
                            .size(12)
                            .font(crate::terminal::FONT_REGULAR)
                            .color(tokens.text_secondary),
                        )
                        .padding([8, 10])
                        .width(Length::Fill)
                        .style(theme::flow_code_box),
                    ]
                    .spacing(6),
                )
                .padding([14, 16])
                .width(Length::Fill),
            )
            .push(horizontal_rule(1).style(theme::hairline_rule))
            .push(
                container(self.view_orchestrator_footer())
                    .padding([14, 16])
                    .width(Length::Fill),
            );

        sections.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_core::flow::{FlowAgentSummary, FlowAttentionItem, FlowRunSummary, SessionMetrics};

    fn sample_agent(
        id: &str,
        kind: Option<&str>,
        metrics: Option<SessionMetrics>,
    ) -> FlowAgentSummary {
        FlowAgentSummary {
            session_id: id.to_string(),
            workspace_id: "ws-1".to_string(),
            title: format!("agent-{id}"),
            agent_kind: kind.map(str::to_string),
            status: RemoteAgentStatus::Running,
            finished: false,
            metrics,
        }
    }

    #[test]
    fn narrow_panes_drop_the_inspector_and_stack_the_controls() {
        assert_eq!(inspector_width(1220.0), Some(INSPECTOR_WIDTH));
        assert_eq!(inspector_width(900.0), Some(INSPECTOR_NARROW_WIDTH));
        // Minimum window, and 1024 wide with the history drawer open.
        assert_eq!(inspector_width(780.0), None);
        assert_eq!(inspector_width(715.0), None);
        let narrow = cockpit_fit(531.0);
        assert!(!narrow.one_line_header && !narrow.one_line_presets && !narrow.mode_hint);
        let wide = cockpit_fit(903.0);
        assert!(wide.one_line_header && wide.one_line_presets && wide.mode_hint);
    }

    #[test]
    fn flow_opens_by_default_only_on_new_installs() {
        assert!(should_open_flow_on_startup(true));
        assert!(!should_open_flow_on_startup(false));
    }

    #[test]
    fn format_countdown_renders_seconds_minutes_and_hours() {
        assert_eq!(format_countdown(1000, 1000), None);
        assert_eq!(format_countdown(999, 1000), None);
        assert_eq!(format_countdown(45_000, 0), Some((45, "45s".to_string())));
        assert_eq!(
            format_countdown(258_000, 0),
            Some((258, "4m18s".to_string()))
        );
        assert_eq!(
            format_countdown(3_900_000, 0),
            Some((3900, "1h05m".to_string()))
        );
    }

    #[test]
    fn primary_cache_session_picks_the_warm_claude_cache_and_ignores_others() {
        let now_ms = 1_000_000;
        let cold_claude = sample_agent(
            "1",
            Some("claude"),
            Some(SessionMetrics {
                cache_ttl_secs: Some(300),
                cache_warm: false,
                cache_expires_at_ms: Some(now_ms - 5_000),
                cached_tokens: 90_000,
                ..SessionMetrics::default()
            }),
        );
        let warm_codex = sample_agent(
            "2",
            Some("codex"),
            Some(SessionMetrics {
                cache_ttl_secs: Some(300),
                cache_warm: true,
                cache_expires_at_ms: Some(now_ms + 120_000),
                cached_tokens: 10_000,
                ..SessionMetrics::default()
            }),
        );
        let warm_claude = sample_agent(
            "3",
            Some("claude"),
            Some(SessionMetrics {
                cache_ttl_secs: Some(300),
                cache_warm: true,
                cache_expires_at_ms: Some(now_ms + 180_000),
                cached_tokens: 50_000,
                ..SessionMetrics::default()
            }),
        );

        let agents = vec![cold_claude, warm_codex, warm_claude];
        let picked = primary_cache_session(&agents, now_ms).expect("cache session");
        assert_eq!(picked.0.session_id, "3");
    }

    #[test]
    fn highest_context_session_picks_largest_context_percent() {
        let low = sample_agent(
            "1",
            Some("claude"),
            Some(SessionMetrics {
                context_percent: Some(22),
                context_tokens: 44_000,
                context_limit: 200_000,
                ..SessionMetrics::default()
            }),
        );
        let high = sample_agent(
            "2",
            Some("claude"),
            Some(SessionMetrics {
                context_percent: Some(68),
                context_tokens: 136_000,
                context_limit: 200_000,
                context_alert: Some(ContextAlertLevel::Advisory),
                ..SessionMetrics::default()
            }),
        );
        let agents = vec![low, high];
        let picked = highest_context_session(&agents).expect("context session");
        assert_eq!(picked.0.session_id, "2");
        assert_eq!(picked.1.context_percent, Some(68));
    }

    #[test]
    fn flow_rail_badge_prioritizes_attention_over_active_run() {
        let tokens = crate::theme::DARK;
        let mut view = FlowView::default();
        assert_eq!(flow_rail_badge(&view, &tokens), None);

        view.runs.push(FlowRunSummary {
            id: "r1".into(),
            status: FlowRunStatus::Running,
            ..FlowRunSummary::default()
        });
        assert_eq!(flow_rail_badge(&view, &tokens), Some(tokens.accent));

        view.attention.push(FlowAttentionItem {
            id: "a1".into(),
            kind: FlowAttentionKind::Approval,
            ..FlowAttentionItem::default()
        });
        assert_eq!(flow_rail_badge(&view, &tokens), Some(tokens.warning));
    }
}
