use chrono::{Datelike, Days, NaiveDate};

use super::*;

fn date(text: &str) -> NaiveDate {
    text.parse().unwrap()
}

fn project() -> ProjectKey {
    ProjectKey::from_path(Path::new("/work/orbit"))
}

fn entry(day: &str) -> SourceEntry {
    SourceEntry::new(date(day), project())
}

fn file(path: &str, added: u64, removed: u64) -> CommittedFile {
    CommittedFile {
        path: path.to_string(),
        added,
        removed,
        ..CommittedFile::default()
    }
}

fn edit(store: &mut ActivityStore, day: &str, files: &[CommittedFile]) -> bool {
    store.record_edit(
        &format!("editor:p:{day}:w"),
        entry(day),
        Some("wt"),
        files,
        date(day),
    )
}

fn commit(store: &mut ActivityStore, oid: &str, day: &str, files: &[CommittedFile]) -> bool {
    store.record_commit(oid, entry(day), "wt", files, true, date(day))
}

fn total(store: &ActivityStore, day: &str) -> DayStats {
    store
        .days()
        .get(&(date(day), project()))
        .cloned()
        .unwrap_or_default()
}

fn query(today: &str, metric: Metric) -> Query {
    Query {
        today: date(today),
        project: None,
        metric,
        daily: DailyRange::D30,
    }
}

fn contribute(store: &mut ActivityStore, day: NaiveDate) {
    let mut entry = SourceEntry::new(day, project());
    entry.stats.turns = 1;
    store.record(&format!("agent:s:{day}"), entry, WriteMode::Add, day);
}

#[test]
fn edit_then_commit_on_the_same_day_counts_once() {
    let mut store = ActivityStore::new();
    edit(&mut store, "2026-03-02", &[file("a.rs", 10, 0)]);
    commit(&mut store, "c1", "2026-03-02", &[file("a.rs", 10, 0)]);
    let day = total(&store, "2026-03-02");
    assert_eq!((day.added, day.commits, day.files), (10, 1, 1));
    assert!(store.credits.is_empty());
}

#[test]
fn edit_then_commit_across_days_keeps_lines_on_the_edit_day() {
    let mut store = ActivityStore::new();
    edit(&mut store, "2026-03-02", &[file("a.rs", 10, 2)]);
    commit(&mut store, "c1", "2026-03-03", &[file("a.rs", 10, 2)]);
    let monday = total(&store, "2026-03-02");
    let tuesday = total(&store, "2026-03-03");
    assert_eq!((monday.added, monday.removed, monday.commits), (10, 2, 0));
    assert_eq!((tuesday.added, tuesday.removed, tuesday.commits), (0, 0, 1));
}

#[test]
fn lines_typed_outside_orbit_are_counted_as_commit_surplus() {
    let mut store = ActivityStore::new();
    edit(&mut store, "2026-03-02", &[file("a.rs", 10, 0)]);
    commit(&mut store, "c1", "2026-03-02", &[file("a.rs", 15, 0)]);
    assert_eq!(total(&store, "2026-03-02").added, 15);
}

#[test]
fn partial_staging_keeps_the_credit_of_the_unstaged_lines() {
    let mut store = ActivityStore::new();
    edit(&mut store, "2026-03-02", &[file("a.rs", 10, 0)]);
    let mut part = file("a.rs", 4, 0);
    part.still_dirty = true;
    commit(&mut store, "c1", "2026-03-02", &[part]);
    commit(&mut store, "c2", "2026-03-02", &[file("a.rs", 6, 0)]);
    let day = total(&store, "2026-03-02");
    assert_eq!((day.added, day.commits), (10, 2));
}

