//! Isolated folder of a Flow node: where it starts, how the commits of its dependencies get
//! there and how the host commits what it changed.
//!
//! - A node that changes code gets a branch and a worktree starting at the commit of its first
//!   code dependency (or `HEAD`); the commits of the others are merged in.
//! - A read-only node that depends on code gets a detached worktree at that same point.
//! - When isolation is needed and cannot be created, the node fails. It never falls back to
//!   the person's own checkout.

use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use orbit_core::git::git_command;
use orbit_core::orchestrator_outcome::{short_error, short_file_list, FileStat};
use orbit_core::secrets::{is_sensitive_path, scan_unattended_commit};
use orbit_core::worktree_setup::{self, WorktreeSetup};
use orbit_core::{worktree_plan, PlanSubtask};

use crate::flow_process::{run_process, shell_command, OnLine};
use crate::flow_text::{tr, trf};

/// Limit of the command that prepares a worktree.
const SETUP_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// Limit of the host commit, which runs the repository's hooks.
const COMMIT_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Kept in the git folder of the worktree, outside the project files.
const SETUP_MARKER: &str = "orbit-setup-pending";
const BASE_FILE: &str = "orbit-base";
const COPIED_FILE: &str = "orbit-copied";

/// Nodes start in parallel, and git locks the repository while it adds a worktree.
static WORKTREE_LOCK: Mutex<()> = Mutex::new(());

/// What a node needs from its worktree.
pub struct NodeRequest<'a> {
    pub run_id: &'a str,
    pub node: &'a PlanSubtask,
    /// Commits of the code dependencies, in plan order.
    pub commits: &'a [String],
    /// The plan has other nodes, so editing the shared folder is not acceptable.
    pub multi_node: bool,
}

/// Folder a node runs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeWorkspace {
    pub cwd: PathBuf,
    /// `None` when the node runs in the project folder itself.
    pub worktree: Option<NodeWorktree>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeWorktree {
    pub repo_root: PathBuf,
    pub path: PathBuf,
    /// Commit the node's own changes are measured from.
    pub base: String,
    /// Local files brought by the worktree setup; they never go into a commit.
    pub copied: Vec<String>,
    /// Read-only checkout without a branch.
    pub detached: bool,
}

/// Why a node could not start, or could not hand over its work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeError {
    Failed(String),
    /// Commits of the dependencies conflict in `files`; a person has to decide.
    Conflict {
        files: Vec<String>,
        message: String,
    },
}

/// Changes a node hands over.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NodeCommit {
    /// `None` when the node changed nothing.
    pub commit: Option<String>,
    pub files: Vec<FileStat>,
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Run git; on failure, the end of what it printed.
fn git(dir: &Path, args: &[&str]) -> Result<Output, String> {
    let out = git_command(dir)
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(out);
    }
    let err = String::from_utf8_lossy(&out.stderr).to_string();
    let err = if err.trim().is_empty() {
        stdout(&out)
    } else {
        err
    };
    Err(short_error(&err))
}

fn succeeds(dir: &Path, args: &[&str]) -> bool {
    git(dir, args).is_ok()
}

/// Paths of a `-z` listing. `git log` also puts line breaks between commits.
fn paths(out: &Output) -> Vec<String> {
    String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .map(|p| p.trim_matches('\n'))
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect()
}

fn toplevel(cwd: &Path) -> Option<PathBuf> {
    let top = stdout(&git(cwd, &["rev-parse", "--show-toplevel"]).ok()?);
    (!top.is_empty()).then(|| PathBuf::from(top))
}

fn head(dir: &Path) -> Result<String, String> {
    git(dir, &["rev-parse", "--verify", "HEAD^{commit}"]).map(|o| stdout(&o))
}

fn contains_commit(dir: &Path, commit: &str) -> bool {
    succeeds(dir, &["merge-base", "--is-ancestor", commit, "HEAD"])
}

/// Identity for host commits when the person has not configured one.
fn identity_args(dir: &Path) -> Vec<&'static str> {
    let mut args = Vec::new();
    if !succeeds(dir, &["config", "user.name"]) {
        args.extend(["-c", "user.name=Orbit"]);
    }
    if !succeeds(dir, &["config", "user.email"]) {
        args.extend(["-c", "user.email=orbit@localhost"]);
    }
    args
}

/// Small notes about a worktree, in its own git folder.
struct Notes(PathBuf);

impl Notes {
    fn of(worktree: &Path) -> Result<Self, String> {
        git(worktree, &["rev-parse", "--absolute-git-dir"]).map(|o| Self(PathBuf::from(stdout(&o))))
    }

