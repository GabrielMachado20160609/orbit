//! Desktop Activity Insights panel (E9) and shared Usage & Activity overlay shell.
//!
//! Renders the tabbed overlay hosting both **Activity** and **Costs** without growing
//! `costs_panel.rs`. Data is loaded off the UI thread via `ActivityHandle::snapshot()` and
//! cached inside [`ActivityPanel`] so `view()` never runs disk I/O or store aggregation.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

use chrono::{Datelike, Days, Months, NaiveDate};
use iced::widget::{
    button, canvas::Canvas, column, container, horizontal_rule, horizontal_space, pick_list, row,
    scrollable, text,
};
use iced::{Alignment, Border, Color, Element, Font, Length, Padding, Size};
use orbit_core::activity_metrics::{
    ActivityStore, DailyRange, DayStats, Insights, Metric, ProjectKey, Query,
};

use crate::activity_charts::{
    format_cost_micros, format_day_label, format_grouped, format_metric_exact, format_short_date,
    level_color, month_name, Bar, BarsCanvas, HeatmapCanvas,
};
use crate::i18n::{self, from_english, Language};
use crate::icons::{self, Icon};
use crate::theme::{self, ThemeTokens};

/// Maximum characters shown in the project picker label before appending an ellipsis.
const MAX_PROJECT_LABEL_CHARS: usize = 24;
/// Fixed width of the project picker control so long project names never clip sibling controls.
const PROJECT_PICKER_WIDTH: f32 = 196.0;
/// Window width below which KPIs switch to a 2x2 grid and toolbars stack/wrap.
const NARROW_WINDOW_WIDTH: f32 = 880.0;

/// Active tab inside the Usage & Activity overlay.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum UsageTab {
    #[default]
    Costs,
    Activity,
}

/// Wrapper for `pick_list` project selection (`None` = All Workspaces).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectChoice {
    pub key: Option<ProjectKey>,
    pub label: String,
}

impl fmt::Display for ProjectChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

/// Truncates a project display label to `max_chars` characters with an ellipsis so long
/// workspace names stay compact inside the picker button and menu.
pub fn truncate_project_label(name: &str, max_chars: usize) -> String {
    let count = name.chars().count();
    if count <= max_chars || max_chars < 2 {
        return name.to_string();
    }
    let kept: String = name.chars().take(max_chars - 1).collect();
    format!("{}…", kept.trim_end())
}

#[derive(Debug, Clone)]
pub enum Msg {
    Close,
    SelectTab(UsageTab),
    Refresh,
    Loaded {
        store: Option<ActivityStore>,
        today: NaiveDate,
        generation: u64,
    },
    SelectMetric(Metric),
    SelectProject(ProjectChoice),
    HoverDay(Option<usize>),
    SelectDay(usize),
    SelectRange(DailyRange),
    HoverDaily(Option<usize>),
    HoverMonth(Option<usize>),
    Export(ExportFormat),
    /// The export finished: `None` when the save dialog was cancelled.
    Exported(Option<Result<PathBuf, String>>),
    AskClear,
    CancelClear,
    ConfirmClear,
}

/// File format of an activity export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Csv,
    Json,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
        }
    }

    /// The whole record (every workspace) in this format.
    pub fn render(self, store: &ActivityStore) -> Result<String, String> {
        match self {
            Self::Csv => Ok(store.export_csv()),
            Self::Json => store.export_json().map_err(|err| err.to_string()),
        }
    }
}

/// Side effect requested by [`ActivityPanel::update`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    None,
    Closed,
    /// Load a fresh snapshot from the activity recorder off the UI thread.
    Load(u64),
    Export(ExportFormat),
    /// Erase the recorded activity, then load the emptied store.
    Clear(u64),
}

/// State for the Activity tab and shared overlay tab switcher.
#[derive(Debug, Clone)]
pub struct ActivityPanel {
    pub tab: UsageTab,
    loading: bool,
    error: Option<String>,
    generation: u64,
    store: Option<ActivityStore>,
    today: Option<NaiveDate>,
    metric: Metric,
    project: Option<ProjectKey>,
    insights: Option<Insights>,
    /// Per-day full breakdown parallel to `insights.heatmap.values`.
    day_details: Vec<DayStats>,
    hovered_day: Option<usize>,
    selected_day: Option<usize>,
    range: DailyRange,
    hovered_daily: Option<usize>,
    hovered_month: Option<usize>,
    /// Incremented whenever heatmap data changes so the canvas cache invalidates cleanly.
    heatmap_version: u64,
    confirm_clear: bool,
    /// Result of the last export, shown next to the buttons.
    notice: Option<String>,
}

impl Default for ActivityPanel {
    fn default() -> Self {
        Self {
            tab: UsageTab::Costs,
            loading: false,
            error: None,
            generation: 0,
            store: None,
            today: None,
            metric: Metric::Contributions,
            project: None,
            insights: None,
            day_details: Vec::new(),
            hovered_day: None,
            selected_day: None,
            range: DailyRange::D30,
            hovered_daily: None,
            hovered_month: None,
            heatmap_version: 0,
            confirm_clear: false,
            notice: None,
        }
    }
}

impl ActivityPanel {
    /// Switches to the Costs tab (used by `Command::ShowCosts` and status bar click).
    pub fn open_costs(&mut self) {
        self.tab = UsageTab::Costs;
    }

    /// Switches to the Activity tab and returns the load generation to fetch off the UI thread.
    pub fn open_activity(&mut self) -> u64 {
        self.tab = UsageTab::Activity;
        self.confirm_clear = false;
        self.notice = None;
        self.begin_load()
    }

    fn begin_load(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.loading = true;
        self.error = None;
        self.generation
    }

