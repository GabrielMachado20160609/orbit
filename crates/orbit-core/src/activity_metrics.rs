//! Activity Insights: the daily record of commits, agent turns and changed lines.
//!
//! This module is pure: no git, no threads, and the clock is passed in as `today`. The caller
//! (the recorder in `orbit-host`) measures diffs and tells the store what happened.
//!
//! No plain paths, messages, branches or emails are stored: projects, worktrees and files are
//! identified by truncated SHA-256 hashes. Those are pseudonyms, not anonymization.

mod export;
mod persist;
mod query;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use chrono::{Duration, NaiveDate};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use export::csv_field;
pub use persist::{load, save, Loaded};
pub use query::{quartile_levels, DailyRange, Heatmap, Insights, Metric, Query, Series};

/// File name inside the Orbit configuration folder.
pub const FILE_NAME: &str = "activity.json";
/// Format version written to the file.
pub const VERSION: u32 = 1;
/// Days still mutable, counted back from today.
pub const OPEN_DAYS: i64 = 14;
/// Days of history kept; allows year over year comparisons.
pub const KEEP_DAYS: i64 = 800;
/// How long an edit waits for the commit that includes it.
pub const CREDIT_DAYS: i64 = 30;
/// Distinct file keys kept per source entry.
pub const MAX_FILES: usize = 2_000;
/// Changed lines in one file above which they are treated as generated.
pub const HUGE_FILE_LINES: u64 = 5_000;

/// Counters of one day in one project.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DayStats {
    pub commits: u32,
    pub turns: u32,
    pub flow_nodes: u32,
    /// Distinct files within one (day, project).
    pub files: u32,
    pub added: u64,
    pub removed: u64,
    /// Lines of generated or huge files; never part of the headline numbers.
    pub generated_lines: u64,
    pub tokens: u64,
    pub cost_micros: u64,
}

macro_rules! each_counter {
    ($target:ident, $other:ident, $op:ident) => {
        $target.commits = $target.commits.$op($other.commits);
        $target.turns = $target.turns.$op($other.turns);
        $target.flow_nodes = $target.flow_nodes.$op($other.flow_nodes);
        $target.files = $target.files.$op($other.files);
        $target.added = $target.added.$op($other.added);
        $target.removed = $target.removed.$op($other.removed);
        $target.generated_lines = $target.generated_lines.$op($other.generated_lines);
        $target.tokens = $target.tokens.$op($other.tokens);
        $target.cost_micros = $target.cost_micros.$op($other.cost_micros);
    };
}

impl DayStats {
    /// Commits plus agent turns: the default metric and the basis of streaks.
    pub fn contributions(&self) -> u64 {
        u64::from(self.commits) + u64::from(self.turns)
    }

    pub(crate) fn add(&mut self, other: &DayStats) {
        each_counter!(self, other, saturating_add);
    }

    pub(crate) fn max_with(&mut self, other: &DayStats) {
        each_counter!(self, other, max);
    }
}

fn short_hash(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Hash of the canonical git common folder of a project (or of a plain folder).
#[derive(Debug, Default, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProjectKey(pub String);

impl ProjectKey {
    /// `path` must already be canonical.
    pub fn from_path(path: &Path) -> Self {
        Self(short_hash(&path.to_string_lossy()))
    }
}

/// Hash of a path relative to its repository (or folder).
#[derive(Debug, Default, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PathKey(pub String);

impl PathKey {
    pub fn new(relative: &str) -> Self {
        Self(short_hash(&relative.replace('\\', "/")))
    }
}

/// Identifier of one worktree, used to keep the credits of each checkout apart.
pub fn worktree_key(root: &Path) -> String {
    short_hash(&root.to_string_lossy())
}

/// What one source (a commit, an agent session on a day, an editor on a day) contributed.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SourceEntry {
    pub day: NaiveDate,
    pub project: ProjectKey,
    /// `files` is unused here; see [`SourceEntry::files`].
    pub stats: DayStats,
    pub files: BTreeSet<PathKey>,
    pub files_overflow: u32,
}

impl SourceEntry {
    pub fn new(day: NaiveDate, project: ProjectKey) -> Self {
        Self {
            day,
            project,
            ..Self::default()
        }
    }

    pub fn touch(&mut self, file: PathKey) {
        if self.files.contains(&file) {
            return;
        }
        if self.files.len() < MAX_FILES {
            self.files.insert(file);
        } else {
            self.files_overflow = self.files_overflow.saturating_add(1);
        }
    }