    fn read(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.0.join(name)).ok()
    }

    fn write(&self, name: &str, text: &str) -> Result<(), String> {
        std::fs::write(self.0.join(name), text).map_err(|e| e.to_string())
    }

    fn copied(&self) -> Vec<String> {
        let text = self.read(COPIED_FILE).unwrap_or_default();
        text.split('\0')
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect()
    }
}

/// Commit the changes of the node in `worktree` are measured from, when it was written down.
pub(crate) fn recorded_base(worktree: &Path) -> Option<String> {
    let base = Notes::of(worktree).ok()?.read(BASE_FILE)?;
    Some(base.trim().to_string())
}

/// Pick the folder of a node, creating its worktree when it needs one.
pub fn prepare(
    cwd: &Path,
    setup: &WorktreeSetup,
    request: &NodeRequest<'_>,
    cancel: &AtomicBool,
    on_line: &OnLine,
) -> Result<NodeWorkspace, NodeError> {
    let node = request.node;
    let shared = || NodeWorkspace {
        cwd: cwd.to_path_buf(),
        worktree: None,
    };
    if !node.changes_code && request.commits.is_empty() {
        return Ok(shared());
    }
    let Some(root) = toplevel(cwd) else {
        if request.multi_node {
            return Err(NodeError::Failed(
                tr("This step needs its own git worktree, but the project folder is not a git repository. Run `git init` and make a first commit, then run it again.").into(),
            ));
        }
        // A single step outside git: there is nothing to isolate it from.
        on_line(
            true,
            tr("warning: not in a git repository; running in the current directory").into(),
        );
        return Ok(shared());
    };
    let detached = !node.changes_code;
    let plan = worktree_plan(request.run_id, &node.id, true, &root, true);
    let reused = plan.path.join(".git").exists();
    let failed = |err: String| {
        NodeError::Failed(trf(
            "Could not prepare the git worktree of this step: {err}. The step did not run, and the project folder was not touched.",
            &[("err", &err)],
        ))
    };
    if reused {
        // Rerun of the same step: keep working in the worktree it already has.
        on_line(
            true,
            trf(
                "reusing worktree {branch} at {path}",
                &[("branch", &plan.branch), ("path", &plan.path.display())],
            ),
        );
    } else {
        let start = request.commits.first().map_or("HEAD", String::as_str);
        let branch = (!detached).then_some(plan.branch.as_str());
        add_worktree(&root, &plan.path, branch, start).map_err(failed)?;
        let label = if detached { start } else { &plan.branch };
        on_line(
            true,
            trf(
                "worktree {branch} at {path}",
                &[("branch", &label), ("path", &plan.path.display())],
            ),
        );
    }
    let notes = Notes::of(&plan.path).map_err(failed)?;
    if !reused {
        notes.write(SETUP_MARKER, "").map_err(failed)?;
    }
    let base = bring_commits(&plan.path, &notes, request.commits, detached, failed)?;
    if notes.read(SETUP_MARKER).is_some() {
        set_up(setup, &root, &plan.path, &notes, cancel, on_line).map_err(failed)?;
    }
    Ok(NodeWorkspace {
        cwd: plan.path.clone(),
        worktree: Some(NodeWorktree {
            repo_root: root,
            path: plan.path,
            base,
            copied: notes.copied(),
            detached,
        }),
    })
}

fn add_worktree(root: &Path, path: &Path, branch: Option<&str>, start: &str) -> Result<(), String> {
    let _guard = WORKTREE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let path = path.to_string_lossy();
    let Some(branch) = branch else {
        return git(root, &["worktree", "add", "--detach", &path, start]).map(|_| ());
    };
    let reference = format!("refs/heads/{branch}");
    let existed = succeeds(root, &["rev-parse", "--verify", "--quiet", &reference]);
    git(root, &["worktree", "add", "-b", branch, &path, start])
        .map(|_| ())
        .inspect_err(|_| {
            // Git may have created the branch before failing; left behind, it would block a rerun.
            if !existed {
                let _ = git(root, &["branch", "-D", branch]);
            }
        })
}

