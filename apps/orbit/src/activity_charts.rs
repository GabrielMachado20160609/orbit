//! Cached Iced canvas visualizations for Activity Insights (52-week heatmap, daily and monthly
//! bars).
//!
//! Static cell geometry and axis labels live in a [`canvas::Cache`] that is cleared only when
//! the data generation, theme, language, or canvas bounds change. Hover/selection highlights
//! and the floating value tooltip are drawn in a lightweight second layer so moving the
//! pointer never rebuilds the 371-cell grid.

use std::cell::Cell;

use chrono::{Datelike, Days, NaiveDate};
use iced::widget::canvas::{self, Frame, Geometry, Path, Stroke, Text};
use iced::{alignment, mouse, Color, Font, Pixels, Point, Rectangle, Renderer, Size, Theme};
use orbit_core::activity_metrics::{DayStats, Metric};

use crate::i18n::{self, from_english, Language};
use crate::theme::{with_alpha, ThemeTokens};

const DAY_LABEL_WIDTH: f32 = 30.0;
const MONTH_LABEL_HEIGHT: f32 = 16.0;
const MAX_CELL_SIZE: f32 = 16.0;
const MIN_CELL_SIZE: f32 = 4.0;
const RIGHT_PAD: f32 = 4.0;
const BOTTOM_PAD: f32 = 4.0;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Heatmap intensity palette matching the approved Activity Insights prototype.
pub fn level_color(level: u8, is_light: bool) -> Color {
    let hex: u32 = if is_light {
        match level {
            0 => 0xEDEDEB,
            1 => 0xA2B0F2,
            2 => 0x7D91EC,
            3 => 0x536BE0,
            _ => 0x2C44B8,
        }
    } else {
        match level {
            0 => 0x1D1E22,
            1 => 0x3A4A87,
            2 => 0x4A5CA8,
            3 => 0x6279D6,
            _ => 0x94A8FF,
        }
    };
    Color::from_rgb8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// Geometry metrics for the 52-week (up to 53-column) Sunday-first heatmap grid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeatmapLayout {
    pub cols: usize,
    pub cell: f32,
    pub gap: f32,
    pub origin_x: f32,
    pub origin_y: f32,
}

impl HeatmapLayout {
    /// Computes cell size and origin that fit `num_days` inside `size` with zero horizontal
    /// overflow.
    pub fn compute(size: Size, num_days: usize) -> Self {
        let cols = num_days.div_ceil(7).max(1);
        let gap = if size.width < 640.0 { 2.0 } else { 3.0 };
        let avail_w = (size.width - DAY_LABEL_WIDTH - RIGHT_PAD).max(1.0);
        let avail_h = (size.height - MONTH_LABEL_HEIGHT - BOTTOM_PAD).max(1.0);
        let cell_w = (avail_w - gap * cols.saturating_sub(1) as f32) / cols as f32;
        let cell_h = (avail_h - gap * 6.0) / 7.0;
        let cell = cell_w.min(cell_h).clamp(MIN_CELL_SIZE, MAX_CELL_SIZE);
        Self {
            cols,
            cell,
            gap,
            origin_x: DAY_LABEL_WIDTH,
            origin_y: MONTH_LABEL_HEIGHT,
        }
    }

    pub fn step(&self) -> f32 {
        self.cell + self.gap
    }

    /// Bounding rectangle for `day_index` (0 = first Sunday).
    pub fn cell_rect(&self, day_index: usize) -> Rectangle {
        let col = day_index / 7;
        let row = day_index % 7;
        let step = self.step();
        Rectangle::new(
            Point::new(
                self.origin_x + col as f32 * step,
                self.origin_y + row as f32 * step,
            ),
            Size::new(self.cell, self.cell),
        )
    }

    /// O(1) arithmetic hit-test: returns the day index under `point`, or `None` for gaps/margins.
    pub fn hit_test(&self, point: Point, num_days: usize) -> Option<usize> {
        if num_days == 0 || point.x < self.origin_x || point.y < self.origin_y {
            return None;
        }
        let step = self.step();
        if step <= 0.0 {
            return None;
        }
        let dx = point.x - self.origin_x;
        let dy = point.y - self.origin_y;
        let col = (dx / step).floor() as usize;
        let row = (dy / step).floor() as usize;
        if row >= 7 || col >= self.cols {
            return None;
        }
        let in_x = dx - col as f32 * step;
        let in_y = dy - row as f32 * step;
        if in_x > self.cell || in_y > self.cell {
            return None;
        }
        let index = col * 7 + row;
        (index < num_days).then_some(index)
    }