    /// Counts the lines of one file, keeping generated and huge files out of the headline.
    pub fn count_lines(&mut self, added: u64, removed: u64, generated: bool) {
        let total = added.saturating_add(removed);
        if generated {
            self.stats.generated_lines = self.stats.generated_lines.saturating_add(total);
        } else {
            self.stats.added = self.stats.added.saturating_add(added);
            self.stats.removed = self.stats.removed.saturating_add(removed);
        }
    }

    fn append(&mut self, other: SourceEntry) {
        self.stats.add(&other.stats);
        self.files_overflow = self.files_overflow.saturating_add(other.files_overflow);
        for file in other.files {
            self.touch(file);
        }
    }

    fn max_with(&mut self, other: &SourceEntry) {
        self.stats.max_with(&other.stats);
        self.files_overflow = self.files_overflow.max(other.files_overflow);
        for file in &other.files {
            self.touch(file.clone());
        }
    }
}

/// How a fact with a source id that already exists is applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteMode {
    /// Commits: the first record wins.
    InsertOnce,
    /// Cumulative measurements (Flow nodes, conversations): the new value wins, on the first day.
    Replace,
    /// Increments (agent turns, editor saves).
    Add,
}

/// Lines captured from an edit and not yet seen in a commit.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Credit {
    pub added: u64,
    pub removed: u64,
    pub day: NaiveDate,
}

/// Last cumulative values of agents that only report totals.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cursor {
    pub tokens: u64,
    pub cost_micros: u64,
}

/// One file of a commit, as measured by the caller.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CommittedFile {
    /// Path relative to the repository.
    pub path: String,
    /// Previous path, for renames.
    pub old_path: Option<String>,
    pub added: u64,
    pub removed: u64,
    pub binary: bool,
    pub generated: bool,
    /// The worktree still has changes in this file after the commit (partial staging).
    pub still_dirty: bool,
}

/// Lockfiles, minified files and vendored or built folders.
pub fn is_generated_path(path: &str) -> bool {
    const LOCKFILES: [&str; 8] = [
        "package-lock.json",
        "pnpm-lock.yaml",
        "npm-shrinkwrap.json",
        "go.sum",
        "bun.lockb",
        "packages.lock.json",
        "gradle.lockfile",
        "Package.resolved",
    ];
    let path = path.replace('\\', "/");
    let mut parts: Vec<&str> = path.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    parts.iter().any(|part| matches!(*part, "dist" | "vendor"))
        || name.ends_with(".lock")
        || LOCKFILES.contains(&name)
        || name.to_ascii_lowercase().contains(".min.")
}

/// The whole record, as persisted in `activity.json`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ActivityStore {
    pub version: u32,
    /// Incremented by [`ActivityStore::clear`], so a merge never brings cleared data back.
    pub epoch: u64,
    pub tracked_since: Option<NaiveDate>,
    pub backfill_version: u32,
    /// Display name only.
    pub projects: BTreeMap<ProjectKey, String>,
    pub frozen: BTreeMap<NaiveDate, BTreeMap<ProjectKey, DayStats>>,
    /// By source id.
    pub open: BTreeMap<String, SourceEntry>,
    /// By worktree, then file.
    pub credits: BTreeMap<String, BTreeMap<PathKey, Credit>>,
    pub cursors: BTreeMap<String, Cursor>,
}

impl ActivityStore {
    pub fn new() -> Self {
        Self {
            version: VERSION,
            ..Self::default()
        }
    }

    /// Whether facts of `day` are still accepted: not frozen and not after tomorrow.
    pub fn accepts(&self, day: NaiveDate, today: NaiveDate) -> bool {
        (today - day).num_days() <= OPEN_DAYS
            && day <= today + Duration::days(1)
            && !self.frozen.contains_key(&day)
    }

    /// Stores what one source contributed. Returns `false` when it was ignored.
    pub fn record(
        &mut self,
        id: &str,
        entry: SourceEntry,
        mode: WriteMode,
        today: NaiveDate,
    ) -> bool {
        if !self.accepts(entry.day, today) {
            return false;
        }
        let day = entry.day;
        match (self.open.get_mut(id), mode) {
            (Some(_), WriteMode::InsertOnce) => return false,
            (Some(old), WriteMode::Replace) => {
                let first_day = old.day;
                *old = entry;
                old.day = first_day;
            }
            (Some(old), WriteMode::Add) => old.append(entry),
            (None, _) => {
                self.open.insert(id.to_string(), entry);
            }
        }
        self.tracked_since = Some(self.tracked_since.map_or(day, |since| since.min(day)));
        true
    }