#[test]
fn amend_never_adds_a_commit_for_a_known_or_unknown_one() {
    let mut store = ActivityStore::new();
    commit(&mut store, "c1", "2026-03-02", &[file("a.rs", 10, 0)]);
    store.record_commit(
        "c2",
        entry("2026-03-02"),
        "wt",
        &[file("a.rs", 3, 1)],
        false,
        date("2026-03-02"),
    );
    let known = total(&store, "2026-03-02");
    assert_eq!((known.commits, known.added, known.removed), (1, 13, 1));

    let mut unknown = ActivityStore::new();
    unknown.record_commit(
        "c9",
        entry("2026-03-02"),
        "wt",
        &[file("a.rs", 3, 0)],
        false,
        date("2026-03-02"),
    );
    let day = total(&unknown, "2026-03-02");
    assert_eq!((day.commits, day.added), (0, 3));
}

#[test]
fn the_same_commit_is_recorded_once_and_consumes_no_credit_again() {
    let mut store = ActivityStore::new();
    assert!(commit(
        &mut store,
        "c1",
        "2026-03-02",
        &[file("a.rs", 2, 0)]
    ));
    edit(&mut store, "2026-03-02", &[file("a.rs", 5, 0)]);
    assert!(!commit(
        &mut store,
        "c1",
        "2026-03-02",
        &[file("a.rs", 2, 0)]
    ));
    assert_eq!(total(&store, "2026-03-02").commits, 1);
    assert_eq!(store.credits["wt"][&PathKey::new("a.rs")].added, 5);
}

#[test]
fn replace_keeps_the_first_day_and_add_accumulates() {
    let mut store = ActivityStore::new();
    let mut first = entry("2026-03-02");
    first.stats.added = 10;
    store.record("flow:r:n", first, WriteMode::Replace, date("2026-03-02"));
    let mut again = entry("2026-03-03");
    again.stats.added = 12;
    store.record("flow:r:n", again, WriteMode::Replace, date("2026-03-03"));
    assert_eq!(total(&store, "2026-03-02").added, 12);
    assert_eq!(total(&store, "2026-03-03").added, 0);
}

#[test]
fn a_rename_takes_the_credit_of_the_old_path() {
    let mut store = ActivityStore::new();
    edit(&mut store, "2026-03-02", &[file("old.rs", 4, 0)]);
    let mut moved = file("new.rs", 4, 0);
    moved.old_path = Some("old.rs".to_string());
    commit(&mut store, "c1", "2026-03-02", &[moved]);
    assert_eq!(total(&store, "2026-03-02").added, 4);
}

#[test]
fn binary_huge_and_generated_files() {
    let mut store = ActivityStore::new();
    let mut binary = file("logo.png", 0, 0);
    binary.binary = true;
    let mut lock = file("Cargo.lock", 7, 3);
    lock.generated = is_generated_path(&lock.path);
    commit(
        &mut store,
        "c1",
        "2026-03-02",
        &[binary, lock, file("data.sql", 6_000, 0), file("a.rs", 1, 0)],
    );
    let day = total(&store, "2026-03-02");
    assert_eq!(
        (day.files, day.added, day.removed, day.generated_lines),
        (4, 1, 0, 6_010)
    );
    for path in ["a/dist/x.js", "vendor/y.go", "app.min.js", "yarn.lock"] {
        assert!(is_generated_path(path), "{path}");
    }
    for path in ["distance.rs", "src/vendor.rs", "lock.rs", "admin.js"] {
        assert!(!is_generated_path(path), "{path}");
    }
}

#[test]
fn facts_of_frozen_days_are_ignored() {
    let mut store = ActivityStore::new();
    edit(&mut store, "2026-03-02", &[file("a.rs", 10, 0)]);
    store.maintain(date("2026-03-17"));
    assert!(store.open.is_empty());
    assert_eq!(total(&store, "2026-03-02").added, 10);
    assert_eq!(total(&store, "2026-03-02").files, 1);

    let mut late = entry("2026-03-02");
    late.stats.turns = 1;
    // Even if the clock moves back, a frozen day stays closed.
    assert!(!store.record("agent:late", late, WriteMode::Add, date("2026-03-03")));
    assert!(!commit(
        &mut store,
        "c1",
        "2026-03-02",
        &[file("a.rs", 1, 0)]
    ));
    let mut future = entry("2026-03-20");
    future.stats.turns = 1;
    assert!(!store.record("agent:f", future, WriteMode::Add, date("2026-03-17")));
}