    /// Total width used by the grid including the day-label gutter.
    #[cfg(test)]
    pub fn total_width(&self) -> f32 {
        self.origin_x + self.cols as f32 * self.cell + self.cols.saturating_sub(1) as f32 * self.gap
    }
}

/// Computes `(column_index, short_month_name)` pairs that never overlap each other or clip the
/// right edge.
pub fn month_labels(start: NaiveDate, num_days: usize) -> Vec<(usize, &'static str)> {
    let cols = num_days.div_ceil(7);
    let mut labels = Vec::new();
    let mut last_col: isize = -9;
    let mut prev_month: Option<u32> = None;

    for col in 0..cols {
        let rep_offset = (col * 7 + 6).min(num_days.saturating_sub(1));
        let Some(date) = start.checked_add_days(Days::new(rep_offset as u64)) else {
            continue;
        };
        let month = date.month();
        let changed = match prev_month {
            None => {
                // Show the first month only if it spans at least 2 more columns, avoiding crowding.
                start
                    .checked_add_days(Days::new(((col + 2) * 7) as u64))
                    .is_some_and(|later| later.month() == month)
            }
            Some(prev) => prev != month,
        };
        prev_month = Some(month);

        if changed && (col as isize - last_col) >= 3 && col + 1 < cols {
            if let Some(&name) = MONTHS.get(month.saturating_sub(1) as usize) {
                labels.push((col, name));
                last_col = col as isize;
            }
        }
    }
    labels
}

type CacheKey = (u64, [u8; 4], [u8; 4], bool, bool);

#[derive(Debug, Default)]
pub struct HeatmapState {
    grid_cache: canvas::Cache,
    cached_key: Cell<Option<CacheKey>>,
    hovered: Option<usize>,
    pressed: Option<usize>,
}

pub struct HeatmapCanvas<'a, Message> {
    pub start: NaiveDate,
    pub values: &'a [u64],
    pub levels: &'a [u8],
    pub day_details: &'a [DayStats],
    pub metric: Metric,
    pub hovered: Option<usize>,
    pub selected: Option<usize>,
    pub version: u64,
    pub tokens: ThemeTokens,
    pub mono: Font,
    pub on_hover: fn(Option<usize>) -> Message,
    pub on_select: fn(usize) -> Message,
}

