//! Activity recorder: one thread that owns the activity store and does all git and diff work.
//!
//! Callers only send facts through an [`ActivityHandle`], which never blocks and is safe to use
//! from a UI thread. The store is loaded on the first fact, not at startup, and written at most
//! once per debounce period.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use chrono::{Local, NaiveDate};
use orbit_core::activity_metrics::{
    self as metrics, is_generated_path, worktree_key, ActivityStore, CommittedFile, Cursor, Loaded,
    ProjectKey, SourceEntry, WriteMode,
};
use orbit_core::git::git_command;
use orbit_core::orchestrator_outcome::FileStat;
use orbit_core::request_undo::FileChange;
use orbit_core::SessionId;

/// Shortest interval between two writes of the file.
const DEBOUNCE: Duration = Duration::from_secs(10);
/// How long a flush may hold the exit of the app.
const FLUSH_TIMEOUT: Duration = Duration::from_secs(5);

/// Something that happened and may count as activity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivityFact {
    /// A commit made through Orbit. `amended_from` is the `HEAD` it replaced.
    Commit {
        root: PathBuf,
        oid: String,
        amended_from: Option<String>,
    },
    /// An agent finished answering a request.
    TurnFinished { session: SessionId, cwd: PathBuf },
    /// Usage of one transcript so far, as absolute values per day.
    Conversation {
        id: String,
        cwd: PathBuf,
        days: BTreeMap<NaiveDate, DayUsage>,
    },
    /// Running totals of an agent that does not date its usage: only increases count.
    Cumulative {
        id: String,
        cwd: PathBuf,
        tokens: u64,
        cost_micros: u64,
    },
    /// A Flow node committed. `files` is measured from the run's base, so a rerun replaces.
    FlowNode {
        run: String,
        node: String,
        root: PathBuf,
        files: Vec<FileStat>,
    },
    /// Tokens one call of a Flow run just spent.
    FlowUsage {
        run: String,
        cwd: PathBuf,
        tokens: u64,
        cost_micros: u64,
    },
    /// What an agent changed and committed in its worktree since it was last counted.
    AgentDelta {
        session: SessionId,
        root: PathBuf,
        files: Vec<FileChange>,
        commits: Vec<String>,
    },
    /// A file saved in the editor. `folder` names the project of files outside a repository.
    EditorSave {
        path: PathBuf,
        folder: Option<PathBuf>,
        before: String,
        after: String,
    },
}

/// Tokens and estimated cost of one day.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DayUsage {
    pub tokens: u64,
    pub cost_micros: u64,
}

#[derive(Debug)]
enum Msg {
    Fact(Box<ActivityFact>, NaiveDate),
    Clear,
    Snapshot(Sender<Box<ActivityStore>>),
    Flush(Sender<()>),
    Stop,
}

/// Cheap, cloneable way to talk to the recorder. The default value records nothing.
#[derive(Debug, Clone, Default)]
pub struct ActivityHandle {
    tx: Option<Sender<Msg>>,
    enabled: Arc<AtomicBool>,
}

impl ActivityHandle {
    /// Whether facts are being recorded. Check it before doing work only the recorder needs.
    pub fn enabled(&self) -> bool {
        self.tx.is_some() && self.enabled.load(Ordering::Relaxed)
    }

    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
    }

    /// Records a fact of today.
    pub fn record(&self, fact: ActivityFact) {
        self.record_on(fact, Local::now().date_naive());
    }

    /// Records a fact of a known day: the day is fixed at capture and never moves.
    pub fn record_on(&self, fact: ActivityFact, day: NaiveDate) {
        if self.enabled() {
            self.send(Msg::Fact(Box::new(fact), day));
        }
    }

    /// Records a new commit, given as repository root and commit id.
    pub fn record_commit(&self, commit: Option<(PathBuf, String)>) {
        if let Some((root, oid)) = commit {
            self.record(ActivityFact::Commit {
                root,
                oid,
                amended_from: None,
            });
        }
    }

    /// Forgets everything that was recorded.
    pub fn clear(&self) {
        self.send(Msg::Clear);
    }

    /// The store including every fact sent before this call. Blocks: not for UI threads.
    pub fn snapshot(&self) -> Option<ActivityStore> {
        let (reply, answer) = channel();
        self.send(Msg::Snapshot(reply));
        answer.recv().ok().map(|store| *store)
    }

    /// Waits until every fact sent so far is on disk. `false` if that took too long.
    pub fn flush(&self) -> bool {
        let (reply, done) = channel();
        self.send(Msg::Flush(reply));
        done.recv_timeout(FLUSH_TIMEOUT) != Err(RecvTimeoutError::Timeout)
    }

    fn send(&self, msg: Msg) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(msg);
        }
    }
}

/// Owns the recorder thread; dropping it writes what is pending.
#[derive(Default)]
pub struct Recorder {
    handle: ActivityHandle,
    worker: Option<JoinHandle<()>>,
}

impl Recorder {
    /// Starts the thread for the `activity.json` inside `config_dir`. Nothing is read yet.
    pub fn start(config_dir: &Path, enabled: bool) -> Self {
        Self::with_debounce(config_dir, enabled, DEBOUNCE)
    }

    pub fn with_debounce(config_dir: &Path, enabled: bool, debounce: Duration) -> Self {
        let (tx, rx) = channel();
        let worker = Worker::new(config_dir.join(metrics::FILE_NAME));
        let worker = std::thread::Builder::new()
            .name("orbit-activity".to_string())
            .spawn(move || worker.run(&rx, debounce))
            .map_err(|err| eprintln!("orbit: activity recorder: {err}"))
            .ok();
        let handle = ActivityHandle {
            tx: worker.is_some().then_some(tx),
            enabled: Arc::new(AtomicBool::new(enabled)),
        };
        Self { handle, worker }
    }

    pub fn handle(&self) -> ActivityHandle {
        self.handle.clone()
    }
}

impl std::ops::Deref for Recorder {
    type Target = ActivityHandle;

    fn deref(&self) -> &ActivityHandle {
        &self.handle
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let flushed = self.handle.flush();
        self.handle.send(Msg::Stop);
        if let Some(worker) = self.worker.take() {
            // A git command that hangs must not hang the exit too.
            if flushed {
                let _ = worker.join();
            }
        }
    }
}

/// Counts one agent turn per request: opened by the prompt hook, or by Enter in tabs without
/// hooks (approximate there, since answering a question also presses Enter), and closed by the
/// first "finished" after that.
#[derive(Debug, Default)]
pub struct TurnTracker {
    open: HashSet<SessionId>,
    hooked: HashMap<SessionId, bool>,
}

impl TurnTracker {
    /// Starts following an agent tab.
    pub fn watch(&mut self, session: SessionId, hooked: bool) {
        self.hooked.insert(session, hooked);
    }

    pub fn forget(&mut self, session: SessionId) {
        self.hooked.remove(&session);
        self.open.remove(&session);
    }

    /// The agent's hook announced a request.
    pub fn prompt(&mut self, session: SessionId) {
        if let Some(hooked) = self.hooked.get_mut(&session) {
            *hooked = true;
            self.open.insert(session);
        }
    }

    /// Enter was typed in the tab.
    pub fn entered(&mut self, session: SessionId) {
        if self.hooked.get(&session) == Some(&false) {
            self.open.insert(session);
        }
    }

    /// The agent stopped. `true` when this closes a turn.
    pub fn finished(&mut self, session: SessionId) -> bool {
        self.open.remove(&session)
    }
}

mod capture;
pub use capture::head_commit;
use capture::Worker;

#[cfg(test)]
mod tests;