    pub fn update(&mut self, msg: Msg) -> Outcome {
        match msg {
            Msg::Close => {
                self.confirm_clear = false;
                self.notice = None;
                Outcome::Closed
            }
            Msg::Export(format) => {
                self.notice = None;
                Outcome::Export(format)
            }
            Msg::Exported(result) => {
                self.notice = result.map(|result| match result {
                    Ok(path) => format!("{} {}", from_english("Exported to"), path.display()),
                    Err(err) => format!("{} {err}", from_english("Could not export activity:")),
                });
                Outcome::None
            }
            Msg::AskClear => {
                self.confirm_clear = true;
                self.notice = None;
                Outcome::None
            }
            Msg::CancelClear => {
                self.confirm_clear = false;
                Outcome::None
            }
            Msg::ConfirmClear => {
                if !std::mem::take(&mut self.confirm_clear) {
                    return Outcome::None;
                }
                // Drop what is on screen so the cleared data never lingers during the reload.
                self.store = None;
                self.insights = None;
                self.day_details.clear();
                self.project = None;
                self.selected_day = None;
                self.hovered_day = None;
                Outcome::Clear(self.begin_load())
            }
            Msg::SelectTab(tab) => {
                let entering = tab == UsageTab::Activity && self.tab != UsageTab::Activity;
                self.tab = tab;
                self.confirm_clear = false;
                // Always refresh when entering Activity so Today and recent counts never go stale
                // while keeping the previous snapshot visible until the new load finishes.
                if tab == UsageTab::Activity
                    && (entering || (self.store.is_none() && !self.loading))
                {
                    Outcome::Load(self.begin_load())
                } else {
                    Outcome::None
                }
            }
            Msg::Refresh => Outcome::Load(self.begin_load()),
            Msg::Loaded {
                store,
                today,
                generation,
            } => {
                if generation != self.generation {
                    return Outcome::None;
                }
                self.loading = false;
                match store {
                    Some(store) => {
                        self.error = None;
                        let day_changed = self.today != Some(today);
                        self.today = Some(today);
                        if day_changed {
                            self.selected_day = None;
                        }
                        if let Some(ref key) = self.project {
                            if !store.projects.contains_key(key) {
                                self.project = None;
                            }
                        }
                        self.store = Some(store);
                        self.recompute();
                    }
                    None => {
                        self.error =
                            Some(from_english("Could not load activity data.").to_string());
                    }
                }
                Outcome::None
            }
            Msg::SelectMetric(metric) => {
                if self.metric != metric {
                    self.metric = metric;
                    self.recompute();
                }
                Outcome::None
            }
            Msg::SelectProject(choice) => {
                if self.project != choice.key {
                    self.project = choice.key;
                    self.recompute();
                }
                Outcome::None
            }
            Msg::HoverDay(day) => {
                self.hovered_day = day;
                Outcome::None
            }
            Msg::SelectDay(day) => {
                self.selected_day = Some(day);
                Outcome::None
            }
            Msg::SelectRange(range) => {
                // The snapshot always holds 30 days; 14d shows its tail, so no recompute.
                self.range = range;
                self.hovered_daily = None;
                Outcome::None
            }
            Msg::HoverDaily(bar) => {
                self.hovered_daily = bar;
                Outcome::None
            }
            Msg::HoverMonth(bar) => {
                self.hovered_month = bar;
                Outcome::None
            }
        }
    }

    fn recompute(&mut self) {
        let (Some(store), Some(today)) = (&self.store, self.today) else {
            self.insights = None;
            self.day_details.clear();
            return;
        };
        let query = Query {
            today,
            project: self.project.clone(),
            metric: self.metric,
            daily: DailyRange::D30,
        };
        let insights = store.insights(&query);
        self.day_details =
            build_day_details(store, self.project.as_ref(), insights.heatmap.start, today);
        let len = insights.heatmap.values.len();
        self.selected_day = match self.selected_day {
            Some(idx) if idx < len => Some(idx),
            _ => len.checked_sub(1),
        };
        if self.hovered_day.is_some_and(|idx| idx >= len) {
            self.hovered_day = None;
        }
        self.insights = Some(insights);
        self.heatmap_version = self.heatmap_version.wrapping_add(1);
    }

    /// Whether the record holds anything, in any workspace.
    fn has_records(&self) -> bool {
        self.store
            .as_ref()
            .is_some_and(|store| !store.open.is_empty() || !store.frozen.is_empty())
    }

    /// Sorted list of selectable projects, starting with "All Workspaces".
    fn project_choices(&self) -> Vec<ProjectChoice> {
        let mut choices = vec![ProjectChoice {
            key: None,
            label: from_english("All Workspaces").to_string(),
        }];
        if let Some(store) = &self.store {
            let mut entries: Vec<(ProjectKey, String)> = store
                .projects
                .iter()
                .map(|(k, name)| (k.clone(), name.clone()))
                .collect();
            entries.sort_by_key(|a| a.1.to_lowercase());
            for (key, name) in entries {
                choices.push(ProjectChoice {
                    key: Some(key),
                    label: truncate_project_label(&name, MAX_PROJECT_LABEL_CHARS),
                });
            }
        }
        choices
    }

    fn selected_project_choice(&self, choices: &[ProjectChoice]) -> ProjectChoice {
        choices
            .iter()
            .find(|c| c.key == self.project)
            .cloned()
            .unwrap_or_else(|| ProjectChoice {
                key: None,
                label: from_english("All Workspaces").to_string(),
            })
    }
}

/// Builds a dense per-day [`DayStats`] vector aligned with `heatmap.start..=today`.
fn build_day_details(
    store: &ActivityStore,
    project: Option<&ProjectKey>,
    start: NaiveDate,
    today: NaiveDate,
) -> Vec<DayStats> {
    let mut by_day: BTreeMap<NaiveDate, DayStats> = BTreeMap::new();
    for ((day, proj), stats) in store.days() {
        if project.is_none_or(|wanted| *wanted == proj) {
            let entry = by_day.entry(day).or_default();
            entry.commits = entry.commits.saturating_add(stats.commits);
            entry.turns = entry.turns.saturating_add(stats.turns);
            entry.flow_nodes = entry.flow_nodes.saturating_add(stats.flow_nodes);
            entry.files = entry.files.saturating_add(stats.files);
            entry.added = entry.added.saturating_add(stats.added);
            entry.removed = entry.removed.saturating_add(stats.removed);
            entry.generated_lines = entry.generated_lines.saturating_add(stats.generated_lines);
            entry.tokens = entry.tokens.saturating_add(stats.tokens);
            entry.cost_micros = entry.cost_micros.saturating_add(stats.cost_micros);
        }
    }
    start
        .iter_days()
        .take_while(|d| *d <= today)
        .map(|d| by_day.remove(&d).unwrap_or_default())
        .collect()
}

/// Summary KPIs computed from a 52-week [`Insights`] snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct ActivityKpis {
    pub today_value: u64,
    pub avg_30d: f64,
    pub total_30d: u64,
    pub delta_pct: Option<i64>,
    pub current_streak: u32,
    pub longest_streak: u32,
    pub best_value: u64,
    pub best_date: Option<NaiveDate>,
}