impl<Message> HeatmapCanvas<'_, Message> {
    fn draw_grid(&self, frame: &mut Frame, layout: HeatmapLayout) {
        let t = &self.tokens;

        // Day-of-week labels (rows 1 = Mon, 3 = Wed, 5 = Fri; row 0 is Sunday).
        for (row, label) in [(1usize, "Mon"), (3usize, "Wed"), (5usize, "Fri")] {
            let y = layout.origin_y + row as f32 * layout.step() + layout.cell * 0.5;
            frame.fill_text(Text {
                content: from_english(label).to_string(),
                position: Point::new(0.0, y),
                color: t.text_muted,
                size: Pixels(10.0),
                font: t.font_regular(),
                horizontal_alignment: alignment::Horizontal::Left,
                vertical_alignment: alignment::Vertical::Center,
                ..Text::default()
            });
        }

        // Month labels across the top.
        for (col, month_name) in month_labels(self.start, self.values.len()) {
            let x = layout.origin_x + col as f32 * layout.step();
            frame.fill_text(Text {
                content: from_english(month_name).to_string(),
                position: Point::new(x, 6.0),
                color: t.text_muted,
                size: Pixels(10.0),
                font: t.font_regular(),
                horizontal_alignment: alignment::Horizontal::Left,
                vertical_alignment: alignment::Vertical::Center,
                ..Text::default()
            });
        }

        // 52-week day cells.
        let radius = (layout.cell * 0.24).clamp(1.5, 3.0);
        for (idx, &level) in self.levels.iter().enumerate() {
            let rect = layout.cell_rect(idx);
            let path = Path::rounded_rectangle(rect.position(), rect.size(), radius.into());
            frame.fill(&path, level_color(level, t.is_light));
        }
    }

    fn draw_overlay(&self, frame: &mut Frame, size: Size, layout: HeatmapLayout) {
        let t = &self.tokens;
        let radius = (layout.cell * 0.24).clamp(1.5, 3.0);

        // Today indicator on the final cell.
        if let Some(today_idx) = self.values.len().checked_sub(1) {
            let rect = layout.cell_rect(today_idx);
            let inset = 1.0;
            if rect.width > inset * 2.0 {
                let inner = Rectangle::new(
                    Point::new(rect.x + inset, rect.y + inset),
                    Size::new(rect.width - inset * 2.0, rect.height - inset * 2.0),
                );
                let path = Path::rounded_rectangle(
                    inner.position(),
                    inner.size(),
                    (radius - 0.5).max(1.0).into(),
                );
                frame.stroke(
                    &path,
                    Stroke::default().with_width(1.2).with_color(t.text_muted),
                );
            }
        }

        // Selected day ring.
        if let Some(sel) = self.selected.filter(|&i| i < self.values.len()) {
            let rect = layout.cell_rect(sel);
            let path = Path::rounded_rectangle(rect.position(), rect.size(), radius.into());
            frame.stroke(
                &path,
                Stroke::default().with_width(2.0).with_color(t.text_primary),
            );
        }

        // Hovered day ring + compact floating tooltip pill.
        if let Some(hov) = self.hovered.filter(|&i| i < self.values.len()) {
            let rect = layout.cell_rect(hov);
            if Some(hov) != self.selected {
                let path = Path::rounded_rectangle(rect.position(), rect.size(), radius.into());
                frame.stroke(
                    &path,
                    Stroke::default()
                        .with_width(1.5)
                        .with_color(t.text_secondary),
                );
            }
            self.draw_hover_pill(frame, size, rect, hov);
        }
    }

    fn draw_hover_pill(&self, frame: &mut Frame, size: Size, cell: Rectangle, idx: usize) {
        let Some(date) = self.start.checked_add_days(Days::new(idx as u64)) else {
            return;
        };
        let stats = self.day_details.get(idx).cloned().unwrap_or_default();
        let value_str = format_metric_exact(self.metric, self.values[idx], &stats);
        let label = format!("{} · {}", format_short_date(date), value_str);

        let est_w = (label.chars().count() as f32 * 6.4 + 16.0).clamp(110.0, size.width - 8.0);
        let pill_h = 22.0;
        let mut x = cell.x + cell.width * 0.5 - est_w * 0.5;
        x = x.clamp(4.0, (size.width - est_w - 4.0).max(4.0));
        let y = if cell.y >= pill_h + 6.0 {
            cell.y - pill_h - 6.0
        } else {
            (cell.y + cell.height + 6.0).min((size.height - pill_h - 2.0).max(0.0))
        };

        let bg_rect = Rectangle::new(Point::new(x, y), Size::new(est_w, pill_h));
        let pill = Path::rounded_rectangle(bg_rect.position(), bg_rect.size(), 6.0.into());
        frame.fill(&pill, self.tokens.raised);
        frame.stroke(
            &pill,
            Stroke::default()
                .with_width(1.0)
                .with_color(with_alpha(self.tokens.border_strong, 0.9)),
        );
        frame.fill_text(Text {
            content: label,
            position: Point::new(x + est_w * 0.5, y + pill_h * 0.5),
            color: self.tokens.text_primary,
            size: Pixels(11.0),
            font: self.mono,
            horizontal_alignment: alignment::Horizontal::Center,
            vertical_alignment: alignment::Vertical::Center,
            ..Text::default()
        });
    }
}

impl<Message> canvas::Program<Message> for HeatmapCanvas<'_, Message> {
    type State = HeatmapState;

    fn update(
        &self,
        state: &mut HeatmapState,
        event: canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> (canvas::event::Status, Option<Message>) {
        use canvas::event::Status::{Captured, Ignored};

        let canvas::Event::Mouse(mouse_event) = event else {
            return (Ignored, None);
        };
        let layout = HeatmapLayout::compute(bounds.size(), self.values.len());
        let hit = cursor
            .position_in(bounds)
            .and_then(|pt| layout.hit_test(pt, self.values.len()));

        match mouse_event {
            mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft => {
                if hit == state.hovered {
                    return (Ignored, None);
                }
                state.hovered = hit;
                (Ignored, Some((self.on_hover)(hit)))
            }
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                state.pressed = hit;
                (if hit.is_some() { Captured } else { Ignored }, None)
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) => {
                let pressed = state.pressed.take();
                match hit.filter(|_| hit == pressed) {
                    Some(index) => (Captured, Some((self.on_select)(index))),
                    None => (Ignored, None),
                }
            }
            _ => (Ignored, None),
        }
    }

    fn mouse_interaction(
        &self,
        _state: &HeatmapState,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        let layout = HeatmapLayout::compute(bounds.size(), self.values.len());
        if cursor
            .position_in(bounds)
            .and_then(|pt| layout.hit_test(pt, self.values.len()))
            .is_some()
        {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        state: &HeatmapState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        let layout = HeatmapLayout::compute(size, self.values.len());

        let key = (
            self.version,
            self.tokens.bg_root.into_rgba8(),
            self.tokens.text_muted.into_rgba8(),
            self.tokens.is_light,
            i18n::language() == Language::Portuguese,
        );
        if state.cached_key.replace(Some(key)) != Some(key) {
            state.grid_cache.clear();
        }

        let grid = state
            .grid_cache
            .draw(renderer, size, |frame| self.draw_grid(frame, layout));

        let mut overlay = Frame::new(renderer, size);
        self.draw_overlay(&mut overlay, size, layout);

        vec![grid, overlay.into_geometry()]
    }
}