#[test]
fn old_days_and_credits_expire() {
    let mut store = ActivityStore::new();
    edit(&mut store, "2026-03-02", &[file("a.rs", 1, 0)]);
    store.maintain(date("2026-04-02"));
    assert!(store.credits.is_empty());
    store.maintain(date("2026-03-02") + Days::new(801));
    assert!(store.frozen.is_empty());
}

#[test]
fn merge_unites_open_entries_without_double_counting() {
    let mut mine = ActivityStore::new();
    edit(&mut mine, "2026-03-02", &[file("a.rs", 10, 0)]);
    let base = mine.clone();

    // Another process commits the edited file and records a turn.
    let mut disk = base.clone();
    commit(&mut disk, "c1", "2026-03-02", &[file("a.rs", 10, 0)]);
    contribute(&mut disk, date("2026-03-02"));

    mine.merge(disk.clone(), &base);
    mine.merge(disk, &base);
    let day = total(&mine, "2026-03-02");
    assert_eq!((day.added, day.commits, day.turns), (10, 1, 1));
    // The credit the other process consumed does not come back.
    assert!(mine.credits.is_empty());
}

#[test]
fn merge_with_a_side_that_froze_the_day() {
    let mut mine = ActivityStore::new();
    edit(&mut mine, "2026-03-02", &[file("a.rs", 10, 0)]);
    let base = mine.clone();
    let mut disk = base.clone();
    disk.maintain(date("2026-03-20"));
    mine.merge(disk, &base);
    assert!(mine.open.is_empty());
    assert_eq!(total(&mine, "2026-03-02").added, 10);
}

#[test]
fn clear_is_not_undone_by_a_merge() {
    let mut mine = ActivityStore::new();
    edit(&mut mine, "2026-03-02", &[file("a.rs", 10, 0)]);
    let stale = mine.clone();
    let base = mine.clone();
    mine.clear();
    mine.merge(stale, &base);
    assert!(mine.days().is_empty() && mine.credits.is_empty() && mine.projects.is_empty());

    // The other side cleared: its empty store wins.
    let mut old = base.clone();
    old.merge(mine.clone(), &base);
    assert!(old.days().is_empty());
}

