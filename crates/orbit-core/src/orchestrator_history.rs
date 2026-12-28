//! Persisted history of orchestrator runs (one JSON file per run).
//!
//! Pure core: no UI, no network. Every function is defensive (no panics);
//! unreadable or corrupt files are skipped instead of failing the whole load.

use crate::i18n::{tr, trf};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};

use crate::orchestrator_advisor::{AdvisorPoint, Usage};
use crate::orchestrator_outcome::NodeOutcome;
use crate::orchestrator_plan::{AgentRole, TaskTier};
use crate::orchestrator_run::SubtaskState;
use crate::storage::resolve_config_dir;

/// Environment override for the history directory (tests, screenshots).
pub const HISTORY_DIR_ENV: &str = "ORBIT_ORCHESTRATOR_HISTORY_DIR";
/// Sub-directory of the config dir that holds the run files.
pub const HISTORY_DIR_NAME: &str = "orchestrator-runs";
/// Maximum runs returned by [`load_runs`].
pub const MAX_LOADED_RUNS: usize = 100;

/// One persisted subtask.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubtaskRecord {
    pub id: String,
    pub title: String,
    pub tier: TaskTier,
    pub model: String,
    #[serde(default)]
    pub changes_code: bool,
    pub state: SubtaskState,
    #[serde(default)]
    pub output_tail: Option<String>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    /// Start offset from the beginning of the run (waterfall timeline).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_ms: Option<u64>,
    /// Extra fields needed to rebuild the graph.
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub reason: String,
    /// Provider id that ran this subtask (differs from the run's provider in MANUAL mode).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Tokens and cost reported by the CLI (ADVISOR mode).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    /// Bounded result of the node; absent in runs saved by older versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<NodeOutcome>,
    /// Squad role of the node. A role written by a newer version reads as none.
    #[serde(
        default,
        deserialize_with = "crate::orchestrator_plan::known_role",
        skip_serializing_if = "Option::is_none"
    )]
    pub role: Option<AgentRole>,
    /// Id of the node this one reviewed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviews: Option<String>,
    /// Times the node was reopened by a review.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub review_rounds: u8,
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

/// One persisted advisor call (ADVISOR mode).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdvisorCallRecord {
    pub point: AdvisorPoint,
    /// Subtask id, for a repeated failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtask: Option<String>,
    pub state: SubtaskState,
    /// Provider id and model label used.
    pub provider: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
}

/// ADVISOR part of a persisted run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdvisorRunRecord {
    /// Call limit of the run.
    pub limit: u32,
    #[serde(default)]
    pub calls: Vec<AdvisorCallRecord>,
    /// Totals per role (the planner counts as executor).
    #[serde(default)]
    pub executor_usage: Usage,
    #[serde(default)]
    pub advisor_usage: Usage,
}

/// One persisted orchestrator run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrchestratorRunRecord {
    pub id: String,
    pub task: String,
    /// Provider id (claude, codex, agy, copilot, opencode, qwen).
    pub provider: String,
    /// RFC 3339.
    pub started_at: String,
    #[serde(default)]
    pub finished_at: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    pub subtasks: Vec<SubtaskRecord>,
    /// True when the user stopped the run.
    #[serde(default)]
    pub stopped: bool,
    /// Present for runs made in ADVISOR mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advisor: Option<AdvisorRunRecord>,
}

/// Overall result of a stored run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    Ok,
    Failed,
    Stopped,
}

impl OrchestratorRunRecord {
    /// (finished steps, total steps); finished = Done, Failed or Skipped.
    pub fn progress(&self) -> (usize, usize) {
        let done = self
            .subtasks
            .iter()
            .filter(|s| s.state == SubtaskState::Done)
            .count();
        (done, self.subtasks.len())
    }

    pub fn outcome(&self) -> RunOutcome {
        if self.stopped {
            RunOutcome::Stopped
        } else if self.subtasks.iter().all(|s| s.state == SubtaskState::Done) {
            RunOutcome::Ok
        } else {
            RunOutcome::Failed
        }
    }

    /// Wall-clock duration between start and finish, when both parse.
    pub fn total_duration_ms(&self) -> Option<u64> {
        let a = parse_time(&self.started_at)?;
        let b = parse_time(self.finished_at.as_deref()?)?;
        u64::try_from((b - a).num_milliseconds()).ok()
    }
}

fn parse_time(s: &str) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(s).ok()
}