const BAR_GUTTER: f32 = 46.0;
const BAR_AXIS_HEIGHT: f32 = 18.0;
const BAR_TOP_PAD: f32 = 8.0;
const BAR_RIGHT_PAD: f32 = 4.0;
const MAX_BAR_WIDTH: f32 = 24.0;

/// One column of a bar chart. `down` is only used by diverging (lines) charts.
#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    pub up: u64,
    pub down: u64,
    /// The period is still running (the current month); drawn striped.
    pub partial: bool,
    pub label: String,
    pub tooltip: String,
}

/// Smallest "round" axis maximum (1, 2, 2.5, 5 or 10 times a power of ten) covering `max`.
pub fn nice_ceil(max: u64) -> u64 {
    if max <= 2 {
        return 2;
    }
    let power = 10f64.powf((max as f64).log10().floor());
    [1.0, 2.0, 2.5, 5.0, 10.0]
        .iter()
        .map(|m| (m * power).round() as u64)
        // Even tops keep the middle gridline label exact.
        .find(|top| *top >= max && top.is_multiple_of(2))
        .unwrap_or_else(|| (power * 20.0).round() as u64)
}

/// Plot geometry of a bar chart: equal slots across the width, one baseline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BarLayout {
    pub plot: Rectangle,
    pub slot: f32,
    pub baseline: f32,
    /// Pixels available from the baseline to the axis maximum, in either direction.
    pub span: f32,
}

impl BarLayout {
    /// `diverging` puts the baseline in the middle, so both directions share one scale.
    pub fn compute(size: Size, count: usize, diverging: bool) -> Self {
        let plot = Rectangle::new(
            Point::new(BAR_GUTTER, BAR_TOP_PAD),
            Size::new(
                (size.width - BAR_GUTTER - BAR_RIGHT_PAD).max(1.0),
                (size.height - BAR_TOP_PAD - BAR_AXIS_HEIGHT).max(1.0),
            ),
        );
        let span = if diverging {
            plot.height * 0.5
        } else {
            plot.height
        };
        Self {
            plot,
            slot: plot.width / count.max(1) as f32,
            baseline: plot.y + span,
            span,
        }
    }

    pub fn bar_width(&self) -> f32 {
        (self.slot - 3.0).clamp(1.0, MAX_BAR_WIDTH)
    }

    pub fn center_x(&self, index: usize) -> f32 {
        self.plot.x + self.slot * (index as f32 + 0.5)
    }

    /// Bar height in pixels; non-zero values stay visible.
    pub fn height(&self, value: u64, top: u64) -> f32 {
        if value == 0 || top == 0 {
            return 0.0;
        }
        ((value as f64 / top as f64) as f32 * self.span).clamp(2.0, self.span)
    }

    pub fn hit_test(&self, point: Point, count: usize) -> Option<usize> {
        if !self.plot.contains(point) || self.slot <= 0.0 {
            return None;
        }
        let index = ((point.x - self.plot.x) / self.slot).floor() as usize;
        (index < count).then_some(index)
    }
}

/// Every how many bars an axis label fits without touching its neighbor.
pub fn label_step(slot: f32, label_width: f32) -> usize {
    ((label_width / slot.max(1.0)).ceil() as usize).max(1)
}

#[derive(Debug, Default)]
pub struct BarState {
    cache: canvas::Cache,
    cached_key: Cell<Option<CacheKey>>,
    hovered: Option<usize>,
}