pub fn compute_kpis(insights: &Insights) -> ActivityKpis {
    let vals = &insights.heatmap.values;
    let n = vals.len();
    let today_value = vals.last().copied().unwrap_or(0);
    let last_30_start = n.saturating_sub(30);
    let total_30d: u64 = vals[last_30_start..].iter().copied().sum();
    let avg_30d = total_30d as f64 / 30.0;

    let prev_30_start = n.saturating_sub(60);
    let prev_30d: u64 = if prev_30_start < last_30_start {
        vals[prev_30_start..last_30_start].iter().copied().sum()
    } else {
        0
    };
    let delta_pct = if prev_30d > 0 {
        let diff = total_30d as f64 - prev_30d as f64;
        Some(((diff / prev_30d as f64) * 100.0).round() as i64)
    } else {
        None
    };

    let mut best_value = 0u64;
    let mut best_index: Option<usize> = None;
    for (idx, &v) in vals.iter().enumerate() {
        if v > best_value {
            best_value = v;
            best_index = Some(idx);
        }
    }
    let best_date = best_index.and_then(|idx| {
        insights
            .heatmap
            .start
            .checked_add_days(Days::new(idx as u64))
    });

    ActivityKpis {
        today_value,
        avg_30d,
        total_30d,
        delta_pct,
        current_streak: insights.heatmap.current_streak,
        longest_streak: insights.heatmap.longest_streak,
        best_value,
        best_date,
    }
}

fn is_empty_insights(insights: &Insights) -> bool {
    let t = &insights.totals;
    insights.heatmap.active_days == 0
        && t.commits == 0
        && t.turns == 0
        && t.files == 0
        && t.added == 0
        && t.removed == 0
        && t.tokens == 0
        && t.cost_micros == 0
}

/// Renders the shared Usage & Activity overlay card, hosting both the **Activity** and **Costs**
/// tabs in one responsive modal surface.
#[allow(clippy::too_many_arguments)]
pub fn view_overlay<'a, M: Clone + 'a>(
    panel: &'a ActivityPanel,
    costs_body: Element<'a, M>,
    activity_enabled: bool,
    request_undo_enabled: bool,
    window_size: Size,
    tokens: ThemeTokens,
    mono: Font,
    map_activity: fn(Msg) -> M,
) -> Element<'a, M> {
    let narrow = window_size.width < NARROW_WINDOW_WIDTH;

    let tab_button = |label: &'static str, tab: UsageTab| {
        let active = panel.tab == tab;
        button(
            text(from_english(label))
                .size(12)
                .font(if active {
                    tokens.font_semibold()
                } else {
                    tokens.font_regular()
                })
                .color(if active {
                    tokens.text_primary
                } else {
                    tokens.text_secondary
                }),
        )
        .padding([5, 12])
        .style(theme::settings_segment_button(active))
        .on_press(map_activity(Msg::SelectTab(tab)))
    };

    let tab_switcher = container(
        row![
            tab_button("Activity", UsageTab::Activity),
            tab_button("Costs", UsageTab::Costs),
        ]
        .spacing(2),
    )
    .padding(2)
    .style(move |_: &iced::Theme| container::Style {
        background: Some(tokens.sel.into()),
        border: Border {
            radius: theme::radius::RAIL_BUTTON.into(),
            ..Border::default()
        },
        ..container::Style::default()
    });

    let mut controls = row![].spacing(4).align_y(Alignment::Center);
    if panel.tab == UsageTab::Activity {
        controls = controls.push(
            button(icons::icon(Icon::Refresh, 14.0, tokens.text_muted))
                .padding([6, 6])
                .style(theme::icon_ghost_button)
                .on_press_maybe((!panel.loading).then(|| map_activity(Msg::Refresh))),
        );
    }
    controls = controls.push(
        button(icons::icon(Icon::Close, 14.0, tokens.text_muted))
            .padding([6, 6])
            .style(theme::icon_ghost_button)
            .on_press(map_activity(Msg::Close)),
    );

    let header: Element<'a, M> = if window_size.width < 560.0 {
        column![
            row![
                text(from_english("Usage & Activity"))
                    .size(15)
                    .font(tokens.font_semibold())
                    .color(tokens.text_primary),
                horizontal_space(),
                controls,
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            tab_switcher,
        ]
        .spacing(8)
        .into()
    } else {
        row![
            text(from_english("Usage & Activity"))
                .size(15)
                .font(tokens.font_semibold())
                .color(tokens.text_primary),
            tab_switcher,
            horizontal_space(),
            controls,
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .into()
    };

    let content: Element<'a, M> = match panel.tab {
        UsageTab::Costs => costs_body,
        UsageTab::Activity => view_activity_body(
            panel,
            activity_enabled,
            request_undo_enabled,
            narrow,
            tokens,
            mono,
        )
        .map(map_activity),
    };

    let card_max_width = match panel.tab {
        UsageTab::Activity => 920.0,
        UsageTab::Costs => 760.0,
    };
    let card_max_height = (window_size.height - 96.0).clamp(320.0, 720.0);

    let scroll_content = container(content).padding(Padding {
        top: 0.0,
        right: 12.0,
        bottom: 2.0,
        left: 0.0,
    });
    let body = column![header, scrollable(scroll_content).height(Length::Shrink)].spacing(14);

    container(body)
        .padding(if narrow { 14 } else { 18 })
        .width(Length::Fill)
        .max_width(card_max_width)
        .max_height(card_max_height)
        .style(theme::palette_card)
        .into()
}

