//! The recorder thread: git and diff measurements, and the file on disk.

use super::*;
use orbit_core::activity_metrics::{PathKey, HUGE_FILE_LINES};

/// Modification time and size, to notice writes by another process.
type Stamp = (SystemTime, u64);

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Where a fact happened.
struct Project {
    key: ProjectKey,
    name: String,
    parent: Option<String>,
    /// Canonical worktree root, or the folder itself outside a repository.
    root: PathBuf,
    repo: bool,
}

pub(super) struct Worker {
    path: PathBuf,
    /// Keeps the incremented sources of this process apart from those of another one.
    writer: String,
    store: ActivityStore,
    /// The file as last read or written, for the three-way merge.
    base: ActivityStore,
    seen: Option<Stamp>,
    dirty_since: Option<Instant>,
    last_write: Option<Instant>,
}

impl Worker {
    pub(super) fn new(path: PathBuf) -> Self {
        Self {
            path,
            writer: SessionId::new_v4().simple().to_string()[..8].to_string(),
            store: ActivityStore::new(),
            base: ActivityStore::new(),
            seen: None,
            dirty_since: None,
            last_write: None,
        }
    }

    pub(super) fn run(mut self, rx: &Receiver<Msg>, debounce: Duration) {
        loop {
            let msg = match self.dirty_since {
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(since) => {
                    let due = self.last_write.map_or(since, |last| last.max(since)) + debounce;
                    rx.recv_timeout(due.saturating_duration_since(Instant::now()))
                }
            };
            match msg {
                Ok(Msg::Fact(fact, day)) => self.apply(*fact, day),
                Ok(Msg::Clear) => {
                    if self.sync(false) {
                        self.store.clear();
                        self.dirty_since = Some(Instant::now());
                        self.write();
                    }
                }
                Ok(Msg::Snapshot(reply)) => {
                    self.sync(false);
                    let _ = reply.send(Box::new(self.store.clone()));
                }
                Ok(Msg::Flush(reply)) => {
                    self.write();
                    let _ = reply.send(());
                }
                Err(RecvTimeoutError::Timeout) => self.write(),
                Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        self.write();
    }

    /// Brings in what changed on disk. `false` when the file must not be written now.
    fn sync(&mut self, force: bool) -> bool {
        let now = stamp(&self.path);
        if !force && now.is_some() && now == self.seen {
            return true;
        }
        match metrics::load(&self.path) {
            Ok(Loaded::Store(disk)) => {
                self.store.merge((*disk).clone(), &self.base);
                self.base = *disk;
                self.seen = now;
                true
            }
            Ok(Loaded::Missing) => {
                // Deleted by the person after we had seen it: that erases the history.
                if self.seen.take().is_some() {
                    self.store = ActivityStore::new();
                    self.base = ActivityStore::new();
                }
                true
            }
            Ok(Loaded::SetAside(bad)) => {
                eprintln!("orbit: unreadable activity file kept as {}", bad.display());
                self.seen = None;
                true
            }
            Err(err) => {
                eprintln!("orbit: activity file left untouched: {err}");
                false
            }
        }
    }

    fn write(&mut self) {
        if self.dirty_since.is_none() {
            return;
        }
        self.last_write = Some(Instant::now());
        if !self.sync(true) {
            // Try again after another debounce period.
            self.dirty_since = self.last_write;
            return;
        }
        self.store.maintain(Local::now().date_naive());
        match metrics::save(&self.path, &self.store) {
            Ok(()) => {
                self.base = self.store.clone();
                self.seen = stamp(&self.path);
                self.dirty_since = None;
            }
            Err(err) => {
                eprintln!("orbit: could not save activity: {err}");
                self.dirty_since = self.last_write;
            }
        }
    }

    fn apply(&mut self, fact: ActivityFact, day: NaiveDate) {
        // Credits consumed or granted by another process must be seen before counting.
        self.sync(false);
        let today = Local::now().date_naive();
        self.store.maintain(today);
        let changed = match fact {
            ActivityFact::Commit {
                root,
                oid,
                amended_from,
            } => self.commit(&root, &oid, amended_from.as_deref(), day, today),
            ActivityFact::TurnFinished { session, cwd } => self.turn(session, &cwd, day, today),
            ActivityFact::Conversation { id, cwd, days } => {
                self.conversation(&id, &cwd, days, today)
            }
            ActivityFact::Cumulative {
                id,
                cwd,
                tokens,
                cost_micros,
            } => {
                let total = Cursor {
                    tokens,
                    cost_micros,
                };
                self.cumulative(&id, &cwd, total, day, today)
            }
            ActivityFact::FlowNode {
                run,
                node,
                root,
                files,
            } => self.flow_node(&format!("flow:{run}:{node}"), &root, files, day, today),
            ActivityFact::FlowUsage {
                run,
                cwd,
                tokens,
                cost_micros,
            } => self.flow_usage(&run, &cwd, tokens, cost_micros, day, today),
            ActivityFact::AgentDelta {
                session,
                root,
                files,
                commits,
            } => {
                // Edits first: the commits that include them then count only what is new.
                let mut changed = self.agent_edits(session, &root, files, day, today);
                for oid in commits {
                    changed |= self.commit(&root, &oid, None, day, today);
                }
                changed
            }
            ActivityFact::EditorSave {
                path,
                folder,
                before,
                after,
            } => self.edit(&path, folder.as_deref(), &before, &after, day, today),
        };
        if changed {
            self.dirty_since.get_or_insert_with(Instant::now);
        }
    }

    fn entry(&mut self, project: &Project, day: NaiveDate) -> SourceEntry {
        self.store
            .name_project(&project.key, &project.name, project.parent.as_deref());
        SourceEntry::new(day, project.key.clone())
    }

    fn commit(
        &mut self,
        root: &Path,
        oid: &str,
        amended_from: Option<&str>,
        day: NaiveDate,
        today: NaiveDate,
    ) -> bool {
        let Some(project) = repository(root) else {
            return false;
        };
        let root = project.root.clone();
        let Some(oid) = resolve(&root, oid) else {
            return false;
        };
        let files = match amended_from {
            Some(old) => {
                let Some(old) = resolve(&root, old) else {
                    return false;
                };
                numstat(&root, &["diff-tree", "-r"], &[&old, &oid])
            }
            None => {
                // Merges are not counted.
                if git_text(&root, &["rev-list", "--parents", "-n", "1", &oid])
                    .is_none_or(|line| line.split_whitespace().count() > 2)
                {
                    return false;
                }
                numstat(
                    &root,
                    &["diff-tree", "-r", "--root", "--no-commit-id"],
                    &[&oid],
                )
            }
        };
        let Some(mut files) = files else {
            return false;
        };
        mark_generated(&root, &mut files);
        let dirty = dirty_paths(&root);
        for file in &mut files {
            file.still_dirty = dirty.contains(&file.path);
        }
        let entry = self.entry(&project, day);
        self.store.record_commit(
            &oid,
            entry,
            &worktree_key(&root),
            &files,
            amended_from.is_none(),
            today,
        )
    }

    fn turn(&mut self, session: SessionId, cwd: &Path, day: NaiveDate, today: NaiveDate) -> bool {
        let Some(project) = repository(cwd).or_else(|| folder_project(cwd)) else {
            return false;
        };
        let mut entry = self.entry(&project, day);
        entry.stats.turns = 1;
        let id = format!("agent:{session}:{day}:{}", self.writer);
        self.store.record(&id, entry, WriteMode::Add, today)
    }

    fn flow_node(
        &mut self,
        source: &str,
        root: &Path,
        changes: Vec<FileStat>,
        day: NaiveDate,
        today: NaiveDate,
    ) -> bool {
        let Some(project) = repository(root) else {
            return false;
        };
        let mut files: Vec<CommittedFile> = changes
            .into_iter()
            .map(|change| CommittedFile {
                added: change.additions.into(),
                removed: change.deletions.into(),
                path: change.path,
                ..CommittedFile::default()
            })
            .collect();
        mark_generated(&project.root, &mut files);
        let mut entry = self.entry(&project, day);
        entry.stats.commits = 1;
        entry.stats.flow_nodes = 1;
        for file in &files {
            entry.touch(PathKey::new(&file.path));
            let huge = file.added.saturating_add(file.removed) > HUGE_FILE_LINES;
            entry.count_lines(file.added, file.removed, file.generated || huge);
        }
        self.store.record(source, entry, WriteMode::Replace, today)
    }

    fn flow_usage(
        &mut self,
        run: &str,
        cwd: &Path,
        tokens: u64,
        cost_micros: u64,
        day: NaiveDate,
        today: NaiveDate,
    ) -> bool {
        let Some(project) = repository(cwd).or_else(|| folder_project(cwd)) else {
            return false;
        };
        let mut entry = self.entry(&project, day);
        entry.stats.tokens = tokens;
        entry.stats.cost_micros = cost_micros;
        let source = format!("flowuse:{run}:{day}:{}", self.writer);
        self.store.record(&source, entry, WriteMode::Add, today)
    }

    fn conversation(
        &mut self,
        id: &str,
        cwd: &Path,
        days: BTreeMap<NaiveDate, DayUsage>,
        today: NaiveDate,
    ) -> bool {
        let Some(project) = repository(cwd).or_else(|| folder_project(cwd)) else {
            return false;
        };
        let mut changed = false;
        for (day, usage) in days {
            let source = format!("conv:{id}:{day}");
            // A transcript still being read again must not lower what was recorded.
            if self.store.open.get(&source).is_some_and(|old| {
                old.stats.tokens >= usage.tokens && old.stats.cost_micros >= usage.cost_micros
            }) {
                continue;
            }
            let mut entry = self.entry(&project, day);
            entry.stats.tokens = usage.tokens;
            entry.stats.cost_micros = usage.cost_micros;
            changed |= self.store.record(&source, entry, WriteMode::Replace, today);
        }
        changed
    }

    fn cumulative(
        &mut self,
        id: &str,
        cwd: &Path,
        total: Cursor,
        day: NaiveDate,
        today: NaiveDate,
    ) -> bool {
        // The first sighting only sets the baseline: it may be a resumed conversation.
        let Some(seen) = self.store.cursors.insert(id.to_string(), total.clone()) else {
            return true;
        };
        let tokens = total.tokens.saturating_sub(seen.tokens);
        let cost_micros = total.cost_micros.saturating_sub(seen.cost_micros);
        if tokens == 0 && cost_micros == 0 {
            return seen != total;
        }
        let Some(project) = repository(cwd).or_else(|| folder_project(cwd)) else {
            return true;
        };
        let mut entry = self.entry(&project, day);
        entry.stats.tokens = tokens;
        entry.stats.cost_micros = cost_micros;
        let source = format!("cum:{id}:{day}:{}", self.writer);
        self.store.record(&source, entry, WriteMode::Add, today);
        true
    }

    fn agent_edits(
        &mut self,
        session: SessionId,
        root: &Path,
        changes: Vec<FileChange>,
        day: NaiveDate,
        today: NaiveDate,
    ) -> bool {
        let Some(project) = repository(root) else {
            return false;
        };
        if changes.is_empty() {
            return false;
        }
        let mut files: Vec<CommittedFile> = changes
            .into_iter()
            .map(|change| CommittedFile {
                added: change.added as u64,
                removed: change.removed as u64,
                binary: change.binary,
                path: change.path,
                ..CommittedFile::default()
            })
            .collect();
        mark_generated(&project.root, &mut files);
        let entry = self.entry(&project, day);
        let id = format!("agent:{session}:{day}:{}", self.writer);
        let worktree = worktree_key(&project.root);
        self.store
            .record_edit(&id, entry, Some(&worktree), &files, today)
    }

    fn edit(
        &mut self,
        path: &Path,
        folder: Option<&Path>,
        before: &str,
        after: &str,
        day: NaiveDate,
        today: NaiveDate,
    ) -> bool {
        if before == after {
            return false;
        }
        let Ok(path) = std::fs::canonicalize(path) else {
            return false;
        };
        let Some(parent) = path.parent() else {
            return false;
        };
        let found = repository(parent).or_else(|| {
            folder
                .and_then(folder_project)
                .filter(|project| path.starts_with(&project.root))
                .or_else(|| folder_project(parent))
        });
        let Some(project) = found else {
            return false;
        };
        let relative = path
            .strip_prefix(&project.root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let Some(mut file) = diff_texts(before, after) else {
            return false;
        };
        file.path = relative;
        let mut files = [file];
        if project.repo {
            mark_generated(&project.root, &mut files);
        } else {
            files[0].generated = is_generated_path(&files[0].path);
        }
        let entry = self.entry(&project, day);
        let id = format!("editor:{}:{day}:{}", project.key.0, self.writer);
        let worktree = project.repo.then(|| worktree_key(&project.root));
        self.store
            .record_edit(&id, entry, worktree.as_deref(), &files, today)
    }
}

fn git_bytes(cwd: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let out = git_command(cwd).args(args).output().ok()?;
    out.status.success().then_some(out.stdout)
}

fn git_text(cwd: &Path, args: &[&str]) -> Option<String> {
    git_bytes(cwd, args).map(|bytes| String::from_utf8_lossy(&bytes).trim().to_string())
}

/// The commit `HEAD` points to, to report what an amend replaced. Runs git: not for UI threads.
pub fn head_commit(root: &Path) -> Option<String> {
    resolve(root, "HEAD")
}

fn resolve(root: &Path, revision: &str) -> Option<String> {
    let commit = format!("{revision}^{{commit}}");
    git_text(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &commit,
        ],
    )
    .filter(|oid| !oid.is_empty())
}

fn file_name(path: &Path) -> Option<String> {
    Some(path.file_name()?.to_string_lossy().into_owned())
}

/// The repository containing `cwd`. Worktrees share the project of their common git folder.
fn repository(cwd: &Path) -> Option<Project> {
    let top = git_text(cwd, &["rev-parse", "--show-toplevel"]).filter(|t| !t.is_empty())?;
    let root = std::fs::canonicalize(top).ok()?;
    let common = git_text(&root, &["rev-parse", "--git-common-dir"])?;
    let common = std::fs::canonicalize(root.join(common)).ok()?;
    let folder = if common.file_name().is_some_and(|name| name == ".git") {
        common.parent()?
    } else {
        &common
    };
    Some(Project {
        key: ProjectKey::from_path(&common),
        name: file_name(folder)?,
        parent: folder.parent().and_then(file_name),
        root,
        repo: true,
    })
}

/// A folder that is not a repository.
fn folder_project(folder: &Path) -> Option<Project> {
    let root = std::fs::canonicalize(folder).ok()?;
    Some(Project {
        key: ProjectKey::from_path(&root),
        name: file_name(&root)?,
        parent: root.parent().and_then(file_name),
        root,
        repo: false,
    })
}

/// Parses `--numstat -z`: `added TAB removed TAB path NUL`, or for renames
/// `added TAB removed TAB NUL old NUL new NUL`. Binary files show `-`.
pub(super) fn parse_numstat(output: &[u8]) -> Vec<CommittedFile> {
    let text = String::from_utf8_lossy(output);
    let mut fields = text.split('\0');
    let mut files = Vec::new();
    while let Some(record) = fields.next() {
        let mut parts = record.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let (old_path, path) = if path.is_empty() {
            let (Some(old), Some(new)) = (fields.next(), fields.next()) else {
                break;
            };
            (Some(old.to_string()), new.to_string())
        } else {
            (None, path.to_string())
        };
        files.push(CommittedFile {
            path,
            old_path,
            added: added.parse().unwrap_or(0),
            removed: removed.parse().unwrap_or(0),
            binary: added == "-",
            ..CommittedFile::default()
        });
    }
    files
}

fn numstat(root: &Path, command: &[&str], revisions: &[&str]) -> Option<Vec<CommittedFile>> {
    let mut args = command.to_vec();
    args.extend(["--numstat", "-z", "-M"]);
    args.extend(revisions);
    git_bytes(root, &args).map(|out| parse_numstat(&out))
}

/// Paths with staged or unstaged changes.
fn dirty_paths(root: &Path) -> HashSet<String> {
    let args = [
        "status",
        "--porcelain",
        "-z",
        "--no-renames",
        "--untracked-files=no",
    ];
    let out = git_bytes(root, &args).unwrap_or_default();
    String::from_utf8_lossy(&out)
        .split('\0')
        .filter_map(|record| record.get(3..))
        .map(str::to_string)
        .collect()
}

/// Applies the path rules and the `linguist-generated` attribute.
fn mark_generated(root: &Path, files: &mut [CommittedFile]) {
    if files.is_empty() {
        return;
    }
    for file in files.iter_mut() {
        file.generated = is_generated_path(&file.path);
    }
    let input: String = files.iter().map(|f| format!("{}\0", f.path)).collect();
    let marked = check_attr(root, input.into_bytes()).unwrap_or_default();
    for file in files {
        file.generated |= marked.contains(&file.path);
    }
}

fn check_attr(root: &Path, input: Vec<u8>) -> Option<HashSet<String>> {
    let mut child = git_command(root)
        .args(["check-attr", "--stdin", "-z", "linguist-generated"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // Written from another thread so a full pipe cannot deadlock both sides.
    let mut stdin = child.stdin.take()?;
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let out = child.wait_with_output().ok()?;
    let _ = writer.join();
    let text = String::from_utf8_lossy(&out.stdout);
    let fields: Vec<&str> = text.split('\0').collect();
    Some(
        fields
            .chunks(3)
            .filter(|chunk| chunk.len() == 3 && matches!(chunk[2], "set" | "true"))
            .map(|chunk| chunk[0].to_string())
            .collect(),
    )
}

/// A private temporary folder, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> io::Result<Self> {
        let dir = std::env::temp_dir().join(format!("orbit-activity-{}", SessionId::new_v4()));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Lines added and removed between two versions of a file, as git counts them.
fn diff_texts(before: &str, after: &str) -> Option<CommittedFile> {
    let dir = Scratch::new().ok()?;
    std::fs::write(dir.0.join("before"), before).ok()?;
    std::fs::write(dir.0.join("after"), after).ok()?;
    let out = git_command(&dir.0)
        .args([
            "diff",
            "--no-index",
            "--numstat",
            "--no-ext-diff",
            "--no-textconv",
            "--",
            "before",
            "after",
        ])
        .output()
        .ok()?;
    // Exit code 1 means the files differ.
    if !matches!(out.status.code(), Some(0 | 1)) {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut parts = text.split('\t');
    let (added, removed) = (parts.next()?, parts.next()?);
    Some(CommittedFile {
        added: added.parse().unwrap_or(0),
        removed: removed.parse().unwrap_or(0),
        binary: added == "-",
        ..CommittedFile::default()
    })
}