    /// Remembers the display name of a project; same-named projects also show the parent folder.
    pub fn name_project(&mut self, key: &ProjectKey, name: &str, parent: Option<&str>) {
        let taken = self.projects.iter().any(|(other, label)| {
            other != key && (label == name || label.rsplit('/').next() == Some(name))
        });
        let label = match parent {
            Some(parent) if taken => format!("{parent}/{name}"),
            _ => name.to_string(),
        };
        self.projects.insert(key.clone(), label);
    }

    /// Adds the lines of one captured edit to `entry` and remembers them as credit, so the
    /// commit that includes them does not count them again.
    pub fn record_edit(
        &mut self,
        id: &str,
        mut entry: SourceEntry,
        worktree: Option<&str>,
        files: &[CommittedFile],
        today: NaiveDate,
    ) -> bool {
        if !self.accepts(entry.day, today) {
            return false;
        }
        for file in files {
            let key = PathKey::new(&file.path);
            entry.touch(key.clone());
            let total = file.added.saturating_add(file.removed);
            entry.count_lines(
                file.added,
                file.removed,
                file.generated || total > HUGE_FILE_LINES,
            );
            if let Some(worktree) = worktree {
                self.grant_credit(worktree, key, file.added, file.removed, entry.day);
            }
        }
        self.record(id, entry, WriteMode::Add, today)
    }

    /// Credits lines to a file without counting them (also for work carried between worktrees).
    pub fn grant_credit(
        &mut self,
        worktree: &str,
        file: PathKey,
        added: u64,
        removed: u64,
        day: NaiveDate,
    ) {
        if added == 0 && removed == 0 {
            return;
        }
        let credit = self
            .credits
            .entry(worktree.to_string())
            .or_default()
            .entry(file)
            .or_default();
        credit.added = credit.added.saturating_add(added);
        credit.removed = credit.removed.saturating_add(removed);
        credit.day = credit.day.max(day);
    }

    /// Records a commit (`counts = true`) or an amend (`counts = false`, which only adds the
    /// lines not seen before). Lines already captured by edits are not counted again.
    pub fn record_commit(
        &mut self,
        oid: &str,
        mut entry: SourceEntry,
        worktree: &str,
        files: &[CommittedFile],
        counts: bool,
        today: NaiveDate,
    ) -> bool {
        let id = format!("commit:{oid}");
        if self.open.contains_key(&id) || !self.accepts(entry.day, today) {
            return false;
        }
        entry.stats.commits = u32::from(counts);
        for file in files {
            let key = PathKey::new(&file.path);
            entry.touch(key.clone());
            let credit = self.take_credit(worktree, file, &key);
            let added = file.added.saturating_sub(credit.added);
            let removed = file.removed.saturating_sub(credit.removed);
            let generated =
                file.generated || file.added.saturating_add(file.removed) > HUGE_FILE_LINES;
            entry.count_lines(added, removed, generated);
            if file.still_dirty {
                let added = credit.added.saturating_sub(file.added);
                let removed = credit.removed.saturating_sub(file.removed);
                self.grant_credit(worktree, key, added, removed, credit.day);
            }
        }
        if self.credits.get(worktree).is_some_and(BTreeMap::is_empty) {
            self.credits.remove(worktree);
        }
        self.record(&id, entry, WriteMode::InsertOnce, today)
    }

    /// Removes and returns the credit of a committed file, including the one under its old name.
    fn take_credit(&mut self, worktree: &str, file: &CommittedFile, key: &PathKey) -> Credit {
        let Some(credits) = self.credits.get_mut(worktree) else {
            return Credit::default();
        };
        let mut total = credits.remove(key).unwrap_or_default();
        if let Some(old) = &file.old_path {
            if let Some(more) = credits.remove(&PathKey::new(old)) {
                total.added = total.added.saturating_add(more.added);
                total.removed = total.removed.saturating_add(more.removed);
                total.day = total.day.max(more.day);
            }
        }
        total
    }

