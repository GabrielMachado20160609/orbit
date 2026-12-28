//! What a remote client may read about one step of a run: its details and its patch.
//!
//! Both are found from a stored or live [`OrchestratorRunRecord`] and a step id. Nothing here
//! takes a path or a git revision from a client.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use orbit_core::git::git_command;
use orbit_core::orchestrator_history::{OrchestratorRunRecord, SubtaskRecord};
use orbit_core::remote::{flow_errors, FlowNodeDetails, RemoteMessage};
use orbit_core::secrets::{is_sensitive_path, mask_secrets};
use orbit_core::{worktree_plan, SubtaskState};

use crate::flow_process::run_process;
use crate::flow_worktree::recorded_base;

/// Longest a git command reading a patch may take.
const DIFF_TIMEOUT: Duration = Duration::from_secs(30);
/// Bytes of patch kept; a message carries less than this.
const MAX_DIFF_BYTES: usize = 200 * 1024;
/// Lines of the output reported as the error of a failed step.
const ERROR_LINES: usize = 5;

/// [`RemoteMessage::FlowNodeDetails`] of the step `node_id` of `record`.
pub fn node_details(
    request_id: &str,
    record: &OrchestratorRunRecord,
    node_id: &str,
) -> Result<RemoteMessage, &'static str> {
    let node = find_node(record, node_id)?;
    let outcome = node.outcome.clone().unwrap_or_default();
    let output = node
        .output_tail
        .as_deref()
        .map(|text| mask_secrets(text).0)
        .filter(|text| !text.trim().is_empty());
    let error = matches!(node.state, SubtaskState::Failed | SubtaskState::Attention)
        .then(|| {
            let lines: Vec<&str> = output
                .as_deref()?
                .lines()
                .filter(|line| !line.trim().is_empty())
                .collect();
            Some(lines[lines.len().saturating_sub(ERROR_LINES)..].join("\n"))
        })
        .flatten();
    let status = orbit_core::flow::FlowNodeState::from(node.state);
    Ok(RemoteMessage::FlowNodeDetails(Box::new(FlowNodeDetails {
        request_id: request_id.to_string(),
        run_id: record.id.clone(),
        node_id: node.id.clone(),
        title: mask_secrets(&node.title).0,
        status: serde_json::to_value(status)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default(),
        role: node.role.map(|role| role.id().to_string()),
        agent: Some(
            node.provider
                .clone()
                .unwrap_or_else(|| record.provider.clone()),
        ),
        summary: Some(mask_secrets(&outcome.summary).0).filter(|s| !s.is_empty()),
        verdict: outcome.verdict.map(|v| v.id().to_string()),
        commit: outcome.commit,
        files: outcome.files,
        tests: outcome.tests.map(|tests| {
            let result = if tests.passed { "passed" } else { "failed" };
            format!("{result}: {}", mask_secrets(&tests.summary).0)
        }),
        output,
        error,
        truncated: false,
    })))
}

fn find_node<'a>(
    record: &'a OrchestratorRunRecord,
    node_id: &str,
) -> Result<&'a SubtaskRecord, &'static str> {
    record
        .subtasks
        .iter()
        .find(|node| node.id == node_id)
        .ok_or(flow_errors::NODE_NOT_FOUND)
}

/// Patch of one step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeDiff {
    /// `None` for changes that are not committed yet.
    pub commit: Option<String>,
    pub diff: String,
    pub truncated: bool,
}