fn view_activity_body<'a>(
    panel: &'a ActivityPanel,
    activity_enabled: bool,
    request_undo_enabled: bool,
    narrow: bool,
    tokens: ThemeTokens,
    mono: Font,
) -> Element<'a, Msg> {
    let mut col = column![].spacing(14);

    // Toolbar: wrapping metric pills + fixed-width project selector so neither clips on narrow
    // windows or long workspace names.
    let metric_pill = |label: &'static str, metric: Metric| {
        let active = panel.metric == metric;
        button(
            text(from_english(label))
                .size(12)
                .font(if active {
                    tokens.font_semibold()
                } else {
                    tokens.font_regular()
                })
                .color(if active {
                    tokens.accent
                } else {
                    tokens.text_secondary
                }),
        )
        .padding([5, 12])
        .style(move |_: &iced::Theme, status| {
            let mut style = button::Style {
                background: Some(
                    if active {
                        tokens.accent_tint
                    } else if matches!(status, button::Status::Hovered) {
                        tokens.hover
                    } else {
                        Color::TRANSPARENT
                    }
                    .into(),
                ),
                text_color: if active {
                    tokens.accent
                } else {
                    tokens.text_secondary
                },
                border: Border {
                    color: if active {
                        Color::TRANSPARENT
                    } else {
                        tokens.line2
                    },
                    width: 1.0,
                    radius: 14.0.into(),
                },
                ..button::Style::default()
            };
            if matches!(status, button::Status::Pressed) && !active {
                style.background = Some(tokens.sel.into());
            }
            style
        })
        .on_press(Msg::SelectMetric(metric))
    };

    let pills = row![
        metric_pill("Contributions", Metric::Contributions),
        metric_pill("Lines", Metric::Lines),
        metric_pill("Tokens", Metric::Tokens),
        metric_pill("Cost", Metric::Cost),
    ]
    .spacing(6)
    .wrap();

    let choices = panel.project_choices();
    let selected_choice = panel.selected_project_choice(&choices);
    let project_picker = pick_list(choices, Some(selected_choice), Msg::SelectProject)
        .text_size(12)
        .padding([5, 10])
        .width(Length::Fixed(PROJECT_PICKER_WIDTH))
        .style(theme::settings_pick_list);

    let toolbar: Element<'a, Msg> = if narrow {
        column![pills, project_picker].spacing(8).into()
    } else {
        row![pills, horizontal_space(), project_picker]
            .spacing(10)
            .align_y(Alignment::Center)
            .into()
    };

    col = col.push(toolbar);

    // Loading state (first load before any snapshot arrives).
    if panel.loading && panel.insights.is_none() {
        col = col.push(state_card(
            from_english("Loading activity..."),
            from_english("Reading local activity history in the background."),
            None,
            tokens,
        ));
        return col.into();
    }

    // Error state.
    if let Some(err) = &panel.error {
        col = col.push(state_card(
            err.as_str(),
            from_english("Orbit could not read the local activity store."),
            Some(
                button(
                    text(from_english("Retry"))
                        .size(12)
                        .font(tokens.font_medium())
                        .color(tokens.text_primary),
                )
                .padding([6, 12])
                .style(theme::secondary_button)
                .on_press(Msg::Refresh)
                .into(),
            ),
            tokens,
        ));
        return col.into();
    }

    let Some(insights) = &panel.insights else {
        col = col.push(state_card(
            from_english("No activity recorded yet"),
            from_english(
                "Commits, agent turns, edited lines, and token usage will appear here as you work.",
            ),
            None,
            tokens,
        ));
        return col.into();
    };

    if is_empty_insights(insights) {
        let subtitle = if !activity_enabled {
            from_english(
                "Activity recording is turned off ([activity] enabled = false in config.toml).",
            )
        } else {
            from_english(
                "Commits, agent turns, edited lines, and token usage are recorded locally as you work.",
            )
        };
        col = col.push(state_card(
            from_english("No activity recorded yet"),
            subtitle,
            None,
            tokens,
        ));
        if panel.has_records() {
            col = col.push(view_data_actions(panel, tokens));
        }
        return col.into();
    }

    // KPI cards (4-up on desktop, 2x2 on narrow windows).
    let kpis = compute_kpis(insights);
    col = col.push(view_kpi_row(
        &kpis,
        panel.metric,
        insights.tracked_since,
        narrow,
        tokens,
        mono,
    ));

    // 52-week heatmap block.
    col = col.push(view_heatmap_block(panel, insights, narrow, tokens, mono));

    // Daily and monthly bars: side by side when there is room, stacked otherwise.
    let daily = view_daily_block(panel, insights, tokens, mono);
    let monthly = view_monthly_block(panel, insights, tokens, mono);
    col = col.push(if narrow {
        Element::from(column![daily, monthly].spacing(14))
    } else {
        row![
            container(daily).width(Length::FillPortion(4)),
            container(monthly).width(Length::FillPortion(3)),
        ]
        .spacing(8)
        .into()
    });

    // Footer status line.
    let mut footer_parts = Vec::new();
    if let Some(since) = insights.tracked_since {
        footer_parts.push(format!(
            "{} {}",
            from_english("Tracking since"),
            format_short_date(since)
        ));
    }
    if !request_undo_enabled {
        footer_parts.push(
            from_english("Request undo is off: line counts reflect commit surplus only.")
                .to_string(),
        );
    }
    footer_parts.push(from_english("Recorded by Orbit on this machine").to_string());

    col = col.push(view_data_actions(panel, tokens));

    col = col.push(
        text(footer_parts.join(" · "))
            .size(11)
            .font(tokens.font_regular())
            .color(tokens.text_muted),
    );

    col.into()
}

/// Export and clear buttons, replaced by a confirmation while clearing is pending.
fn view_data_actions<'a>(panel: &ActivityPanel, tokens: ThemeTokens) -> Element<'a, Msg> {
    let label = |label: &'static str| {
        text(from_english(label))
            .size(12)
            .font(tokens.font_medium())
    };
    let secondary = |text: &'static str, msg: Msg| {
        button(label(text))
            .padding([5, 12])
            .style(theme::secondary_button)
            .on_press(msg)
    };

    if panel.confirm_clear {
        return container(
            column![
                text(from_english("Clear all recorded activity?"))
                    .size(12)
                    .font(tokens.font_semibold())
                    .color(tokens.text_primary),
                text(from_english(
                    "Deletes the history of every workspace on this machine. This cannot be undone.",
                ))
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_secondary),
                row![
                    secondary("Cancel", Msg::CancelClear),
                    button(label("Clear activity").color(tokens.danger))
                        .padding([5, 12])
                        .style(theme::danger_ghost_button)
                        .on_press(Msg::ConfirmClear),
                ]
                .spacing(8),
            ]
            .spacing(8),
        )
        .padding(12)
        .width(Length::Fill)
        .style(move |_: &iced::Theme| container::Style {
            border: Border {
                color: tokens.danger,
                width: 1.0,
                radius: theme::radius::CONTROL.into(),
            },
            ..container::Style::default()
        })
        .into();
    }

    let buttons = row![
        secondary("Export CSV", Msg::Export(ExportFormat::Csv)),
        secondary("Export JSON", Msg::Export(ExportFormat::Json)),
        button(label("Clear activity"))
            .padding([5, 12])
            .style(theme::danger_ghost_button)
            .on_press(Msg::AskClear),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .wrap();
    let mut col = column![buttons].spacing(6);
    if let Some(notice) = &panel.notice {
        col = col.push(
            text(notice.clone())
                .size(11)
                .font(tokens.font_regular())
                .color(tokens.text_secondary)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }
    col.into()
}

fn view_kpi_row<'a>(
    kpis: &ActivityKpis,
    metric: Metric,
    tracked_since: Option<NaiveDate>,
    narrow: bool,
    tokens: ThemeTokens,
    mono: Font,
) -> Element<'a, Msg> {
    let today_sub = format!(
        "{} {}",
        from_english("30-day avg"),
        format_metric_compact_f64(metric, kpis.avg_30d)
    );
    let total_sub = match kpis.delta_pct {
        Some(pct) => {
            let sign = if pct >= 0 { "+" } else { "-" };
            format!(
                "{sign}{}% {}",
                pct.unsigned_abs(),
                from_english("vs prior 30 days")
            )
        }
        None => tracked_since
            .map(|d| format!("{} {}", from_english("Since"), format_short_date(d)))
            .unwrap_or_else(|| from_english("First 30 days").to_string()),
    };
    let streak_unit = if kpis.current_streak == 1 {
        from_english("day")
    } else {
        from_english("days")
    };
    let streak_sub = format!(
        "{} {} {}",
        from_english("Longest"),
        kpis.longest_streak,
        if kpis.longest_streak == 1 {
            from_english("day")
        } else {
            from_english("days")
        }
    );
    let best_sub = kpis
        .best_date
        .map(format_short_date)
        .unwrap_or_else(|| "—".to_string());

    let card = |title: &'static str, value: String, unit: String, sub: String| {
        let mut val_row = row![text(value).size(22).font(mono).color(tokens.text_primary)]
            .spacing(6)
            .align_y(Alignment::End);
        if !unit.is_empty() {
            val_row = val_row.push(
                text(unit)
                    .size(11)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
            );
        }
        container(
            column![
                text(from_english(title))
                    .size(11)
                    .font(tokens.font_regular())
                    .color(tokens.text_muted),
                val_row,
                text(sub)
                    .size(11)
                    .font(tokens.font_regular())
                    .color(tokens.text_secondary),
            ]
            .spacing(3),
        )
        .padding([10, 12])
        .width(Length::FillPortion(1))
        .style(move |_: &iced::Theme| container::Style {
            background: Some(tokens.bg_surface.into()),
            border: Border {
                color: tokens.border_subtle,
                width: 1.0,
                radius: theme::radius::CONTROL.into(),
            },
            ..container::Style::default()
        })
    };

    let c1 = card(
        "Today",
        format_metric_compact(metric, kpis.today_value),
        metric_unit(metric, kpis.today_value).to_string(),
        today_sub,
    );
    let c2 = card(
        "30-day Total",
        format_metric_compact(metric, kpis.total_30d),
        metric_unit(metric, kpis.total_30d).to_string(),
        total_sub,
    );
    let c3 = card(
        "Current Streak",
        kpis.current_streak.to_string(),
        streak_unit.to_string(),
        streak_sub,
    );
    let c4 = card(
        "Best Day",
        format_metric_compact(metric, kpis.best_value),
        metric_unit(metric, kpis.best_value).to_string(),
        best_sub,
    );

    if narrow {
        column![
            row![c1, c2].spacing(8).width(Length::Fill),
            row![c3, c4].spacing(8).width(Length::Fill),
        ]
        .spacing(8)
        .width(Length::Fill)
        .into()
    } else {
        row![c1, c2, c3, c4].spacing(8).width(Length::Fill).into()
    }
}