pub struct BarsCanvas<Message> {
    pub bars: Vec<Bar>,
    /// Lines metric: `up` goes above the baseline and `down` below it.
    pub diverging: bool,
    pub average: Option<f64>,
    /// Formats a value for the value axis.
    pub axis: fn(u64) -> String,
    pub hovered: Option<usize>,
    pub version: u64,
    pub tokens: ThemeTokens,
    pub mono: Font,
    pub on_hover: fn(Option<usize>) -> Message,
}

impl<Message> BarsCanvas<Message> {
    fn top(&self) -> u64 {
        nice_ceil(
            self.bars
                .iter()
                .map(|b| b.up.max(b.down))
                .max()
                .unwrap_or(0),
        )
    }

    fn draw_static(&self, frame: &mut Frame, layout: BarLayout) {
        let t = &self.tokens;
        let top = self.top();
        let text = |content: String, position: Point, horizontal_alignment| Text {
            content,
            position,
            color: t.text_muted,
            size: Pixels(10.0),
            font: self.mono,
            horizontal_alignment,
            vertical_alignment: alignment::Vertical::Center,
            ..Text::default()
        };
        let right = layout.plot.x + layout.plot.width;

        let grid: [(f32, String); 3] = if self.diverging {
            [
                (layout.plot.y, format!("+{}", (self.axis)(top))),
                (layout.baseline, (self.axis)(0)),
                (
                    layout.plot.y + layout.plot.height,
                    format!("-{}", (self.axis)(top)),
                ),
            ]
        } else {
            [
                (layout.plot.y, (self.axis)(top)),
                (layout.plot.y + layout.span * 0.5, (self.axis)(top / 2)),
                (layout.baseline, (self.axis)(0)),
            ]
        };
        for (y, label) in grid {
            let line = Path::line(Point::new(layout.plot.x, y), Point::new(right, y));
            frame.stroke(
                &line,
                Stroke::default()
                    .with_width(1.0)
                    .with_color(t.border_subtle),
            );
            frame.fill_text(text(
                label,
                Point::new(layout.plot.x - 6.0, y),
                alignment::Horizontal::Right,
            ));
        }

        let width = layout.bar_width();
        let radius = (width * 0.25).min(3.0);
        for (index, bar) in self.bars.iter().enumerate() {
            let x = layout.center_x(index) - width * 0.5;
            let (up_color, down_color) = if self.diverging {
                (t.success, t.danger)
            } else {
                (t.accent, t.accent)
            };
            for (value, color, above) in [(bar.up, up_color, true), (bar.down, down_color, false)] {
                if !above && !self.diverging {
                    continue;
                }
                let height = layout.height(value, top);
                if height <= 0.0 {
                    continue;
                }
                let y = if above {
                    layout.baseline - height
                } else {
                    layout.baseline
                };
                let r = radius.min(height);
                let corners = iced::border::Radius {
                    top_left: if above { r } else { 0.0 },
                    top_right: if above { r } else { 0.0 },
                    bottom_right: if above { 0.0 } else { r },
                    bottom_left: if above { 0.0 } else { r },
                };
                let path =
                    Path::rounded_rectangle(Point::new(x, y), Size::new(width, height), corners);
                if bar.partial {
                    frame.fill(&path, with_alpha(color, 0.35));
                    let mut stripe = y;
                    while stripe < y + height {
                        frame.fill_rectangle(
                            Point::new(x, stripe),
                            Size::new(width, (y + height - stripe).min(2.0)),
                            color,
                        );
                        stripe += 5.0;
                    }
                } else {
                    frame.fill(&path, color);
                }
            }
        }

        if let Some(average) = self.average.filter(|a| *a > 0.0) {
            let y = layout.baseline - (average / top as f64).min(1.0) as f32 * layout.span;
            let line = Path::line(Point::new(layout.plot.x, y), Point::new(right, y));
            let dashed = Stroke {
                line_dash: canvas::LineDash {
                    segments: &[4.0, 4.0],
                    offset: 0,
                },
                ..Stroke::default()
                    .with_width(1.0)
                    .with_color(t.text_secondary)
            };
            frame.stroke(&line, dashed);
        }

        // Axis labels, anchored on the newest bar so "today" is always named.
        let longest = self
            .bars
            .iter()
            .map(|b| b.label.chars().count())
            .max()
            .unwrap_or(0);
        let label_width = longest as f32 * 6.2 + 8.0;
        // Month names shrink to their initial before any of them is skipped.
        let initials = longest == 3 && layout.slot < label_width;
        let step = if initials {
            1
        } else {
            label_step(layout.slot, label_width)
        };
        let count = self.bars.len();
        for (index, bar) in self.bars.iter().enumerate() {
            if !(count - 1 - index).is_multiple_of(step) {
                continue;
            }
            let content: String = if initials {
                bar.label.chars().take(1).collect()
            } else {
                bar.label.clone()
            };
            let half = content.chars().count() as f32 * 3.1;
            let x = layout
                .center_x(index)
                .min(right + BAR_RIGHT_PAD - half)
                .max(half);
            frame.fill_text(text(
                content,
                Point::new(x, layout.plot.y + layout.plot.height + 11.0),
                alignment::Horizontal::Center,
            ));
        }
    }