/// Make sure the worktree contains every commit in `commits` and return its base.
fn bring_commits(
    dir: &Path,
    notes: &Notes,
    commits: &[String],
    detached: bool,
    failed: impl Fn(String) -> NodeError + Copy,
) -> Result<String, NodeError> {
    // A kept review checkout whose dependency ran again moves to the new commit.
    if detached && !commits.iter().all(|c| contains_commit(dir, c)) {
        if let Some(first) = commits.first() {
            git(dir, &["checkout", "--quiet", "--detach", first]).map_err(failed)?;
        }
    }
    let start = head(dir).map_err(failed)?;
    let own_work = notes.read(BASE_FILE).filter(|base| *base != start);
    for commit in commits {
        if contains_commit(dir, commit) {
            continue;
        }
        let mut args = identity_args(dir);
        args.extend(["merge", "--no-edit", "--no-gpg-sign", commit.as_str()]);
        let Err(err) = git(dir, &args) else {
            continue;
        };
        let files = git(dir, &["diff", "--name-only", "--diff-filter=U", "-z"])
            .map(|o| paths(&o))
            .unwrap_or_default();
        let _ = git(dir, &["merge", "--abort"]);
        if files.is_empty() {
            return Err(failed(err));
        }
        if own_work.is_none() {
            let base = head(dir).map_err(failed)?;
            notes.write(BASE_FILE, &base).map_err(failed)?;
        }
        let short: String = commit.chars().take(12).collect();
        let message = trf(
            "Merge conflict between the steps this one depends on, in: {files}. The merge was aborted and nothing was lost. Run `git merge {commit}` in {path}, solve the conflict, commit it and run this step again.",
            &[
                ("files", &short_file_list(&files)),
                ("commit", &short),
                ("path", &dir.display()),
            ],
        );
        return Err(NodeError::Conflict { files, message });
    }
    // Work left by an earlier attempt still belongs to this node.
    let base = match own_work {
        Some(base) => base,
        None => head(dir).map_err(failed)?,
    };
    notes.write(BASE_FILE, &base).map_err(failed)?;
    Ok(base)
}

/// Complete a new worktree with the local files and the command the person chose for the
/// repository. Waits for the command, because the node may need the dependencies; if it fails
/// the node still runs. Interrupted halfway, it runs again with the node.
fn set_up(
    setup: &WorktreeSetup,
    root: &Path,
    worktree: &Path,
    notes: &Notes,
    cancel: &AtomicBool,
    on_line: &OnLine,
) -> Result<(), String> {
    let files = worktree_setup::copy_files(root, worktree, setup.copy_text());
    if !files.is_empty() {
        on_line(
            true,
            trf("copied: {files}", &[("files", &files.join(", "))]),
        );
        let mut all = notes.copied();
        all.extend(files);
        notes.write(COPIED_FILE, &all.join("\0"))?;
    }
    if let Some(command) = setup.command() {
        on_line(true, trf("setup: {command}", &[("command", &command)]));
        if cancel.load(Ordering::SeqCst) {
            return Ok(());
        }
        let mut shell = shell_command(command);
        shell.env("GIT_TERMINAL_PROMPT", "0");
        let code = run_process(shell, worktree, SETUP_TIMEOUT, cancel, on_line.clone());
        if cancel.load(Ordering::SeqCst) {
            return Ok(());
        }
        if code != Some(0) {
            on_line(
                true,
                tr("warning: the setup failed; the subtask goes on without it").into(),
            );
        }
    }
    let _ = std::fs::remove_file(notes.0.join(SETUP_MARKER));
    Ok(())
}

/// Commit what a node changed in its worktree and return the commit with its file stats.
///
/// Files copied by the worktree setup stay out. A credential file or a secret, staged now or
/// already committed by the agent, blocks the hand-over: the changes stay in the worktree,
/// uncommitted, and the node fails.
pub fn commit_changes(
    worktree: &NodeWorktree,
    title: &str,
    run_id: &str,
    node_id: &str,
    cancel: &AtomicBool,
    on_line: &OnLine,
) -> Result<NodeCommit, String> {
    let dir = worktree.path.as_path();
    let base = worktree.base.as_str();
    let failed = |err: String| {
        trf(
            "The host could not commit the changes of this step: {err}. They are still in {path}.",
            &[("err", &err), ("path", &dir.display())],
        )
    };
    let result = (|| {
        git(dir, &["add", "-A"]).map_err(failed)?;
        if !worktree.copied.is_empty() {
            let mut args = vec!["reset", "--quiet", "HEAD", "--"];
            args.extend(worktree.copied.iter().map(String::as_str));
            git(dir, &args).map_err(failed)?;
        }
        check_changes(worktree)?;
        let clean = succeeds(dir, &["diff", "--cached", "--quiet"]);
        if !clean {
            if cancel.load(Ordering::SeqCst) {
                return Err(tr("interrupted").to_string());
            }
            commit_staged(dir, title, run_id, node_id, cancel, on_line).map_err(failed)?;
        }
        let commit = head(dir).map_err(failed)?;
        if commit == base {
            return Ok(NodeCommit::default());
        }
        let files = file_stats(dir, base, &commit).map_err(failed)?;
        Ok(NodeCommit {
            commit: Some(commit),
            files,
        })
    })();
    if result.is_err() {
        let _ = git(dir, &["reset", "--quiet"]);
    }
    result
}