#[test]
fn save_and_load_round_trip_and_the_unreadable_file_is_preserved() {
    let dir = std::env::temp_dir().join(format!("orbit-activity-{}", uuid::Uuid::new_v4()));
    let path = dir.join(FILE_NAME);
    assert_eq!(load(&path).unwrap(), Loaded::Missing);
    let mut store = ActivityStore::new();
    edit(&mut store, "2026-03-02", &[file("a.rs", 10, 0)]);
    save(&path, &store).unwrap();
    assert_eq!(load(&path).unwrap(), Loaded::Store(Box::new(store.clone())));
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("a.rs") && !text.contains("/work"), "{text}");

    for (content, bad) in [
        ("{broken", "activity.json.bad"),
        ("[]", "activity.json.bad.1"),
    ] {
        std::fs::write(&path, content).unwrap();
        assert_eq!(load(&path).unwrap(), Loaded::SetAside(dir.join(bad)));
        assert_eq!(std::fs::read_to_string(dir.join(bad)).unwrap(), content);
        assert!(!path.exists());
    }
    // A newer format is left where it is.
    std::fs::write(&path, r#"{"version":2}"#).unwrap();
    assert!(load(&path).is_err() && path.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn streaks_and_windows_across_dst_and_leap_day() {
    let mut store = ActivityStore::new();
    // 8 March 2026 starts DST in the US; calendar days do not care.
    let today = date("2028-03-01");
    for text in ["2028-02-27", "2028-02-28", "2028-02-29"] {
        contribute(&mut store, date(text));
    }
    let insights = store.insights(&query("2028-03-01", Metric::Contributions));
    let heat = &insights.heatmap;
    // An empty today does not break the streak.
    assert_eq!(
        (heat.current_streak, heat.longest_streak, heat.active_days),
        (3, 3, 3)
    );
    assert_eq!(heat.start, date("2027-02-28"));
    assert_eq!(heat.start.weekday(), chrono::Weekday::Sun);
    assert_eq!(
        heat.values.len() as i64,
        (today - heat.start).num_days() + 1
    );
    assert_eq!(insights.daily.start, date("2028-02-01"));
    assert_eq!(insights.daily.rows.len(), 30);
    assert_eq!(insights.daily.rows[28].turns, 1);
    assert_eq!(insights.monthly.start, date("2027-04-01"));
    assert_eq!(insights.monthly.rows.len(), 12);
    assert_eq!(
        (
            insights.monthly.rows[10].turns,
            insights.monthly.rows[11].turns
        ),
        (3, 0)
    );

    let mut dst = ActivityStore::new();
    for text in ["2026-03-07", "2026-03-08", "2026-03-09"] {
        contribute(&mut dst, date(text));
    }
    let heat = dst
        .insights(&query("2026-03-09", Metric::Contributions))
        .heatmap;
    assert_eq!(heat.current_streak, 3);
    for offset in 0..7 {
        let today = date("2026-03-08") + Days::new(offset);
        let len = dst
            .insights(&query(&today.to_string(), Metric::Contributions))
            .heatmap
            .values
            .len();
        assert_eq!(len as u64, 365 + offset);
    }
}

#[test]
fn levels_use_quartiles_or_a_linear_scale() {
    assert_eq!(
        quartile_levels(&[0, 1, 2, 3, 4, 5, 6, 7, 8]),
        [0, 1, 1, 2, 2, 3, 3, 4, 4]
    );
    assert_eq!(quartile_levels(&[0, 1, 4, 8]), [0, 1, 2, 4]);
    assert_eq!(quartile_levels(&[0, 0]), [0, 0]);
    assert_eq!(quartile_levels(&[5]), [4]);
}

#[test]
fn queries_filter_by_project_and_metric() {
    let mut store = ActivityStore::new();
    edit(&mut store, "2026-03-02", &[file("a.rs", 10, 2)]);
    let mut q = query("2026-03-02", Metric::Lines);
    assert_eq!(store.insights(&q).heatmap.values.last(), Some(&12));
    // Lines alone are not a contribution.
    assert_eq!(store.insights(&q).heatmap.current_streak, 0);
    q.project = Some(ProjectKey::from_path(Path::new("/elsewhere")));
    assert_eq!(store.insights(&q).totals, DayStats::default());
}

#[test]
fn export_hides_hashes_and_defuses_formulas() {
    let mut store = ActivityStore::new();
    store.name_project(&project(), "=cmd|'/c calc'!A1,x", None);
    commit(&mut store, "deadbeef", "2026-03-02", &[file("a.rs", 1, 0)]);
    let csv = store.export_csv();
    assert!(
        csv.contains("2026-03-02,\"'=cmd|'/c calc'!A1,x\",1,0,0,1,1,0,0,0,0"),
        "{csv}"
    );
    for name in ["+a", "-a", "@a"] {
        assert_eq!(csv_field(name), format!("'{name}"));
    }
    let json = store.export_json().unwrap();
    assert!(json.contains("\"tracked_since\": \"2026-03-02\""), "{json}");
    assert!(!json.contains("deadbeef") && !json.contains(&project().0));
    store.clear();
    assert_eq!(store.export_csv().lines().count(), 1);
}

#[test]
fn same_named_projects_show_their_parent_folder() {
    let mut store = ActivityStore::new();
    let (a, b) = (ProjectKey("a".into()), ProjectKey("b".into()));
    store.name_project(&a, "api", Some("work"));
    store.name_project(&b, "api", Some("home"));
    store.name_project(&a, "api", Some("work"));
    assert_eq!(store.projects[&a], "work/api");
    assert_eq!(store.projects[&b], "home/api");
}