fn view_heatmap_block<'a>(
    panel: &'a ActivityPanel,
    insights: &'a Insights,
    narrow: bool,
    tokens: ThemeTokens,
    mono: Font,
) -> Element<'a, Msg> {
    let total_val = panel.metric.value(&insights.totals);
    let summary = format!(
        "{} {} {} {} {} · {}",
        format_metric_compact(panel.metric, total_val),
        metric_unit_plural(panel.metric),
        from_english("on"),
        insights.heatmap.active_days,
        from_english("active days"),
        from_english("last 52 weeks"),
    );

    // Legend: Less [0][1][2][3][4] More
    let mut legend = row![text(from_english("Less"))
        .size(11)
        .font(tokens.font_regular())
        .color(tokens.text_muted)]
    .spacing(4)
    .align_y(Alignment::Center);
    for level in 0..=4u8 {
        let color = level_color(level, tokens.is_light);
        legend = legend.push(
            container(horizontal_space())
                .width(Length::Fixed(11.0))
                .height(Length::Fixed(11.0))
                .style(move |_: &iced::Theme| container::Style {
                    background: Some(color.into()),
                    border: Border {
                        radius: 2.5.into(),
                        ..Border::default()
                    },
                    ..container::Style::default()
                }),
        );
    }
    legend = legend.push(
        text(from_english("More"))
            .size(11)
            .font(tokens.font_regular())
            .color(tokens.text_muted),
    );

    let title_col = column![
        text(from_english(metric_title(panel.metric)))
            .size(13)
            .font(tokens.font_semibold())
            .color(tokens.text_primary),
        text(summary)
            .size(11)
            .font(tokens.font_regular())
            .color(tokens.text_muted),
    ]
    .spacing(2);

    let block_header: Element<'a, Msg> = if narrow {
        column![title_col, legend].spacing(6).into()
    } else {
        row![title_col, horizontal_space(), legend]
            .spacing(12)
            .align_y(Alignment::Center)
            .into()
    };

    let heatmap_canvas = Canvas::new(HeatmapCanvas {
        start: insights.heatmap.start,
        values: &insights.heatmap.values,
        levels: &insights.heatmap.levels,
        day_details: &panel.day_details,
        metric: panel.metric,
        hovered: panel.hovered_day,
        selected: panel.selected_day,
        version: panel.heatmap_version,
        tokens,
        mono,
        on_hover: Msg::HoverDay,
        on_select: Msg::SelectDay,
    })
    .width(Length::Fill)
    .height(Length::Fixed(if narrow { 112.0 } else { 132.0 }));

    let inspected_idx = panel.hovered_day.or(panel.selected_day);
    let inspector = view_day_inspector(panel, insights, inspected_idx, narrow, tokens, mono);

    container(
        column![
            block_header,
            heatmap_canvas,
            horizontal_rule(1).style(theme::hairline_rule),
            inspector,
        ]
        .spacing(10),
    )
    .padding(14)
    .width(Length::Fill)
    .style(move |_: &iced::Theme| container::Style {
        background: Some(tokens.bg_surface.into()),
        border: Border {
            color: tokens.border_subtle,
            width: 1.0,
            radius: theme::radius::PANEL.into(),
        },
        ..container::Style::default()
    })
    .into()
}

const BAR_CHART_HEIGHT: f32 = 168.0;

fn bar(metric: Metric, stats: &DayStats, partial: bool, label: String, title: String) -> Bar {
    let (up, down) = match metric {
        Metric::Lines => (stats.added, stats.removed),
        _ => (metric.value(stats), 0),
    };
    let value = format_metric_exact(metric, metric.value(stats), stats);
    Bar {
        up,
        down,
        partial,
        label,
        tooltip: format!("{title} · {value}"),
    }
}

/// The last `range` days of the (30-day) daily series.
fn daily_bars(insights: &Insights, metric: Metric, range: DailyRange) -> Vec<Bar> {
    let series = &insights.daily;
    let skip = series.rows.len().saturating_sub(range.days() as usize);
    series
        .start
        .iter_days()
        .zip(&series.rows)
        .skip(skip)
        .map(|(day, stats)| {
            bar(
                metric,
                stats,
                false,
                format_day_label(day),
                format_short_date(day),
            )
        })
        .collect()
}