/// "agora", "ha 5 min", "ha 3 h", "ontem", "ha 4 dias" relative to `now`.
pub fn relative_time(started_at: &str, now: DateTime<FixedOffset>) -> String {
    let Some(t) = parse_time(started_at) else {
        return "-".to_string();
    };
    let secs = (now - t).num_seconds();
    if secs < 60 {
        tr("agora").to_string()
    } else if secs < 3600 {
        trf("há {n} min", &[("n", &(secs / 60))])
    } else if secs < 86_400 {
        trf("há {n} h", &[("n", &(secs / 3600))])
    } else if secs < 2 * 86_400 {
        tr("ontem").to_string()
    } else {
        trf("há {n} dias", &[("n", &(secs / 86_400))])
    }
}

/// Directory with the run files. `ORBIT_ORCHESTRATOR_HISTORY_DIR` wins, then
/// `<config dir>/orchestrator-runs`; falls back to the temp dir if the
/// config dir is empty.
pub fn history_dir() -> PathBuf {
    if let Ok(v) = std::env::var(HISTORY_DIR_ENV) {
        if !v.trim().is_empty() {
            return PathBuf::from(v);
        }
    }
    let base = resolve_config_dir();
    if base.as_os_str().is_empty() {
        return std::env::temp_dir().join("orbit").join(HISTORY_DIR_NAME);
    }
    base.join(HISTORY_DIR_NAME)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn run_path(dir: &Path, id: &str) -> Option<PathBuf> {
    valid_id(id).then(|| dir.join(format!("{id}.json")))
}

/// Save into the default history dir.
pub fn save_run(rec: &OrchestratorRunRecord) -> Result<(), String> {
    save_run_in(&history_dir(), rec)
}

/// Write `<dir>/<id>.json` atomically (tmp file + rename).
pub fn save_run_in(dir: &Path, rec: &OrchestratorRunRecord) -> Result<(), String> {
    let path =
        run_path(dir, &rec.id).ok_or_else(|| format!("id de execucao invalido: {}", rec.id))?;
    fs::create_dir_all(dir).map_err(|e| format!("criar {}: {e}", dir.display()))?;
    let json = serde_json::to_string_pretty(rec).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!("{}.json.tmp", rec.id));
    fs::write(&tmp, json).map_err(|e| format!("gravar {}: {e}", tmp.display()))?;
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("renomear {}: {e}", path.display())
    })
}

pub fn load_runs() -> Vec<OrchestratorRunRecord> {
    load_runs_in(&history_dir())
}

/// All valid runs, newest first, at most [`MAX_LOADED_RUNS`]. Corrupt files
/// are ignored.
pub fn load_runs_in(dir: &Path) -> Vec<OrchestratorRunRecord> {
    let mut runs = read_all(dir);
    runs.truncate(MAX_LOADED_RUNS);
    runs
}

fn read_all(dir: &Path) -> Vec<OrchestratorRunRecord> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut runs: Vec<OrchestratorRunRecord> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| fs::read_to_string(p).ok())
        .filter_map(|s| serde_json::from_str::<OrchestratorRunRecord>(&s).ok())
        .filter(|r| valid_id(&r.id))
        .collect();
    runs.sort_by(|a, b| {
        let (ta, tb) = (parse_time(&a.started_at), parse_time(&b.started_at));
        tb.cmp(&ta).then_with(|| b.id.cmp(&a.id))
    });
    runs
}

pub fn load_run(id: &str) -> Option<OrchestratorRunRecord> {
    load_run_in(&history_dir(), id)
}

pub fn load_run_in(dir: &Path, id: &str) -> Option<OrchestratorRunRecord> {
    let s = fs::read_to_string(run_path(dir, id)?).ok()?;
    serde_json::from_str(&s).ok()
}

pub fn prune_runs(max: usize) {
    prune_runs_in(&history_dir(), max);
}