    fn draw_hover(&self, frame: &mut Frame, size: Size, layout: BarLayout, index: usize) {
        let Some(bar) = self.bars.get(index) else {
            return;
        };
        let t = &self.tokens;
        frame.fill_rectangle(
            Point::new(layout.plot.x + layout.slot * index as f32, layout.plot.y),
            Size::new(layout.slot, layout.plot.height),
            with_alpha(t.text_primary, 0.07),
        );
        let width = (bar.tooltip.chars().count() as f32 * 6.7 + 16.0).min(size.width - 4.0);
        let x =
            (layout.center_x(index) - width * 0.5).clamp(2.0, (size.width - width - 2.0).max(2.0));
        let pill = Path::rounded_rectangle(
            Point::new(x, layout.plot.y),
            Size::new(width, 22.0),
            6.0.into(),
        );
        frame.fill(&pill, t.raised);
        frame.stroke(
            &pill,
            Stroke::default()
                .with_width(1.0)
                .with_color(with_alpha(t.border_strong, 0.9)),
        );
        frame.fill_text(Text {
            content: bar.tooltip.clone(),
            position: Point::new(x + width * 0.5, layout.plot.y + 11.0),
            color: t.text_primary,
            size: Pixels(11.0),
            font: self.mono,
            horizontal_alignment: alignment::Horizontal::Center,
            vertical_alignment: alignment::Vertical::Center,
            ..Text::default()
        });
    }
}

impl<Message> canvas::Program<Message> for BarsCanvas<Message> {
    type State = BarState;

    fn update(
        &self,
        state: &mut BarState,
        event: canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> (canvas::event::Status, Option<Message>) {
        use canvas::event::Status::Ignored;

        let canvas::Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft) =
            event
        else {
            return (Ignored, None);
        };
        let layout = BarLayout::compute(bounds.size(), self.bars.len(), self.diverging);
        let hit = cursor
            .position_in(bounds)
            .and_then(|pt| layout.hit_test(pt, self.bars.len()));
        if hit == state.hovered {
            return (Ignored, None);
        }
        state.hovered = hit;
        (Ignored, Some((self.on_hover)(hit)))
    }

    fn draw(
        &self,
        state: &BarState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        let layout = BarLayout::compute(size, self.bars.len(), self.diverging);
        let key = (
            self.version,
            self.tokens.bg_root.into_rgba8(),
            self.tokens.text_muted.into_rgba8(),
            self.tokens.is_light,
            i18n::language() == Language::Portuguese,
        );
        if state.cached_key.replace(Some(key)) != Some(key) {
            state.cache.clear();
        }
        let chart = state
            .cache
            .draw(renderer, size, |frame| self.draw_static(frame, layout));
        let mut overlay = Frame::new(renderer, size);
        if let Some(index) = self.hovered {
            self.draw_hover(&mut overlay, size, layout, index);
        }
        vec![chart, overlay.into_geometry()]
    }
}

/// Short month name (`"Dec"` / `"Dez"`) in the active interface language.
pub fn month_name(date: NaiveDate) -> &'static str {
    MONTHS
        .get(date.month0() as usize)
        .map_or("", |name| from_english(name))
}

/// Axis label of a day (`"Dec 27"` / `"27 Dez"`).
pub fn format_day_label(date: NaiveDate) -> String {
    match i18n::language() {
        Language::English => format!("{} {}", month_name(date), date.day()),
        Language::Portuguese => format!("{} {}", date.day(), month_name(date)),
    }
}