/// Twelve calendar months; the last one is the current, partial month.
fn monthly_bars(insights: &Insights, metric: Metric) -> Vec<Bar> {
    let series = &insights.monthly;
    let last = series.rows.len().saturating_sub(1);
    series
        .rows
        .iter()
        .enumerate()
        .filter_map(|(index, stats)| {
            let month = series.start.checked_add_months(Months::new(index as u32))?;
            let mut title = format!("{} {}", month_name(month), month.year());
            if index == last {
                title = format!("{title} ({})", from_english("to date"));
            }
            Some(bar(
                metric,
                stats,
                index == last,
                month_name(month).to_string(),
                title,
            ))
        })
        .collect()
}

fn axis_formatter(metric: Metric) -> fn(u64) -> String {
    match metric {
        Metric::Cost => format_cost_micros,
        _ => format_compact_u64,
    }
}

fn chart_card<'a>(
    title: &'static str,
    subtitle: Element<'a, Msg>,
    control: Option<Element<'a, Msg>>,
    chart: BarsCanvas<Msg>,
    tokens: ThemeTokens,
) -> Element<'a, Msg> {
    let titles = column![
        text(from_english(title))
            .size(13)
            .font(tokens.font_semibold())
            .color(tokens.text_primary),
        subtitle,
    ]
    .spacing(2)
    .width(Length::Fill);
    let mut header = row![titles].spacing(8).align_y(Alignment::Center);
    if let Some(control) = control {
        header = header.push(control);
    }
    container(
        column![
            // A fixed header height keeps the two plots aligned side by side.
            container(header).height(Length::Fixed(48.0)),
            Canvas::new(chart)
                .width(Length::Fill)
                .height(Length::Fixed(BAR_CHART_HEIGHT)),
        ]
        .spacing(8),
    )
    .padding(14)
    .width(Length::Fill)
    .style(move |_: &iced::Theme| container::Style {
        background: Some(tokens.bg_surface.into()),
        border: Border {
            color: tokens.border_subtle,
            width: 1.0,
            radius: theme::radius::PANEL.into(),
        },
        ..container::Style::default()
    })
    .into()
}

fn view_daily_block<'a>(
    panel: &'a ActivityPanel,
    insights: &'a Insights,
    tokens: ThemeTokens,
    mono: Font,
) -> Element<'a, Msg> {
    let metric = panel.metric;
    let lines = metric == Metric::Lines;
    let bars = daily_bars(insights, metric, panel.range);
    let count = bars.len().max(1) as f64;
    let up: u64 = bars.iter().map(|b| b.up).sum();
    let down: u64 = bars.iter().map(|b| b.down).sum();
    let average = up as f64 / count;
    let value = if lines {
        format!(
            "+{} / -{}",
            format_metric_compact_f64(metric, average),
            format_metric_compact_f64(metric, down as f64 / count)
        )
    } else {
        format_metric_compact_f64(metric, average)
    };
    let subtitle = text(format!("{} {value}", from_english("Average per day:")))
        .size(11)
        .font(tokens.font_regular())
        .color(tokens.text_muted)
        .into();

    let range_button = |label: &'static str, range: DailyRange| {
        let active = panel.range == range;
        button(
            text(label)
                .size(11)
                .font(if active {
                    tokens.font_semibold()
                } else {
                    tokens.font_regular()
                })
                .color(if active {
                    tokens.text_primary
                } else {
                    tokens.text_secondary
                }),
        )
        .padding([3, 8])
        .style(theme::settings_segment_button(active))
        .on_press(Msg::SelectRange(range))
    };
    let control = row![
        range_button("14d", DailyRange::D14),
        range_button("30d", DailyRange::D30),
    ]
    .spacing(2)
    .into();

    chart_card(
        match metric {
            Metric::Contributions => "Daily Contributions",
            Metric::Lines => "Daily Lines Changed",
            Metric::Tokens => "Daily Tokens",
            Metric::Cost => "Daily Estimated Cost",
        },
        subtitle,
        Some(control),
        BarsCanvas {
            bars,
            diverging: lines,
            average: (!lines).then_some(average),
            axis: axis_formatter(metric),
            hovered: panel.hovered_daily,
            // Both the data and the range change what the cached layer shows.
            version: panel.heatmap_version << 1 | u64::from(panel.range == DailyRange::D14),
            tokens,
            mono,
            on_hover: Msg::HoverDaily,
        },
        tokens,
    )
}

fn view_monthly_block<'a>(
    panel: &'a ActivityPanel,
    insights: &'a Insights,
    tokens: ThemeTokens,
    mono: Font,
) -> Element<'a, Msg> {
    let metric = panel.metric;
    let lines = metric == Metric::Lines;
    let subtitle = text(from_english(if lines {
        "Added above, removed below"
    } else {
        "Current month to date"
    }))
    .size(11)
    .font(tokens.font_regular())
    .color(tokens.text_muted)
    .into();
    chart_card(
        match metric {
            Metric::Contributions => "Monthly Contributions",
            Metric::Lines => "Monthly Lines Changed",
            Metric::Tokens => "Monthly Tokens",
            Metric::Cost => "Monthly Estimated Cost",
        },
        subtitle,
        None,
        BarsCanvas {
            bars: monthly_bars(insights, metric),
            diverging: lines,
            average: None,
            axis: axis_formatter(metric),
            hovered: panel.hovered_month,
            version: panel.heatmap_version,
            tokens,
            mono,
            on_hover: Msg::HoverMonth,
        },
        tokens,
    )
}

fn view_day_inspector<'a>(
    panel: &'a ActivityPanel,
    insights: &'a Insights,
    day_index: Option<usize>,
    narrow: bool,
    tokens: ThemeTokens,
    mono: Font,
) -> Element<'a, Msg> {
    let Some(idx) = day_index.filter(|&i| i < panel.day_details.len()) else {
        return text(from_english("Click a day on the heatmap to inspect it."))
            .size(11)
            .font(tokens.font_regular())
            .color(tokens.text_muted)
            .into();
    };
    let date_label = insights
        .heatmap
        .start
        .checked_add_days(Days::new(idx as u64))
        .map(format_long_date)
        .unwrap_or_default();
    let d = &panel.day_details[idx];

    let stat = |label: &'static str, value: String, highlight: bool| {
        row![
            text(from_english(label))
                .size(11)
                .font(tokens.font_regular())
                .color(if highlight {
                    tokens.accent
                } else {
                    tokens.text_muted
                }),
            text(value).size(11).font(mono).color(if highlight {
                tokens.accent
            } else {
                tokens.text_primary
            }),
        ]
        .spacing(4)
        .align_y(Alignment::Center)
    };

    let lines_widget = row![
        text(from_english("Lines"))
            .size(11)
            .font(tokens.font_regular())
            .color(if panel.metric == Metric::Lines {
                tokens.accent
            } else {
                tokens.text_muted
            }),
        text(format!("+{}", format_grouped(d.added)))
            .size(11)
            .font(mono)
            .color(tokens.success),
        text(format!("-{}", format_grouped(d.removed)))
            .size(11)
            .font(mono)
            .color(tokens.danger),
    ]
    .spacing(4)
    .align_y(Alignment::Center);

    let stats_wrap = row![
        stat(
            "Commits",
            format_grouped(u64::from(d.commits)),
            panel.metric == Metric::Contributions,
        ),
        stat(
            "Turns",
            format_grouped(u64::from(d.turns)),
            panel.metric == Metric::Contributions,
        ),
        stat("Files", format_grouped(u64::from(d.files)), false),
        lines_widget,
        stat(
            "Tokens",
            format_compact_u64(d.tokens),
            panel.metric == Metric::Tokens,
        ),
        stat(
            "Cost",
            format_cost_micros(d.cost_micros),
            panel.metric == Metric::Cost,
        ),
    ]
    .spacing(12)
    .wrap();

    let date_widget = text(date_label)
        .size(12)
        .font(tokens.font_semibold())
        .color(tokens.text_primary);

    if narrow {
        column![date_widget, stats_wrap].spacing(6).into()
    } else {
        row![date_widget, horizontal_space(), stats_wrap]
            .spacing(12)
            .align_y(Alignment::Center)
            .into()
    }
}