    /// Distinct files and counters of the given open entries, by (day, project).
    fn fold<'a>(
        entries: impl Iterator<Item = &'a SourceEntry>,
    ) -> BTreeMap<(NaiveDate, ProjectKey), DayStats> {
        let mut folded: BTreeMap<(NaiveDate, ProjectKey), (DayStats, BTreeSet<&PathKey>, u32)> =
            BTreeMap::new();
        for entry in entries {
            let slot = folded
                .entry((entry.day, entry.project.clone()))
                .or_default();
            slot.0.add(&entry.stats);
            slot.1.extend(entry.files.iter());
            slot.2 = slot.2.saturating_add(entry.files_overflow);
        }
        folded
            .into_iter()
            .map(|(key, (mut stats, files, overflow))| {
                stats.files = u32::try_from(files.len())
                    .unwrap_or(u32::MAX)
                    .saturating_add(overflow);
                (key, stats)
            })
            .collect()
    }

    /// Every (day, project) with data, frozen or still open.
    pub fn days(&self) -> BTreeMap<(NaiveDate, ProjectKey), DayStats> {
        let mut days = Self::fold(self.open.values());
        for (day, projects) in &self.frozen {
            for (project, stats) in projects {
                days.entry((*day, project.clone())).or_default().add(stats);
            }
        }
        days
    }

    /// Moves the open entries of the days selected by `pick` into `frozen`.
    fn fold_into_frozen(&mut self, pick: impl Fn(NaiveDate) -> bool) {
        let folded = Self::fold(self.open.values().filter(|entry| pick(entry.day)));
        self.open.retain(|_, entry| !pick(entry.day));
        for ((day, project), stats) in folded {
            self.frozen
                .entry(day)
                .or_default()
                .entry(project)
                .or_default()
                .add(&stats);
        }
    }

    /// Freezes old days and drops what expired.
    pub fn maintain(&mut self, today: NaiveDate) {
        self.fold_into_frozen(|day| (today - day).num_days() > OPEN_DAYS);
        self.frozen
            .retain(|day, _| (today - *day).num_days() <= KEEP_DAYS);
        for credits in self.credits.values_mut() {
            credits.retain(|_, credit| (today - credit.day).num_days() <= CREDIT_DAYS);
        }
        self.credits.retain(|_, credits| !credits.is_empty());
    }

    /// Merges what is on disk into `self`. `base` is the store as last read or written by this
    /// process: credits and cursors it did not change since then follow the disk.
    ///
    /// Open entries are united (per-field maximum for the same id) and frozen days take the
    /// per-field maximum, so merging never counts anything twice.
    pub fn merge(&mut self, disk: ActivityStore, base: &ActivityStore) {
        if disk.epoch > self.epoch {
            *self = disk;
            return;
        }
        if disk.epoch < self.epoch {
            return;
        }
        let mut disk = disk;
        let frozen: BTreeSet<NaiveDate> = self
            .frozen
            .keys()
            .chain(disk.frozen.keys())
            .copied()
            .collect();
        self.fold_into_frozen(|day| frozen.contains(&day));
        disk.fold_into_frozen(|day| frozen.contains(&day));
        for (day, projects) in disk.frozen {
            let mine = self.frozen.entry(day).or_default();
            for (project, stats) in projects {
                mine.entry(project).or_default().max_with(&stats);
            }
        }
        for (id, entry) in disk.open {
            match self.open.get_mut(&id) {
                Some(mine) => mine.max_with(&entry),
                None => {
                    self.open.insert(id, entry);
                }
            }
        }
        for (key, name) in disk.projects {
            self.projects.entry(key).or_insert(name);
        }
        self.tracked_since = [self.tracked_since, disk.tracked_since]
            .into_iter()
            .flatten()
            .min();
        self.backfill_version = self.backfill_version.max(disk.backfill_version);
        self.version = self.version.max(disk.version);

        let worktrees: BTreeSet<String> = self
            .credits
            .keys()
            .chain(disk.credits.keys())
            .cloned()
            .collect();
        for worktree in worktrees {
            let mine = self.credits.remove(&worktree).unwrap_or_default();
            let theirs = disk.credits.remove(&worktree).unwrap_or_default();
            let merged = three_way(mine, theirs, base.credits.get(&worktree));
            if !merged.is_empty() {
                self.credits.insert(worktree, merged);
            }
        }
        self.cursors = three_way(
            std::mem::take(&mut self.cursors),
            disk.cursors,
            Some(&base.cursors),
        );
    }

    /// Forgets everything that was recorded.
    pub fn clear(&mut self) {
        *self = Self {
            epoch: self.epoch.saturating_add(1),
            ..Self::new()
        };
    }
}

/// For each key: what this process changed since `base` wins, otherwise the disk does.
fn three_way<K: Ord + Clone, V: PartialEq>(
    mut mine: BTreeMap<K, V>,
    mut theirs: BTreeMap<K, V>,
    base: Option<&BTreeMap<K, V>>,
) -> BTreeMap<K, V> {
    let keys: BTreeSet<K> = mine.keys().chain(theirs.keys()).cloned().collect();
    keys.into_iter()
        .filter_map(|key| {
            let changed = mine.get(&key) != base.and_then(|base| base.get(&key));
            let value = if changed {
                mine.remove(&key)
            } else {
                theirs.remove(&key)
            };
            value.map(|value| (key, value))
        })
        .collect()
}

#[cfg(test)]
mod tests;
