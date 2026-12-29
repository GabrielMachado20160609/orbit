//! CSV and JSON export. No hashes, credits or cursors leave the store.

use std::fmt::Write;

use serde::Serialize;

use super::{ActivityStore, DayStats};

#[derive(Serialize)]
struct Day<'a> {
    date: String,
    project: &'a str,
    #[serde(flatten)]
    stats: DayStats,
}

#[derive(Serialize)]
struct Export<'a> {
    version: u32,
    tracked_since: Option<String>,
    days: Vec<Day<'a>>,
}

/// Quotes a CSV field; names a spreadsheet would read as a formula get a leading `'`.
pub fn csv_field(text: &str) -> String {
    let guard = if text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        "'"
    } else {
        ""
    };
    let text = format!("{guard}{text}");
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text
    }
}

impl ActivityStore {
    fn export_days(&self) -> Vec<Day<'_>> {
        self.days()
            .into_iter()
            .map(|((date, project), stats)| Day {
                date: date.to_string(),
                project: self.projects.get(&project).map_or("", String::as_str),
                stats,
            })
            .collect()
    }

    /// One row per day and project.
    pub fn export_csv(&self) -> String {
        let mut out = String::from(
            "date,project,commits,turns,flow_nodes,files,added,removed,generated_lines,tokens,cost_micros\n",
        );
        for day in self.export_days() {
            let s = &day.stats;
            let _ = writeln!(
                out,
                "{},{},{},{},{},{},{},{},{},{},{}",
                day.date,
                csv_field(day.project),
                s.commits,
                s.turns,
                s.flow_nodes,
                s.files,
                s.added,
                s.removed,
                s.generated_lines,
                s.tokens,
                s.cost_micros
            );
        }
        out
    }

    /// `{version, tracked_since, days}`.
    pub fn export_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(&Export {
            version: self.version,
            tracked_since: self.tracked_since.map(|day| day.to_string()),
            days: self.export_days(),
        })
    }
}