fn state_card<'a>(
    title: &str,
    subtitle: &str,
    action: Option<Element<'a, Msg>>,
    tokens: ThemeTokens,
) -> Element<'a, Msg> {
    let mut inner = column![
        text(title.to_string())
            .size(14)
            .font(tokens.font_semibold())
            .color(tokens.text_primary),
        text(subtitle.to_string())
            .size(12)
            .font(tokens.font_regular())
            .color(tokens.text_muted),
    ]
    .spacing(6)
    .align_x(Alignment::Center);

    if let Some(btn) = action {
        inner = inner.push(btn);
    }

    container(inner)
        .padding([36, 24])
        .width(Length::Fill)
        .align_x(Alignment::Center)
        .style(move |_: &iced::Theme| container::Style {
            background: Some(tokens.bg_surface.into()),
            border: Border {
                color: tokens.border_subtle,
                width: 1.0,
                radius: theme::radius::PANEL.into(),
            },
            ..container::Style::default()
        })
        .into()
}

fn metric_title(metric: Metric) -> &'static str {
    match metric {
        Metric::Contributions => "Contributions",
        Metric::Lines => "Lines Changed",
        Metric::Tokens => "Tokens",
        Metric::Cost => "Estimated Cost",
    }
}

fn metric_unit(metric: Metric, value: u64) -> &'static str {
    match metric {
        Metric::Contributions => {
            if value == 1 {
                from_english("contribution")
            } else {
                from_english("contributions")
            }
        }
        Metric::Lines => {
            if value == 1 {
                from_english("line")
            } else {
                from_english("lines")
            }
        }
        Metric::Tokens => from_english("tokens"),
        Metric::Cost => "",
    }
}

fn metric_unit_plural(metric: Metric) -> &'static str {
    match metric {
        Metric::Contributions => from_english("contributions"),
        Metric::Lines => from_english("lines"),
        Metric::Tokens => from_english("tokens"),
        Metric::Cost => from_english("estimated"),
    }
}

/// Compact display string for KPI headline values (`1.2k`, `3.4M`, `$12.40`).
pub fn format_metric_compact(metric: Metric, value: u64) -> String {
    match metric {
        Metric::Cost => format_cost_micros(value),
        _ => format_compact_u64(value),
    }
}

fn format_metric_compact_f64(metric: Metric, value: f64) -> String {
    match metric {
        Metric::Cost => format_cost_micros(value.round().max(0.0) as u64),
        _ => {
            if value < 10.0 && value > 0.0 && value.fract() != 0.0 {
                let s = format!("{value:.1}");
                if i18n::language() == Language::Portuguese {
                    s.replace('.', ",")
                } else {
                    s
                }
            } else {
                format_compact_u64(value.round().max(0.0) as u64)
            }
        }
    }
}

pub fn format_compact_u64(v: u64) -> String {
    let raw = if v >= 1_000_000_000 {
        format!("{:.1}B", v as f64 / 1e9)
    } else if v >= 1_000_000 {
        format!("{:.1}M", v as f64 / 1e6)
    } else if v >= 10_000 {
        format!("{:.1}k", v as f64 / 1e3)
    } else {
        return format_grouped(v);
    };
    if i18n::language() == Language::Portuguese {
        raw.replace('.', ",")
    } else {
        raw
    }
}

fn format_long_date(date: NaiveDate) -> String {
    let dow = match date.weekday() {
        chrono::Weekday::Mon => "Mon",
        chrono::Weekday::Tue => "Tue",
        chrono::Weekday::Wed => "Wed",
        chrono::Weekday::Thu => "Thu",
        chrono::Weekday::Fri => "Fri",
        chrono::Weekday::Sat => "Sat",
        chrono::Weekday::Sun => "Sun",
    };
    format!("{}, {}", from_english(dow), format_short_date(date))
}

#[cfg(test)]
mod tests {
    use super::*;
    use orbit_core::activity_metrics::{SourceEntry, WriteMode};

    #[test]
    fn clearing_needs_confirmation_and_drops_the_shown_data() {
        let mut panel = ActivityPanel::default();
        let generation = panel.open_activity();
        let today = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        panel.update(Msg::Loaded {
            store: Some(sample_store(today)),
            today,
            generation,
        });
        assert_eq!(panel.update(Msg::ConfirmClear), Outcome::None);
        panel.update(Msg::AskClear);
        panel.update(Msg::CancelClear);
        assert_eq!(panel.update(Msg::ConfirmClear), Outcome::None);
        assert!(panel.has_records());
        panel.update(Msg::AskClear);
        assert!(matches!(panel.update(Msg::ConfirmClear), Outcome::Clear(_)));
        assert!(!panel.has_records());
        assert!(panel.insights.is_none());
    }

    #[test]
    fn export_renders_both_formats_and_reports_the_result() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        let store = sample_store(today);
        let csv = ExportFormat::Csv.render(&store).unwrap();
        assert!(csv.starts_with("date,project,"));
        assert!(csv.contains(",orbit,"));
        let json = ExportFormat::Json.render(&store).unwrap();
        assert!(json.contains("tracked_since") && json.contains("days"));
        assert!(!json.contains("proj1"));