fn commit_staged(
    dir: &Path,
    title: &str,
    run_id: &str,
    node_id: &str,
    cancel: &AtomicBool,
    on_line: &OnLine,
) -> Result<(), String> {
    let subject = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let subject = if subject.is_empty() {
        format!("Orbit step {node_id}")
    } else {
        subject
    };
    let message = format!("{subject}\n\nOrbit-Flow-Run: {run_id}\nOrbit-Flow-Node: {node_id}\n");
    let mut cmd = git_command(dir);
    cmd.args(identity_args(dir))
        .args(["commit", "--quiet", "--no-gpg-sign", "--cleanup=whitespace"])
        .args(["-m", &message]);
    let output = Arc::new(Mutex::new(String::new()));
    let (sink, forward) = (output.clone(), on_line.clone());
    // Hooks run as in any commit; what they print is shown.
    let code = run_process(
        cmd,
        dir,
        COMMIT_TIMEOUT,
        cancel,
        Arc::new(move |is_err, line| {
            if let Ok(mut out) = sink.lock() {
                out.push_str(&line);
                out.push('\n');
            }
            forward(is_err, line);
        }),
    );
    if code == Some(0) {
        return Ok(());
    }
    let output = output.lock().map(|o| o.clone()).unwrap_or_default();
    Err(match output.trim() {
        "" => tr("git commit failed").to_string(),
        text => short_error(text),
    })
}

/// Refuse credential files and secrets in what is staged and in commits the agent made.
fn check_changes(worktree: &NodeWorktree) -> Result<(), String> {
    let dir = worktree.path.as_path();
    let range = format!("{}..HEAD", worktree.base);
    let staged = ["diff", "--cached"];
    let committed = [
        "log",
        "--format=",
        "--diff-merges=first-parent",
        range.as_str(),
    ];
    let names = ["--name-only", "--no-renames", "--diff-filter=d", "-z"];
    let patch = [
        "-p",
        "-U0",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--src-prefix=a/",
        "--dst-prefix=b/",
    ];
    let blocked = |what: String| {
        trf(
            "The host did not commit the changes of this step because they may expose secrets: {what}. Remove them in {path} and run the step again.",
            &[("what", &what), ("path", &dir.display())],
        )
    };
    let unread = |err: String| {
        blocked(trf(
            "the changes could not be read ({err})",
            &[("err", &err)],
        ))
    };

    let mut files = Vec::new();
    for source in [&staged[..], &committed[..]] {
        let out = git(dir, &[source, &names[..]].concat()).map_err(unread)?;
        files.extend(
            paths(&out)
                .into_iter()
                .filter(|p| is_sensitive_path(p) || worktree.copied.contains(p)),
        );
    }
    files.sort();
    files.dedup();
    if !files.is_empty() {
        return Err(blocked(short_file_list(&files)));
    }
    let mut found = Vec::new();
    for source in [&staged[..], &committed[..]] {
        let out = git(dir, &[source, &patch[..]].concat()).map_err(unread)?;
        found.extend(
            scan_unattended_commit(&String::from_utf8_lossy(&out.stdout))
                .into_iter()
                .map(|s| format!("{}:{}", s.path, s.line)),
        );
    }
    if found.is_empty() {
        Ok(())
    } else {
        Err(blocked(short_file_list(&found)))
    }
}

fn file_stats(dir: &Path, base: &str, commit: &str) -> Result<Vec<FileStat>, String> {
    let out = git(
        dir,
        &["diff", "--numstat", "--no-renames", "-z", base, commit],
    )?;
    Ok(paths(&out)
        .iter()
        .filter_map(|entry| {
            let mut fields = entry.splitn(3, '\t');
            // Binary files show `-` instead of a number.
            let mut count = || Some(fields.next()?.parse().unwrap_or(0));
            let (additions, deletions) = (count()?, count()?);
            Some(FileStat {
                path: fields.next()?.to_string(),
                additions,
                deletions,
            })
        })
        .collect())
}

/// Remove the worktree of a finished read-only node. Git refuses when something was left in
/// it; then it stays.
pub fn discard_review(worktree: &NodeWorktree) {
    if !worktree.detached {
        return;
    }
    let _guard = WORKTREE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let path = worktree.path.to_string_lossy();
    let _ = git(&worktree.repo_root, &["worktree", "remove", &path]);
}