/// Formats a date in the active interface language (`"Dec 27, 2026"` in English, `"27 Dez 2026"`
/// in Portuguese).
pub fn format_short_date(date: NaiveDate) -> String {
    format_short_date_in(i18n::language(), date)
}

fn format_short_date_in(language: Language, date: NaiveDate) -> String {
    let month = MONTHS
        .get(date.month().saturating_sub(1) as usize)
        .copied()
        .unwrap_or("");
    match language {
        Language::English => format!("{month} {}, {}", date.day(), date.year()),
        Language::Portuguese => format!("{} {} {}", date.day(), word(language, month), date.year()),
    }
}

/// Catalog lookup for an explicit language, so formatting stays pure and testable without
/// touching the process-wide language.
fn word(language: Language, en: &'static str) -> &'static str {
    match language {
        Language::English => en,
        Language::Portuguese => i18n::portuguese(en),
    }
}

fn localize_decimal(language: Language, formatted: String) -> String {
    match language {
        Language::English => formatted,
        Language::Portuguese => formatted.replace('.', ","),
    }
}

/// Formats USD from micro-dollars using the decimal separator of the active language.
pub fn format_cost_micros(micros: u64) -> String {
    format_cost_micros_in(i18n::language(), micros)
}

fn format_cost_micros_in(language: Language, micros: u64) -> String {
    let usd = micros as f64 / 1_000_000.0;
    let formatted = if usd >= 100.0 {
        format!("${usd:.0}")
    } else {
        format!("${usd:.2}")
    };
    localize_decimal(language, formatted)
}

/// Formats an exact tooltip string for a day cell in the active interface language.
pub fn format_metric_exact(metric: Metric, value: u64, stats: &DayStats) -> String {
    format_metric_exact_in(i18n::language(), metric, value, stats)
}

fn format_metric_exact_in(
    language: Language,
    metric: Metric,
    value: u64,
    stats: &DayStats,
) -> String {
    match metric {
        Metric::Contributions => {
            let unit = if value == 1 {
                "contribution"
            } else {
                "contributions"
            };
            format!(
                "{} {}",
                format_grouped_in(language, value),
                word(language, unit)
            )
        }
        Metric::Lines => format!(
            "+{} / -{}",
            format_grouped_in(language, stats.added),
            format_grouped_in(language, stats.removed)
        ),
        Metric::Tokens => format!(
            "{} {}",
            format_grouped_in(language, value),
            word(language, "tokens")
        ),
        Metric::Cost => format_cost_micros_in(language, value),
    }
}

/// Formats an integer with locale-appropriate thousands separators (`12,345` in EN, `12.345` in PT).
pub fn format_grouped(n: u64) -> String {
    format_grouped_in(i18n::language(), n)
}

fn format_grouped_in(language: Language, n: u64) -> String {
    let sep = match language {
        Language::English => ',',
        Language::Portuguese => '.',
    };
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(sep);
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_fits_within_bounds_across_window_widths() {
        for width in [520.0, 720.0, 880.0, 1200.0] {
            let size = Size::new(width, 140.0);
            let layout = HeatmapLayout::compute(size, 371);
            assert!(layout.cell >= MIN_CELL_SIZE);
            assert!(
                layout.total_width() <= size.width + 0.5,
                "grid width {} exceeded canvas width {} at cell={}",
                layout.total_width(),
                size.width,
                layout.cell
            );
        }
    }

    #[test]
    fn hit_test_round_trips_every_cell_and_rejects_gaps() {
        let size = Size::new(860.0, 140.0);
        let num_days = 368;
        let layout = HeatmapLayout::compute(size, num_days);

        for idx in [0, 1, 6, 7, 180, num_days - 1] {
            let rect = layout.cell_rect(idx);
            let center = Point::new(rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
            assert_eq!(layout.hit_test(center, num_days), Some(idx));
        }

        // Point in the gap to the right of cell 0.
        let r0 = layout.cell_rect(0);
        let in_gap = Point::new(r0.x + r0.width + layout.gap * 0.5, r0.y + r0.height * 0.5);
        assert_eq!(layout.hit_test(in_gap, num_days), None);

        // Point beyond the last recorded day in the final column.
        let after_last = layout.cell_rect(num_days);
        let center = Point::new(
            after_last.x + after_last.width * 0.5,
            after_last.y + after_last.height * 0.5,
        );
        assert_eq!(layout.hit_test(center, num_days), None);

        // Point in left margin.
        assert_eq!(layout.hit_test(Point::new(4.0, 40.0), num_days), None);
    }

    #[test]
    fn level_colors_are_distinct_in_both_themes() {
        for is_light in [false, true] {
            let colors: Vec<[u8; 4]> = (0..=4)
                .map(|l| level_color(l, is_light).into_rgba8())
                .collect();
            for i in 0..colors.len() {
                for j in (i + 1)..colors.len() {
                    assert_ne!(colors[i], colors[j], "levels {i} and {j} collided");
                }
            }
        }
    }

    #[test]
    fn month_labels_are_spaced_and_stay_inside_columns() {
        let start = NaiveDate::from_ymd_opt(2025, 12, 28).unwrap();
        let labels = month_labels(start, 365);
        assert!(
            labels.len() >= 10,
            "expected ~12 month labels, got {labels:?}"
        );
        for pair in labels.windows(2) {
            assert!(
                pair[1].0 >= pair[0].0 + 3,
                "overlapping month labels: {pair:?}"
            );
        }
    }

    #[test]
    fn tooltip_dates_and_metrics_follow_active_language() {
        let date = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        let stats = DayStats {
            added: 1_234,
            removed: 56,
            ..DayStats::default()
        };

        let en = Language::English;
        assert_eq!(format_short_date_in(en, date), "Dec 27, 2026");
        assert_eq!(format_grouped_in(en, 12_345), "12,345");
        assert_eq!(
            format_metric_exact_in(en, Metric::Contributions, 1, &stats),
            "1 contribution"
        );
        assert_eq!(
            format_metric_exact_in(en, Metric::Contributions, 12, &stats),
            "12 contributions"
        );
        assert_eq!(
            format_metric_exact_in(en, Metric::Tokens, 1_500, &stats),
            "1,500 tokens"
        );
        assert_eq!(
            format_metric_exact_in(en, Metric::Cost, 1_500_000, &stats),
            "$1.50"
        );

        let pt = Language::Portuguese;
        assert_eq!(format_short_date_in(pt, date), "27 Dez 2026");
        assert_eq!(format_grouped_in(pt, 12_345), "12.345");
        assert_eq!(
            format_metric_exact_in(pt, Metric::Contributions, 1, &stats),
            "1 contribuição"
        );
        assert_eq!(
            format_metric_exact_in(pt, Metric::Contributions, 12, &stats),
            "12 contribuições"
        );
        assert_eq!(
            format_metric_exact_in(pt, Metric::Tokens, 1_500, &stats),
            "1.500 tokens"
        );
        assert_eq!(
            format_metric_exact_in(pt, Metric::Cost, 1_500_000, &stats),
            "$1,50"
        );
    }

    #[test]
    fn nice_ceil_rounds_up_to_readable_axis_values() {
        assert_eq!(nice_ceil(0), 2);
        assert_eq!(nice_ceil(7), 10);
        assert_eq!(nice_ceil(14), 20);
        assert_eq!(nice_ceil(5), 10);
        assert_eq!(nice_ceil(23), 50);
        assert_eq!(nice_ceil(2_100), 2_500);
        for max in [3, 99, 101, 12_345, 987_654_321] {
            assert!(nice_ceil(max) >= max);
        }
    }

    #[test]
    fn bar_layout_fits_every_bar_and_shares_the_lines_scale() {
        let size = Size::new(300.0, 160.0);
        for count in [12usize, 14, 30] {
            let layout = BarLayout::compute(size, count, false);
            assert!(layout.center_x(count - 1) + layout.bar_width() * 0.5 <= size.width);
            assert_eq!(layout.baseline, layout.plot.y + layout.plot.height);
            let inside = Point::new(layout.center_x(count - 1), layout.baseline - 1.0);
            assert_eq!(layout.hit_test(inside, count), Some(count - 1));
            assert_eq!(layout.hit_test(Point::new(1.0, 1.0), count), None);
        }
        let lines = BarLayout::compute(size, 30, true);
        assert_eq!(lines.baseline, lines.plot.y + lines.plot.height * 0.5);
        assert_eq!(lines.height(10, 10), lines.span);
        assert_eq!(lines.height(0, 10), 0.0);
        assert_eq!(lines.height(1, 1_000_000), 2.0);
    }

    #[test]
    fn axis_labels_are_thinned_when_slots_are_narrow() {
        assert_eq!(label_step(60.0, 45.0), 1);
        assert_eq!(label_step(10.0, 45.0), 5);
    }
}