        let mut panel = ActivityPanel::default();
        panel.update(Msg::Exported(Some(Err("disk full".into()))));
        assert!(panel.notice.as_deref().unwrap().ends_with("disk full"));
        panel.update(Msg::Exported(None));
        assert_eq!(panel.notice, None);
    }

    fn sample_store(today: NaiveDate) -> ActivityStore {
        let mut store = ActivityStore::new();
        let proj = ProjectKey("proj1".to_string());
        store.name_project(&proj, "orbit", None);

        for offset in [0u64, 1, 2, 5, 35] {
            let day = today - Days::new(offset);
            let mut entry = SourceEntry::new(day, proj.clone());
            entry.stats.commits = if offset == 0 { 4 } else { 2 };
            entry.stats.turns = 3;
            entry.stats.added = 120;
            entry.stats.removed = 30;
            entry.stats.tokens = 50_000;
            entry.stats.cost_micros = 1_500_000;
            store.record(&format!("agent:s:{offset}"), entry, WriteMode::Add, today);
        }
        store
    }

    #[test]
    fn kpis_compute_today_totals_streak_and_best_day() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        let store = sample_store(today);
        let insights = store.insights(&Query {
            today,
            project: None,
            metric: Metric::Contributions,
            daily: DailyRange::D30,
        });
        let kpis = compute_kpis(&insights);
        assert_eq!(kpis.today_value, 7);
        assert_eq!(kpis.current_streak, 3);
        assert_eq!(kpis.longest_streak, 3);
        assert_eq!(kpis.best_value, 7);
        assert_eq!(kpis.best_date, Some(today));
        assert!(kpis.total_30d >= 22);
    }

    #[test]
    fn bar_series_follow_range_metric_and_partial_month() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        let insights = sample_store(today).insights(&Query {
            today,
            project: None,
            metric: Metric::Lines,
            daily: DailyRange::D30,
        });

        let short = daily_bars(&insights, Metric::Contributions, DailyRange::D14);
        assert_eq!(short.len(), 14);
        assert_eq!((short[13].up, short[13].down), (7, 0));
        assert_eq!(
            daily_bars(&insights, Metric::Contributions, DailyRange::D30).len(),
            30
        );

        let lines = daily_bars(&insights, Metric::Lines, DailyRange::D14);
        assert_eq!((lines[13].up, lines[13].down), (120, 30));

        let months = monthly_bars(&insights, Metric::Tokens);
        assert_eq!(months.len(), 12);
        assert_eq!(months.iter().filter(|b| b.partial).count(), 1);
        assert!(months[11].partial);
        assert_eq!(months.iter().map(|b| b.up).sum::<u64>(), 200_000);
    }

    #[test]
    fn stale_load_generation_is_ignored() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        let mut panel = ActivityPanel::default();
        let gen1 = panel.open_activity();
        let gen2 = match panel.update(Msg::Refresh) {
            Outcome::Load(g) => g,
            other => panic!("expected Load, got {other:?}"),
        };
        assert_ne!(gen1, gen2);

        // Stale reply from gen1 must be dropped.
        panel.update(Msg::Loaded {
            store: None,
            today,
            generation: gen1,
        });
        assert!(panel.loading);
        assert!(panel.error.is_none());

        // Matching gen2 completes the load.
        panel.update(Msg::Loaded {
            store: Some(sample_store(today)),
            today,
            generation: gen2,
        });
        assert!(!panel.loading);
        assert!(panel.insights.is_some());
    }

    #[test]
    fn switching_back_to_activity_reloads_while_keeping_visible_data() {
        let day1 = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        let day2 = NaiveDate::from_ymd_opt(2026, 12, 29).unwrap();

        let mut panel = ActivityPanel::default();
        let gen1 = panel.open_activity();
        panel.update(Msg::Loaded {
            store: Some(sample_store(day1)),
            today: day1,
            generation: gen1,
        });
        assert_eq!(panel.today, Some(day1));
        let v1 = panel.heatmap_version;

        // Leave Activity for Costs, then come back (e.g. after midnight).
        assert_eq!(panel.update(Msg::SelectTab(UsageTab::Costs)), Outcome::None);
        let gen2 = match panel.update(Msg::SelectTab(UsageTab::Activity)) {
            Outcome::Load(g) => g,
            other => panic!("expected reload on re-entering Activity tab, got {other:?}"),
        };
        assert_ne!(gen1, gen2);
        assert!(panel.loading);
        // Existing insights stay rendered while the fresh snapshot is loading.
        assert!(panel.insights.is_some());

        // Deliver the post-midnight snapshot.
        let mut store2 = sample_store(day1);
        let proj = ProjectKey("proj1".to_string());
        let mut entry = SourceEntry::new(day2, proj);
        entry.stats.commits = 9;
        entry.stats.turns = 1;
        store2.record("agent:s:day2", entry, WriteMode::Add, day2);

        panel.update(Msg::Loaded {
            store: Some(store2),
            today: day2,
            generation: gen2,
        });
        assert!(!panel.loading);
        assert_eq!(panel.today, Some(day2));
        assert!(panel.heatmap_version > v1);
        let kpis = compute_kpis(panel.insights.as_ref().unwrap());
        assert_eq!(kpis.today_value, 10);
    }

    #[test]
    fn metric_and_project_switching_updates_heatmap_version() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        let mut panel = ActivityPanel::default();
        let gen = panel.open_activity();
        panel.update(Msg::Loaded {
            store: Some(sample_store(today)),
            today,
            generation: gen,
        });
        let v1 = panel.heatmap_version;
        panel.update(Msg::SelectMetric(Metric::Lines));
        let v2 = panel.heatmap_version;
        assert!(v2 > v1);

        let choices = panel.project_choices();
        assert_eq!(choices.len(), 2);
        panel.update(Msg::SelectProject(choices[1].clone()));
        assert!(panel.heatmap_version > v2);
    }

    #[test]
    fn long_project_name_is_truncated_without_losing_key() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        let mut store = sample_store(today);
        let long_key = ProjectKey("longproj".to_string());
        let long_name = "extremely-long-monorepo-workspace-name-for-layout-stress-testing";
        store.name_project(&long_key, long_name, None);

        let mut panel = ActivityPanel::default();
        let gen = panel.open_activity();
        panel.update(Msg::Loaded {
            store: Some(store),
            today,
            generation: gen,
        });

        let choices = panel.project_choices();
        let found = choices
            .iter()
            .find(|c| c.key.as_ref() == Some(&long_key))
            .expect("long project must be present");
        assert!(found.label.ends_with('…'));
        assert!(found.label.chars().count() <= MAX_PROJECT_LABEL_CHARS);
    }

    #[test]
    fn error_state_surfaces_when_snapshot_is_none() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        let mut panel = ActivityPanel::default();
        let gen = panel.open_activity();
        panel.update(Msg::Loaded {
            store: None,
            today,
            generation: gen,
        });
        assert!(!panel.loading);
        assert!(panel.error.is_some());
    }
}
