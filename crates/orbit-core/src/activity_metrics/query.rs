//! Heatmap, streaks, daily and monthly series.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{Datelike, Days, Months, NaiveDate};

use super::{ActivityStore, DayStats, ProjectKey};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Metric {
    /// Commits plus agent turns.
    #[default]
    Contributions,
    Lines,
    Tokens,
    Cost,
}

impl Metric {
    pub fn value(self, stats: &DayStats) -> u64 {
        match self {
            Metric::Contributions => stats.contributions(),
            Metric::Lines => stats.added.saturating_add(stats.removed),
            Metric::Tokens => stats.tokens,
            Metric::Cost => stats.cost_micros,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum DailyRange {
    #[default]
    D14,
    D30,
}

impl DailyRange {
    pub fn days(self) -> u64 {
        match self {
            DailyRange::D14 => 14,
            DailyRange::D30 => 30,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Query {
    pub today: NaiveDate,
    pub project: Option<ProjectKey>,
    pub metric: Metric,
    pub daily: DailyRange,
}

/// Dense, zero-filled rows from `start`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Series {
    pub start: NaiveDate,
    pub rows: Vec<DayStats>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heatmap {
    /// The Sunday 52 weeks before the current week.
    pub start: NaiveDate,
    /// One value per day, from `start` to today.
    pub values: Vec<u64>,
    /// 0 to 4, parallel to `values`.
    pub levels: Vec<u8>,
    pub current_streak: u32,
    pub longest_streak: u32,
    /// Days of the window with at least one contribution.
    pub active_days: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Insights {
    pub heatmap: Heatmap,
    pub daily: Series,
    /// 12 calendar months including the current one; `files` adds up daily distinct counts.
    pub monthly: Series,
    /// Sum of the heatmap window.
    pub totals: DayStats,
    pub tracked_since: Option<NaiveDate>,
}

/// Level 0 is zero. Otherwise 1 plus the quartile cutoffs strictly below the value; with fewer
/// than 4 distinct values, `ceil(4 * v / max)`.
pub fn quartile_levels(values: &[u64]) -> Vec<u8> {
    let mut sorted: Vec<u64> = values.iter().copied().filter(|&v| v > 0).collect();
    sorted.sort_unstable();
    let Some(&max) = sorted.last() else {
        return vec![0; values.len()];
    };
    let distinct = sorted.iter().collect::<BTreeSet<_>>().len();
    // Nearest-rank percentiles of the non-zero days.
    let cutoffs = [1, 2, 3].map(|q| sorted[(q * sorted.len()).div_ceil(4) - 1]);
    values
        .iter()
        .map(|&value| {
            if value == 0 {
                0
            } else if distinct < 4 {
                (u128::from(value) * 4).div_ceil(u128::from(max)) as u8
            } else {
                1 + cutoffs.iter().filter(|&&cut| cut < value).count() as u8
            }
        })
        .collect()
}

/// Current and longest run of consecutive days. An empty today does not break the current one.
fn streaks(active: &BTreeSet<NaiveDate>, today: NaiveDate) -> (u32, u32) {
    let mut longest = 0;
    let mut run = 0;
    let mut previous: Option<NaiveDate> = None;
    for &day in active.range(..=today) {
        run = if previous.and_then(|p| p.succ_opt()) == Some(day) {
            run + 1
        } else {
            1
        };
        longest = longest.max(run);
        previous = Some(day);
    }
    let mut current = 0;
    let mut cursor = if active.contains(&today) {
        Some(today)
    } else {
        today.pred_opt()
    };
    while let Some(day) = cursor.filter(|day| active.contains(day)) {
        current += 1;
        cursor = day.pred_opt();
    }
    (current, longest)
}

fn dense(by_day: &BTreeMap<NaiveDate, DayStats>, start: NaiveDate, today: NaiveDate) -> Series {
    let rows = start
        .iter_days()
        .take_while(|day| *day <= today)
        .map(|day| by_day.get(&day).cloned().unwrap_or_default())
        .collect();
    Series { start, rows }
}

impl ActivityStore {
    pub fn insights(&self, q: &Query) -> Insights {
        let mut by_day: BTreeMap<NaiveDate, DayStats> = BTreeMap::new();
        for ((day, project), stats) in self.days() {
            if q.project.as_ref().is_none_or(|wanted| *wanted == project) {
                by_day.entry(day).or_default().add(&stats);
            }
        }
        let today = q.today;
        let sunday = today - Days::new(u64::from(today.weekday().num_days_from_sunday()));
        let window = dense(&by_day, sunday - Days::new(52 * 7), today);
        let values: Vec<u64> = window.rows.iter().map(|r| q.metric.value(r)).collect();
        let mut totals = DayStats::default();
        for row in &window.rows {
            totals.add(row);
        }
        let active: BTreeSet<NaiveDate> = by_day
            .iter()
            .filter(|(_, stats)| stats.contributions() > 0)
            .map(|(day, _)| *day)
            .collect();
        let (current_streak, longest_streak) = streaks(&active, today);
        let heatmap = Heatmap {
            start: window.start,
            levels: quartile_levels(&values),
            values,
            current_streak,
            longest_streak,
            active_days: active.range(window.start..=today).count() as u32,
        };
        let daily = dense(&by_day, today - Days::new(q.daily.days() - 1), today);

        let first = today.with_day(1).unwrap_or(today) - Months::new(11);
        let mut rows = vec![DayStats::default(); 12];
        for (day, stats) in by_day.range(first..=today) {
            let month =
                (day.year() - first.year()) * 12 + day.month() as i32 - first.month() as i32;
            if let Some(row) = usize::try_from(month).ok().and_then(|m| rows.get_mut(m)) {
                row.add(stats);
            }
        }
        Insights {
            heatmap,
            daily,
            monthly: Series { start: first, rows },
            totals,
            tracked_since: self.tracked_since,
        }
    }
}