/// Delete the oldest runs beyond `max`. Returns how many were removed.
pub fn prune_runs_in(dir: &Path, max: usize) -> usize {
    let runs = read_all(dir);
    let mut removed = 0;
    for r in runs.iter().skip(max) {
        if let Some(p) = run_path(dir, &r.id) {
            if fs::remove_file(p).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_role_from_a_newer_version_reads_as_none_instead_of_losing_the_run() {
        let text = r#"{"id":"r1","task":"t","provider":"claude","started_at":"2026-12-01T10:00:00Z",
            "subtasks":[{"id":"1","title":"a","tier":"light","model":"haiku","state":"done","role":"auditor"},
                {"id":"2","title":"b","tier":"light","model":"haiku","state":"done","role":"critic"}]}"#;
        let rec: OrchestratorRunRecord = serde_json::from_str(text).unwrap();
        assert_eq!(rec.subtasks[0].role, None);
        assert_eq!(rec.subtasks[1].role, Some(AgentRole::Critic));
    }

    #[test]
    fn outcome_is_optional_in_older_files_and_round_trips() {
        let old = r#"{"id":"r1","task":"t","provider":"claude","started_at":"2026-12-01T10:00:00Z",
            "subtasks":[{"id":"1","title":"a","tier":"light","model":"haiku","state":"done"}]}"#;
        let mut rec: OrchestratorRunRecord = serde_json::from_str(old).unwrap();
        assert_eq!(rec.subtasks[0].outcome, None);
        assert!(!serde_json::to_string(&rec).unwrap().contains("outcome"));
        // Partial outcomes load too.
        let partial = old.replace(
            r#""state":"done""#,
            r#""state":"attention","outcome":{"summary":"s"}"#,
        );
        let partial: OrchestratorRunRecord = serde_json::from_str(&partial).unwrap();
        assert_eq!(partial.subtasks[0].state, SubtaskState::Attention);
        assert_eq!(partial.subtasks[0].outcome.as_ref().unwrap().summary, "s");
        rec.subtasks[0].outcome = Some(NodeOutcome {
            summary: "done".into(),
            commit: Some("abc".into()),
            ..NodeOutcome::default()
        });
        let back: OrchestratorRunRecord =
            serde_json::from_str(&serde_json::to_string(&rec).unwrap()).unwrap();
        assert_eq!(back, rec);
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("orbit-hist-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn sub(id: &str, state: SubtaskState) -> SubtaskRecord {
        SubtaskRecord {
            id: id.into(),
            title: format!("etapa {id}"),
            tier: TaskTier::Standard,
            model: "sonnet".into(),
            changes_code: false,
            state,
            output_tail: Some("ok".into()),
            duration_ms: Some(1200),
            start_ms: None,
            depends_on: vec![],
            reason: String::new(),
            provider: None,
            usage: None,
            outcome: None,
            role: None,
            reviews: None,
            review_rounds: 0,
        }
    }

    fn rec(id: &str, started: &str, states: &[SubtaskState]) -> OrchestratorRunRecord {
        OrchestratorRunRecord {
            id: id.into(),
            task: "tarefa".into(),
            provider: "claude".into(),
            started_at: started.into(),
            finished_at: Some("2026-12-01T10:05:00-03:00".into()),
            summary: Some("# resumo".into()),
            subtasks: states
                .iter()
                .enumerate()
                .map(|(i, s)| sub(&i.to_string(), *s))
                .collect(),
            stopped: false,
            advisor: None,
        }
    }

    #[test]
    fn advisor_part_round_trips_and_old_files_still_load() {
        let d = tmp("advisor");
        let mut r = rec("adv-1", "2026-12-01T10:00:00-03:00", &[SubtaskState::Done]);
        r.subtasks[0].usage = Some(Usage {
            input_tokens: 1200,
            output_tokens: 300,
            cost_usd: None,
        });
        r.advisor = Some(AdvisorRunRecord {
            limit: 4,
            calls: vec![AdvisorCallRecord {
                point: AdvisorPoint::Plan,
                subtask: None,
                state: SubtaskState::Done,
                provider: "claude".into(),
                model: "opus".into(),
                start_ms: Some(0),
                duration_ms: Some(900),
                output_tail: None,
                outcome: Some("Plano revisado pelo conselheiro.".into()),
                usage: None,
            }],
            executor_usage: Usage::default(),
            advisor_usage: Usage {
                input_tokens: 10,
                output_tokens: 5,
                cost_usd: Some(0.25),
            },
        });
        save_run_in(&d, &r).unwrap();
        assert_eq!(load_run_in(&d, "adv-1"), Some(r));
        // A run saved before ADVISOR mode has no such part.
        let old = rec("old-1", "2026-12-01T09:00:00-03:00", &[SubtaskState::Done]);
        let json = serde_json::to_string(&old).unwrap();
        assert!(!json.contains("advisor") && !json.contains("usage"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn save_and_load_roundtrip() {
        let d = tmp("roundtrip");
        let r = rec("a-1", "2026-12-01T10:00:00-03:00", &[SubtaskState::Done]);
        save_run_in(&d, &r).unwrap();
        assert_eq!(load_run_in(&d, "a-1"), Some(r.clone()));
        assert_eq!(load_runs_in(&d), vec![r]);
        let leftovers = fs::read_dir(&d)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "tmp"))
            .count();
        assert_eq!(leftovers, 0);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn tier_and_state_serialize_lowercase() {
        let r = rec("a-1", "2026-12-01T10:00:00-03:00", &[SubtaskState::Failed]);
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"tier\":\"standard\""));
        assert!(json.contains("\"state\":\"failed\""));
    }

    #[test]
    fn load_orders_newest_first_and_ignores_corrupt() {
        let d = tmp("order");
        save_run_in(
            &d,
            &rec("old", "2026-12-01T10:00:00-03:00", &[SubtaskState::Done]),
        )
        .unwrap();
        save_run_in(
            &d,
            &rec("new", "2026-12-02T10:00:00-03:00", &[SubtaskState::Done]),
        )
        .unwrap();
        fs::write(d.join("lixo.json"), "{ nao e json").unwrap();
        fs::write(d.join("vazio.json"), "").unwrap();
        fs::write(d.join("outro.txt"), "x").unwrap();
        let ids: Vec<_> = load_runs_in(&d).into_iter().map(|r| r.id).collect();
        assert_eq!(ids, ["new", "old"]);
        assert!(load_run_in(&d, "lixo").is_none());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn load_limits_to_100() {
        let d = tmp("limit");
        for i in 0..105 {
            let t = format!("2026-01-01T00:{:02}:{:02}-03:00", i / 60, i % 60);
            save_run_in(&d, &rec(&format!("r{i:03}"), &t, &[SubtaskState::Done])).unwrap();
        }
        let runs = load_runs_in(&d);
        assert_eq!(runs.len(), MAX_LOADED_RUNS);
        assert_eq!(runs[0].id, "r104");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn prune_removes_oldest() {
        let d = tmp("prune");
        for i in 0..5 {
            let t = format!("2026-01-01T00:00:{i:02}-03:00");
            save_run_in(&d, &rec(&format!("r{i}"), &t, &[SubtaskState::Done])).unwrap();
        }
        assert_eq!(prune_runs_in(&d, 2), 3);
        let ids: Vec<_> = load_runs_in(&d).into_iter().map(|r| r.id).collect();
        assert_eq!(ids, ["r4", "r3"]);
        assert_eq!(prune_runs_in(&d, 2), 0);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn invalid_ids_rejected_and_missing_dir_is_empty() {
        let d = tmp("ids");
        let bad = rec("../fuga", "2026-12-01T10:00:00-03:00", &[]);
        assert!(save_run_in(&d, &bad).is_err());
        assert!(load_run_in(&d, "../x").is_none());
        assert!(load_runs_in(&d).is_empty());
        assert_eq!(prune_runs_in(&d, 1), 0);
    }

    #[test]
    fn outcome_progress_and_duration() {
        let ok = rec(
            "a",
            "2026-12-01T10:00:00-03:00",
            &[SubtaskState::Done, SubtaskState::Done],
        );
        assert_eq!(ok.outcome(), RunOutcome::Ok);
        assert_eq!(ok.progress(), (2, 2));
        assert_eq!(ok.total_duration_ms(), Some(300_000));
        let bad = rec(
            "b",
            "2026-12-01T10:00:00-03:00",
            &[
                SubtaskState::Done,
                SubtaskState::Failed,
                SubtaskState::Skipped,
            ],
        );
        assert_eq!(bad.outcome(), RunOutcome::Failed);
        assert_eq!(bad.progress(), (1, 3));
        let mut st = bad.clone();
        st.stopped = true;
        assert_eq!(st.outcome(), RunOutcome::Stopped);
    }

    #[test]
    fn relative_time_labels() {
        let now = DateTime::parse_from_rfc3339("2026-12-11T12:00:00-03:00").unwrap();
        assert_eq!(relative_time("2026-12-11T11:59:50-03:00", now), "agora");
        assert_eq!(relative_time("2026-12-11T11:55:00-03:00", now), "há 5 min");
        assert_eq!(relative_time("2026-12-11T09:00:00-03:00", now), "há 3 h");
        assert_eq!(relative_time("2026-12-10T09:00:00-03:00", now), "ontem");
        assert_eq!(relative_time("2026-12-07T12:00:00-03:00", now), "há 4 dias");
        assert_eq!(relative_time("quebrado", now), "-");
    }
}