/// Patch of the step `node_id` of `record`, looked up in `repos` (folders of the projects the
/// host knows). Runs git and blocks: call it off the UI thread.
pub fn node_diff(
    record: &OrchestratorRunRecord,
    node_id: &str,
    repos: &[PathBuf],
) -> Result<NodeDiff, &'static str> {
    let node = find_node(record, node_id)?;
    let commit = node.outcome.as_ref().and_then(|o| o.commit.clone());
    // The worktree of the step, while it is still on disk.
    let worktree = node.changes_code.then(|| {
        repos
            .iter()
            .filter_map(|repo| toplevel(repo))
            .find_map(|root| {
                let path = worktree_plan(&record.id, &node.id, true, &root, true).path;
                path.join(".git").exists().then_some(path)
            })
    });
    let worktree = worktree.flatten();
    let base = worktree
        .as_deref()
        .and_then(recorded_base)
        .filter(|b| is_oid(b));
    let (diff, truncated) = if let Some(commit) = &commit {
        if !is_oid(commit) {
            return Err(flow_errors::DIFF_FAILED);
        }
        let repo = repos
            .iter()
            .find(|repo| has_commit(repo, commit))
            .ok_or(flow_errors::NO_DIFF)?;
        match &base {
            // Everything the step did, when it made more than one commit.
            Some(base) => read(repo, &["diff", base, commit])?,
            None => read(
                repo,
                &["show", "--format=", "--diff-merges=first-parent", commit],
            )?,
        }
    } else {
        let worktree = worktree.ok_or(flow_errors::NO_DIFF)?;
        let (mut diff, mut truncated) =
            read(&worktree, &["diff", base.as_deref().unwrap_or("HEAD")])?;
        let (new, cut) = run(&worktree, &["ls-files", "--others", "--exclude-standard"])?;
        if !new.is_empty() {
            diff.push_str("\nUntracked files (content not shown):\n");
            diff.push_str(&new);
        }
        truncated |= cut;
        (diff, truncated)
    };
    if diff.trim().is_empty() {
        return Err(flow_errors::NO_DIFF);
    }
    Ok(NodeDiff {
        commit,
        diff,
        truncated,
    })
}

/// A full or abbreviated object id, so that a stored value cannot pass as a git option.
fn is_oid(text: &str) -> bool {
    (7..=64).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn toplevel(dir: &Path) -> Option<PathBuf> {
    let (out, _) = run(dir, &["rev-parse", "--show-toplevel"]).ok()?;
    Some(out.trim())
        .filter(|top| !top.is_empty())
        .map(PathBuf::from)
}

fn has_commit(repo: &Path, commit: &str) -> bool {
    run(repo, &["cat-file", "-e", &format!("{commit}^{{commit}}")]).is_ok()
}

/// A patch without external tools, with secrets masked and credential files left out.
fn read(dir: &Path, args: &[&str]) -> Result<(String, bool), &'static str> {
    let mut all = args[..1].to_vec();
    all.extend([
        "--patch",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--src-prefix=a/",
        "--dst-prefix=b/",
    ]);
    all.extend(&args[1..]);
    all.push("--");
    let (out, truncated) = run(dir, &all)?;
    Ok((mask_secrets(&without_sensitive_files(&out)).0, truncated))
}

fn without_sensitive_files(patch: &str) -> String {
    let mut out = String::new();
    let mut hidden = false;
    for line in patch.split_inclusive('\n') {
        if let Some(header) = line.strip_prefix("diff --git ") {
            let names = header.trim_end().split([' ', '"']);
            hidden = names.filter(|n| !n.is_empty()).any(is_sensitive_path);
            out.push_str(line);
            if hidden {
                out.push_str("(content of a credential file not shown)\n");
            }
        } else if !hidden {
            out.push_str(line);
        }
    }
    out
}

/// Stdout of git, cut at [`MAX_DIFF_BYTES`].
fn run(dir: &Path, args: &[&str]) -> Result<(String, bool), &'static str> {
    let mut cmd = git_command(dir);
    cmd.args(args);
    let collected = Arc::new(Mutex::new((String::new(), false)));
    let full = Arc::new(AtomicBool::new(false));
    let (sink, stop) = (collected.clone(), full.clone());
    let code = run_process(
        cmd,
        dir,
        DIFF_TIMEOUT,
        &full,
        Arc::new(move |is_err, line| {
            if is_err || stop.load(Ordering::SeqCst) {
                return;
            }
            let mut out = sink.lock().unwrap_or_else(PoisonError::into_inner);
            if out.0.len() + line.len() >= MAX_DIFF_BYTES {
                out.1 = true;
                stop.store(true, Ordering::SeqCst);
                return;
            }
            out.0.push_str(&line);
            out.0.push('\n');
        }),
    );
    let (out, cut) = std::mem::take(&mut *collected.lock().unwrap_or_else(PoisonError::into_inner));
    if code != Some(0) && !cut {
        return Err(flow_errors::DIFF_FAILED);
    }
    Ok((out, cut))
}
